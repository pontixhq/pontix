//! ES modules of the web client (`static/src/**/*.js`): their imports and
//! exports, top-level classes and their members, and `patch()` calls.
//!
//! The code is parsed, never run. A file that does not parse comes back
//! with `parsed: false` and nothing else, so that no check reads half a file.

use std::collections::BTreeMap;
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, AssignmentTarget, CallExpression, Class, ClassElement,
    Declaration, ExportDefaultDeclarationKind, Expression, MethodDefinitionKind, ObjectExpression,
    ObjectPropertyKind, Program, Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{ParseOptions, Parser};
use oxc_span::{SourceType, Span};
use oxc_syntax::module_record::{
    ExportExportName, ExportImportName, ExportLocalName, ImportImportName,
};
use pontix_core::{
    CodeRef, CodeRoot, CodeUse, Imported, JsClass, JsExports, JsFile, JsImport, JsPatch, Location,
    ModelName,
};
use ruff_text_size::TextSize;

use crate::source::SourceFile;

/// The module `patch` comes from.
const PATCH_MODULE: &str = "@web/core/utils/patch";

/// Reads a module.
pub fn parse_js(file: &Path, text: &str) -> JsFile {
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, text, SourceType::mjs())
        .with_options(ParseOptions {
            build_module_record: true,
            ..ParseOptions::default()
        })
        .parse();
    let Some(record) = &parsed.module_record else {
        return JsFile::default();
    };
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        return JsFile::default();
    }
    let source = SourceFile::new(file, text);
    let at = |span: Span| source.location(TextSize::new(span.start));

    let imports: Vec<JsImport> = record
        .import_entries
        .iter()
        .filter(|entry| !entry.is_type)
        .map(|entry| JsImport {
            source: entry.module_request.name.to_string(),
            imported: match &entry.import_name {
                ImportImportName::Name(name) => Imported::Name(name.name.to_string()),
                ImportImportName::Default(_) => Imported::Default,
                // `import source x`: the module's source, no export of it.
                ImportImportName::NamespaceObject | ImportImportName::Source(_) => {
                    Imported::Namespace
                }
            },
            local: entry.local_name.name.to_string(),
            location: at(entry.local_name.span),
        })
        .collect();

    let reexports: Vec<JsImport> = record
        .indirect_export_entries
        .iter()
        .filter(|entry| !entry.is_type)
        .filter_map(|entry| {
            let request = entry.module_request.as_ref()?;
            Some(JsImport {
                source: request.name.to_string(),
                imported: match &entry.import_name {
                    ExportImportName::Name(name) => Imported::Name(name.name.to_string()),
                    _ => Imported::Namespace,
                },
                local: match &entry.export_name {
                    ExportExportName::Name(name) => name.name.to_string(),
                    _ => "default".to_string(),
                },
                location: at(entry.span),
            })
        })
        .chain(record.star_export_entries.iter().filter_map(|entry| {
            let request = entry.module_request.as_ref()?;
            Some(JsImport {
                source: request.name.to_string(),
                imported: Imported::Namespace,
                local: "*".to_string(),
                location: at(entry.span),
            })
        }))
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
        foreign_statics: Vec::new(),
        patches: Vec::new(),
        patch_names: &patch_names,
    };
    reader.program(&parsed.program);
    let Reader {
        classes,
        foreign_statics,
        patches,
        ..
    } = reader;
    let mut orm = Orm {
        at: &at,
        found: Vec::new(),
        keywords: Vec::new(),
    };
    orm.visit_program(&parsed.program);
    JsFile {
        imports,
        exports,
        reexports,
        classes,
        foreign_statics,
        patches,
        orm_refs: orm.found,
        orm_keywords: orm.keywords,
        parsed: true,
    }
}

/// Calls to the ORM service: `this.orm.call(...)`, `orm.searchRead(...)`,
/// `this.env.services.orm.write(...)`, `orm.silent.call(...)`, and the
/// point of sale's `this.pos.data.call(...)`. Only literals are read: the
/// model name always, and the method, fields and domain when written out.
struct Orm<'r> {
    at: &'r dyn Fn(Span) -> Location,
    found: Vec<CodeRef>,
    keywords: Vec<(String, String)>,
}

impl<'a> Visit<'a> for Orm<'_> {
    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        self.call(call);
        walk::walk_call_expression(self, call);
    }
}

impl Orm<'_> {
    fn call(&mut self, call: &CallExpression<'_>) {
        let Expression::StaticMemberExpression(callee) = &call.callee else {
            return;
        };
        if !is_orm(&callee.object) {
            return;
        }
        let method = callee.property.name.as_str();
        let args: Vec<Option<&Expression>> =
            call.arguments.iter().map(Argument::as_expression).collect();
        let arg = |index: usize| args.get(index).copied().flatten();
        if method == "call"
            && let Some((called, _)) = arg(1).and_then(string)
            && let Some(keywords) = arg(3)
        {
            let keywords = value_keys(keywords).into_iter();
            self.keywords
                .extend(keywords.map(|(keyword, _)| (called.clone(), keyword)));
        }
        let Some((model, model_span)) = arg(0).and_then(string) else {
            return;
        };
        let model = ModelName::new(&model);
        let mut emit = |path: Vec<String>, how: CodeUse, span: Span| {
            self.found.push(CodeRef {
                root: CodeRoot::Model(model.clone()),
                path,
                how,
                location: (self.at)(span),
                written_from: 0,
            });
        };
        match method {
            "call" => {
                emit(Vec::new(), CodeUse::OrmCall, model_span);
                if let Some((name, span)) = arg(1).and_then(string) {
                    emit(vec![name], CodeUse::OrmCall, span);
                }
            }
            "searchRead" | "search" | "searchCount" | "read" | "write" | "create" | "unlink"
            | "webSearchRead" | "webRead" | "readGroup" | "webReadGroup" | "formattedReadGroup"
            | "nameCreate" => {
                emit(Vec::new(), CodeUse::OrmCall, model_span);
                let domain = match method {
                    "searchRead" | "search" | "searchCount" | "webSearchRead" | "readGroup"
                    | "webReadGroup" | "formattedReadGroup" => arg(1),
                    _ => None,
                };
                if let Some(domain) = domain {
                    for (path, span) in domain_fields(domain) {
                        emit(path, CodeUse::OrmDomain, span);
                    }
                }
                let fields = match method {
                    "searchRead" | "read" => arg(2).map(|fields| field_names(fields)),
                    "readGroup" => Some(
                        [arg(2), arg(3)]
                            .into_iter()
                            .flatten()
                            .flat_map(|fields| field_names(fields))
                            .collect(),
                    ),
                    "webSearchRead" | "webRead" => arg(2).map(specification),
                    _ => None,
                };
                for (path, span) in fields.unwrap_or_default() {
                    emit(path, CodeUse::OrmRead, span);
                }
                let values = match method {
                    "write" => arg(2),
                    "create" => arg(1),
                    _ => None,
                };
                if let Some(values) = values {
                    for (name, span) in value_keys(values) {
                        emit(vec![name], CodeUse::OrmValues, span);
                    }
                }
            }
            _ => {}
        }
    }
}

/// `orm`, `this.orm`, `env.services.orm`, `orm.silent`, or the point of
/// sale's `pos.data`.
fn is_orm(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::Identifier(name) => name.name == "orm",
        Expression::StaticMemberExpression(member) => match member.property.name.as_str() {
            "orm" => true,
            "silent" => is_orm(&member.object),
            "data" => {
                matches!(
                    &member.object,
                    Expression::Identifier(name) if name.name == "pos"
                ) || matches!(
                    &member.object,
                    Expression::StaticMemberExpression(pos) if pos.property.name == "pos"
                )
            }
            _ => false,
        },
        _ => false,
    }
}

/// A string literal, or a template literal with nothing interpolated.
fn string(expr: &Expression<'_>) -> Option<(String, Span)> {
    match expr {
        Expression::StringLiteral(literal) => {
            Some((literal.value.display().to_string(), literal.span))
        }
        Expression::TemplateLiteral(template) if template.expressions.is_empty() => template
            .quasis
            .first()
            .and_then(|quasi| quasi.value.cooked.as_ref())
            .map(|cooked| (cooked.display().to_string(), template.span)),
        _ => None,
    }
}

fn elements<'e>(expr: &'e Expression<'e>) -> Vec<&'e Expression<'e>> {
    match expr {
        Expression::ArrayExpression(array) => array
            .elements
            .iter()
            .filter_map(ArrayExpressionElement::as_expression)
            .collect(),
        _ => Vec::new(),
    }
}

/// `["name", "partner_id"]`; an aggregate such as `"amount:sum"` names
/// `amount`.
fn field_names(expr: &Expression<'_>) -> Vec<(Vec<String>, Span)> {
    elements(expr)
        .into_iter()
        .filter_map(string)
        .filter_map(|(name, span)| {
            let name = name.split(':').next().unwrap_or_default().to_string();
            (!name.is_empty()).then(|| (vec![name], span))
        })
        .collect()
}

/// The fields of `[["partner_id.name", "=", x], "|", ...]`.
fn domain_fields(expr: &Expression<'_>) -> Vec<(Vec<String>, Span)> {
    elements(expr)
        .into_iter()
        .filter_map(|condition| elements(condition).first().copied().and_then(string))
        .filter(|(path, _)| !path.is_empty())
        .map(|(path, span)| (path.split('.').map(str::to_string).collect(), span))
        .collect()
}

/// The keys of `{ name: "x" }`, or of each object of `[{ ... }, ...]`.
fn value_keys(expr: &Expression<'_>) -> Vec<(String, Span)> {
    let objects: Vec<&ObjectExpression<'_>> = match expr {
        Expression::ObjectExpression(object) => vec![object],
        Expression::ArrayExpression(_) => elements(expr)
            .into_iter()
            .filter_map(|element| match element {
                Expression::ObjectExpression(object) => Some(&**object),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    objects
        .into_iter()
        .flat_map(|object| keys(object))
        .map(|(name, span, _)| (name, span))
        .collect()
}

fn keys<'e>(object: &'e ObjectExpression<'e>) -> Vec<(String, Span, &'e Expression<'e>)> {
    object
        .properties
        .iter()
        .filter_map(|property| match property {
            ObjectPropertyKind::ObjectProperty(property) => property
                .key
                .static_name()
                .map(|name| (name.display().to_string(), property.span, &property.value)),
            _ => None,
        })
        .collect()
}

/// The fields of `{ specification: { partner_id: { fields: { name: {} } } } }`,
/// related fields included: `partner_id`, then `partner_id.name`.
fn specification(kwargs: &Expression<'_>) -> Vec<(Vec<String>, Span)> {
    fn fields(
        object: &ObjectExpression<'_>,
        prefix: &[String],
        found: &mut Vec<(Vec<String>, Span)>,
    ) {
        for (name, span, value) in keys(object) {
            let mut path = prefix.to_vec();
            path.push(name);
            found.push((path.clone(), span));
            if let Expression::ObjectExpression(spec) = value
                && let Some((_, _, Expression::ObjectExpression(nested))) =
                    keys(spec).into_iter().find(|(key, _, _)| key == "fields")
            {
                fields(nested, &path, found);
            }
        }
    }
    let mut found = Vec::new();
    if let Expression::ObjectExpression(kwargs) = kwargs
        && let Some((_, _, Expression::ObjectExpression(spec))) = keys(kwargs)
            .into_iter()
            .find(|(key, _, _)| key == "specification")
    {
        fields(spec, &[], &mut found);
    }
    found
}

struct Reader<'r> {
    at: &'r dyn Fn(Span) -> Location,
    classes: BTreeMap<String, JsClass>,
    foreign_statics: Vec<(String, String, Location)>,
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
        match self.classes.get_mut(object.name.as_str()) {
            Some(class) => {
                class
                    .statics
                    .entry(member.property.name.to_string())
                    .or_insert(at);
            }
            None => self.foreign_statics.push((
                object.name.to_string(),
                member.property.name.to_string(),
                at,
            )),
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
                // `duplicate() {}` and `get extraLines() {}`: what a patch
                // mostly overrides.
                ObjectPropertyKind::MethodProperty(property) => property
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
        let reexports: Vec<(&str, &Imported, &str, u32)> = file
            .reexports
            .iter()
            .map(|import| {
                (
                    import.source.as_str(),
                    &import.imported,
                    import.local.as_str(),
                    import.location.line.get(),
                )
            })
            .collect();
        assert_eq!(
            reexports,
            [
                ("@web/d", &Imported::Name("d".into()), "d", 8),
                ("@web/star", &Imported::Namespace, "*", 9),
            ]
        );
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

    fn orm(file: &JsFile) -> Vec<(String, String, u32)> {
        file.orm_refs
            .iter()
            .map(|found| {
                let CodeRoot::Model(model) = &found.root else {
                    panic!("an ORM ref names its model: {found:?}");
                };
                let how = match found.how {
                    CodeUse::OrmCall => "call",
                    CodeUse::OrmRead => "read",
                    CodeUse::OrmValues => "vals",
                    CodeUse::OrmDomain => "domain",
                    other => panic!("not an ORM use: {other:?}"),
                };
                (
                    format!("{model} {}", found.path.join("."))
                        .trim()
                        .to_string(),
                    how.to_string(),
                    found.location.line.get(),
                )
            })
            .collect()
    }

    #[test]
    fn what_the_orm_service_is_asked_for_is_read() {
        let file = parse(&[
            "this.orm = useService(\"orm\");",
            "await this.orm.call(\"sale.order\", \"action_confirm\", [ids]);",
            "await this.orm.silent.searchRead(\"res.partner\", [[\"is_company\", \"=\", true], \"|\", [\"parent_id.name\", \"ilike\", q]], [\"name\", \"amount:sum\"]);",
            "await orm.write(\"sale.order\", [id], { note: n });",
            "await orm.create(\"sale.order\", [{ partner_id: p }]);",
            "await orm.webSearchRead(\"sale.order\", [], { specification: { partner_id: { fields: { name: {} } } } });",
            "await this.pos.data.call(\"pos.order\", \"sync\", []);",
        ]);
        assert_eq!(
            orm(&file),
            [
                ("sale.order".into(), "call".into(), 2),
                ("sale.order action_confirm".into(), "call".into(), 2),
                ("res.partner".into(), "call".into(), 3),
                ("res.partner is_company".into(), "domain".into(), 3),
                ("res.partner parent_id.name".into(), "domain".into(), 3),
                ("res.partner name".into(), "read".into(), 3),
                ("res.partner amount".into(), "read".into(), 3),
                ("sale.order".into(), "call".into(), 4),
                ("sale.order note".into(), "vals".into(), 4),
                ("sale.order".into(), "call".into(), 5),
                ("sale.order partner_id".into(), "vals".into(), 5),
                ("sale.order".into(), "call".into(), 6),
                ("sale.order partner_id".into(), "read".into(), 6),
                ("sale.order partner_id.name".into(), "read".into(), 6),
                ("pos.order".into(), "call".into(), 7),
                ("pos.order sync".into(), "call".into(), 7),
            ]
        );
    }

    #[test]
    fn calls_that_are_not_the_orm_or_not_literal_are_left_alone() {
        let file = parse(&[
            "o.on.call(\"sale.order\", \"x\");",
            "this.bus.call(\"sale.order\", \"x\");",
            "this.orm.call(model, \"x\");",
            "this.orm.call(\"sale.order\", method);",
            "this.orm.write(\"sale.order\", [id], { [key]: 1, ...rest });",
            "this.orm.searchRead(\"sale.order\", domain, fields);",
        ]);
        assert_eq!(
            orm(&file),
            [
                ("sale.order".into(), "call".into(), 4),
                ("sale.order".into(), "call".into(), 5),
                ("sale.order".into(), "call".into(), 6),
            ]
        );
    }
}
