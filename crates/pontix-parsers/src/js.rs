//! ES modules of the web client (`static/src/**/*.js`): their imports and
//! exports, top-level classes and their members, and `patch()` calls.
//!
//! The code is parsed, never run. A file that does not parse comes back
//! with `parsed: false` and nothing else, so that no check reads half a file.

use std::collections::BTreeMap;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, AssignmentTarget, Class, ClassElement, Declaration, ExportDefaultDeclarationKind,
    Expression, MethodDefinitionKind, ObjectPropertyKind, Program, Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{SourceType, Span};
use oxc_syntax::module_record::{
    ExportExportName, ExportImportName, ExportLocalName, ImportImportName,
};
use pontix_core::{Imported, JsClass, JsExports, JsFile, JsImport, JsPatch, Location};
use ruff_text_size::TextSize;

use crate::source::SourceFile;

/// The module `patch` comes from.
const PATCH_MODULE: &str = "@web/core/utils/patch";

/// Reads a module.
pub fn parse_js(file: &Path, text: &str) -> JsFile {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, SourceType::mjs()).parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        return JsFile::default();
    }
    let source = SourceFile::new(file, text);
    let at = |span: Span| source.location(TextSize::new(span.start));
    let record = &parsed.module_record;

    let imports: Vec<JsImport> = record
        .import_entries
        .iter()
        .filter(|entry| !entry.is_type)
        .map(|entry| JsImport {
            source: entry.module_request.name.to_string(),
            imported: match &entry.import_name {
                ImportImportName::Name(name) => Imported::Name(name.name.to_string()),
                ImportImportName::Default(_) => Imported::Default,
                ImportImportName::NamespaceObject => Imported::Namespace,
            },
            local: entry.local_name.name.to_string(),
            location: at(entry.local_name.span),
        })
        .collect();

    let mut exports = JsExports::default();
    for entry in record
        .local_export_entries
        .iter()
        .chain(record.indirect_export_entries.iter())
    {
        let exported = match &entry.export_name {
            ExportExportName::Name(name) => name.name.to_string(),
            ExportExportName::Default(_) => "default".to_string(),
            ExportExportName::Null => continue,
        };
        match &entry.module_request {
            Some(request) => {
                let imported = match &entry.import_name {
                    ExportImportName::Name(name) => name.name.to_string(),
                    _ => "*".to_string(),
                };
                exports
                    .reexports
                    .insert(exported, (request.name.to_string(), imported));
            }
            None => {
                let local = match &entry.local_name {
                    ExportLocalName::Name(name) | ExportLocalName::Default(name) => {
                        name.name.to_string()
                    }
                    ExportLocalName::Null => "default".to_string(),
                };
                exports.local.insert(exported, local);
            }
        }
    }
    exports.star = record
        .star_export_entries
        .iter()
        .filter_map(|entry| entry.module_request.as_ref())
        .map(|request| request.name.to_string())
        .collect();

    let patch_names: Vec<&str> = imports
        .iter()
        .filter(|import| {
            import.source == PATCH_MODULE && import.imported == Imported::Name("patch".to_string())
        })
        .map(|import| import.local.as_str())
        .collect();

    let mut reader = Reader {
        at: &at,
        classes: BTreeMap::new(),
        patches: Vec::new(),
        patch_names: &patch_names,
    };
    reader.program(&parsed.program);
    let Reader {
        classes, patches, ..
    } = reader;
    JsFile {
        imports,
        exports,
        classes,
        patches,
        parsed: true,
    }
}

struct Reader<'r> {
    at: &'r dyn Fn(Span) -> Location,
    classes: BTreeMap<String, JsClass>,
    patches: Vec<JsPatch>,
    patch_names: &'r [&'r str],
}

impl Reader<'_> {
    fn program(&mut self, program: &Program<'_>) {
        for stmt in &program.body {
            match stmt {
                Statement::ClassDeclaration(class) => self.class(class, None),
                Statement::ExportDeclaration(export) => {
                    if let Declaration::ClassDeclaration(class) = &export.declaration {
                        self.class(class, None);
                    }
                }
                Statement::ExportDefaultDeclaration(export) => {
                    if let ExportDefaultDeclarationKind::ClassDeclaration(class) =
                        &export.declaration
                    {
                        self.class(class, Some("default"));
                    }
                }
                Statement::ExpressionStatement(expression) => {
                    self.static_assignment(&expression.expression);
                }
                _ => {}
            }
        }
        // `patch()` anywhere, nested functions included.
        let mut patches = Patches {
            reader: self,
            found: Vec::new(),
        };
        patches.visit_program(program);
        let found = patches.found;
        self.patches = found;
    }

    /// A top-level class; an anonymous `export default class` is named
    /// `default`.
    fn class(&mut self, class: &Class<'_>, anonymous: Option<&str>) {
        let Some(name) = class
            .id
            .as_ref()
            .map(|id| id.name.to_string())
            .or_else(|| anonymous.map(str::to_string))
        else {
            return;
        };
        let (extends, extends_unknown) = match class.heritage.as_ref().map(|h| &h.expression) {
            None => (None, false),
            Some(Expression::Identifier(parent)) => (Some(parent.name.to_string()), false),
            Some(_) => (None, true),
        };
        let mut prototype = BTreeMap::new();
        let mut statics = BTreeMap::new();
        for element in &class.body.body {
            let (key, is_static, span) = match element {
                ClassElement::MethodDefinition(method) => {
                    if method.kind == MethodDefinitionKind::Constructor {
                        continue;
                    }
                    (&method.key, method.r#static, method.span)
                }
                ClassElement::PropertyDefinition(property) => {
                    // Instance fields live on each instance, not on the
                    // prototype a patch replaces.
                    if !property.r#static {
                        continue;
                    }
                    (&property.key, true, property.span)
                }
                ClassElement::AccessorProperty(accessor) => {
                    (&accessor.key, accessor.r#static, accessor.span)
                }
                ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => continue,
            };
            let Some(key) = key.static_name() else {
                continue;
            };
            let members = if is_static {
                &mut statics
            } else {
                &mut prototype
            };
            members
                .entry(key.display().to_string())
                .or_insert_with(|| (self.at)(span));
        }
        self.classes.insert(
            name,
            JsClass {
                extends,
                extends_unknown,
                prototype,
                statics,
                location: (self.at)(class.span),
            },
        );
    }

    /// `ListController.props = { ... }`, after the class.
    fn static_assignment(&mut self, expression: &Expression<'_>) {
        let Expression::AssignmentExpression(assignment) = expression else {
            return;
        };
        let AssignmentTarget::StaticMemberExpression(member) = &assignment.left else {
            return;
        };
        let Expression::Identifier(object) = &member.object else {
            return;
        };
        let at = (self.at)(member.span);
        if let Some(class) = self.classes.get_mut(object.name.as_str()) {
            class
                .statics
                .entry(member.property.name.to_string())
                .or_insert(at);
        }
    }
}

struct Patches<'p, 'r> {
    reader: &'p Reader<'r>,
    found: Vec<JsPatch>,
}

impl<'a> Visit<'a> for Patches<'_, '_> {
    fn visit_call_expression(&mut self, call: &oxc_ast::ast::CallExpression<'a>) {
        if let Some(patch) = self.patch(call) {
            self.found.push(patch);
        }
        walk::walk_call_expression(self, call);
    }
}

impl Patches<'_, '_> {
    fn patch(&self, call: &oxc_ast::ast::CallExpression<'_>) -> Option<JsPatch> {
        let Expression::Identifier(callee) = &call.callee else {
            return None;
        };
        if !self.reader.patch_names.contains(&callee.name.as_str()) {
            return None;
        }
        let [target, extension] = call.arguments.as_slice() else {
            return None;
        };
        let (target, prototype) = match target {
            Argument::StaticMemberExpression(member) if member.property.name == "prototype" => {
                match &member.object {
                    Expression::Identifier(object) => (object.name.to_string(), true),
                    _ => return None,
                }
            }
            Argument::Identifier(object) => (object.name.to_string(), false),
            _ => return None,
        };
        let Argument::ObjectExpression(object) = extension else {
            return None;
        };
        let members = object
            .properties
            .iter()
            .filter_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => property
                    .key
                    .static_name()
                    .map(|name| (name.display().to_string(), (self.reader.at)(property.span))),
                ObjectPropertyKind::SpreadProperty(_) => None,
            })
            .collect();
        Some(JsPatch {
            target,
            prototype,
            members,
            location: (self.reader.at)(call.span),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(lines: &[&str]) -> JsFile {
        parse_js(Path::new("static/src/x.js"), &lines.join("\n"))
    }

    #[test]
    fn imports_and_exports_are_read() {
        let file = parse(&[
            "import { useService, useBus as bus } from \"@web/core/utils/hooks\";",
            "import Thing from \"@web/thing\";",
            "import * as all from \"@web/all\";",
            "export class A {}",
            "const b = 1;",
            "export { b as c };",
            "export default A;",
            "export { d } from \"@web/d\";",
            "export * from \"@web/star\";",
        ]);
        assert!(file.parsed);
        let imports: Vec<(&str, &Imported, &str)> = file
            .imports
            .iter()
            .map(|import| {
                (
                    import.source.as_str(),
                    &import.imported,
                    import.local.as_str(),
                )
            })
            .collect();
        assert_eq!(
            imports,
            [
                (
                    "@web/core/utils/hooks",
                    &Imported::Name("useService".into()),
                    "useService"
                ),
                (
                    "@web/core/utils/hooks",
                    &Imported::Name("useBus".into()),
                    "bus"
                ),
                ("@web/thing", &Imported::Default, "Thing"),
                ("@web/all", &Imported::Namespace, "all"),
            ]
        );
        assert_eq!(file.imports[1].location.line.get(), 1);
        assert_eq!(file.exports.local.get("A").map(String::as_str), Some("A"));
        assert_eq!(file.exports.local.get("c").map(String::as_str), Some("b"));
        assert_eq!(
            file.exports.local.get("default").map(String::as_str),
            Some("A")
        );
        assert_eq!(
            file.exports.reexports.get("d"),
            Some(&("@web/d".to_string(), "d".to_string()))
        );
        assert_eq!(file.exports.star, ["@web/star"]);
        assert_eq!(file.exports.has("A"), Some(true));
        assert_eq!(file.exports.has("gone"), None);
    }

    #[test]
    fn classes_and_their_members_are_read() {
        let file = parse(&[
            "import { Component } from \"@odoo/owl\";",
            "export class Form extends Component {",
            "    static template = \"web.Form\";",
            "    static props = {};",
            "    setup() {}",
            "    get record() { return 1; }",
            "    async onSave() {}",
            "    count = 0;",
            "    #hidden() {}",
            "}",
            "Form.components = {};",
            "class Mixed extends Base.Mixin(Form) {}",
        ]);
        let form = &file.classes["Form"];
        assert_eq!(form.extends.as_deref(), Some("Component"));
        assert!(!form.extends_unknown);
        let prototype: Vec<&str> = form.prototype.keys().map(String::as_str).collect();
        assert_eq!(prototype, ["onSave", "record", "setup"]);
        let statics: Vec<&str> = form.statics.keys().map(String::as_str).collect();
        assert_eq!(statics, ["components", "props", "template"]);
        assert_eq!(form.prototype["onSave"].line.get(), 7);
        assert!(file.classes["Mixed"].extends_unknown);
    }

    #[test]
    fn patches_of_the_web_client_are_read() {
        let file = parse(&[
            "import { patch } from \"@web/core/utils/patch\";",
            "import { FormController } from \"@web/views/form/form_controller\";",
            "patch(FormController.prototype, {",
            "    setup() { super.setup(); },",
            "    get title() { return 1; },",
            "    onSaved: function () {},",
            "    ...other,",
            "});",
            "patch(FormController, { props: {} });",
            "function later() { patch(FormController.prototype, { onLater() {} }); }",
        ]);
        let patches: Vec<(&str, bool, Vec<&str>)> = file
            .patches
            .iter()
            .map(|patch| {
                (
                    patch.target.as_str(),
                    patch.prototype,
                    patch
                        .members
                        .iter()
                        .map(|(name, _)| name.as_str())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            patches,
            [
                ("FormController", true, vec!["setup", "title", "onSaved"]),
                ("FormController", false, vec!["props"]),
                ("FormController", true, vec!["onLater"]),
            ]
        );
        assert_eq!(file.patches[0].members[1].1.line.get(), 5);
    }

    #[test]
    fn a_patch_function_of_another_module_is_no_patch() {
        let file = parse(&[
            "import { patch } from \"./my_patch\";",
            "patch(A.prototype, { x() {} });",
        ]);
        assert!(file.patches.is_empty());
    }

    #[test]
    fn a_file_that_does_not_parse_is_left_unread() {
        let file = parse(&["import { a } from \"@web/a\";", "class {"]);
        assert!(!file.parsed);
        assert!(file.imports.is_empty());
    }
}
