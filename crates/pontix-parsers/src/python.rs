//! Python source files: Odoo model classes and what they declare.
//!
//! Only module-level classes are read, because that is where Odoo defines
//! models. Whatever cannot be read with certainty becomes a [`Diagnostic`]
//! carrying the source text exactly as written.

pub(crate) mod code;
mod config;
mod field;
pub mod framework;
mod given;
mod method;
mod module_level;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use pontix_core::{
    CodeRef, Delegation, Diagnostic, DiagnosticKind, FieldDef, FieldName, FieldPaths, Inherit,
    MethodDef, ModelBase, ModelDef, ModelName, Records, RefKind, Written, XmlRef,
};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, ExprList, ExprName, ExprTuple, Stmt, StmtClassDef};
use ruff_python_parser::parse_module;
use ruff_text_size::{Ranged, TextRange, TextSize};

use self::code::{Aliases, Context, Owner};
use self::field::{Comodel, Field};
pub use self::module_level::Import;
use crate::source::SourceFile;

/// Classes from `odoo.models` that make a subclass an Odoo model. Core uses
/// `BaseModel` directly too, for example in `hr_skills` reports (Odoo 19).
/// `CachedModel` is a regular model with a cache, new in 20.0
/// (`odoo/orm/models_cached.py`: `class CachedModel(Model)`).
const MODEL_BASES: [&str; 5] = [
    "Model",
    "AbstractModel",
    "TransientModel",
    "BaseModel",
    "CachedModel",
];

/// Class attributes that define a model's identity and inheritance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attribute {
    Name,
    Inherit,
    Inherits,
}

const MODEL_ATTRIBUTES: [(&str, Attribute); 3] = [
    ("_name", Attribute::Name),
    ("_inherit", Attribute::Inherit),
    ("_inherits", Attribute::Inherits),
];

/// A module-level class whose bases are not model classes this file can see,
/// for example `class CheckIdentityPasskeys(CheckIdentity)` with
/// `CheckIdentity` imported from `base` (`auth_passkey`, Odoo 18). Python
/// makes it a model when one of its bases is a model class; the indexer
/// decides once every file is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// The class, read as if it were a model.
    pub model: ModelDef,
    /// Its bases written as names or dotted names, such as `CheckIdentity`
    /// or `res_users.CheckIdentity`.
    pub bases: Vec<String>,
    /// Whether the body sets `_name`, `_inherit` or `_inherits`.
    pub sets_model_attributes: bool,
    /// What could not be read in the body; it counts only for a model.
    pub diagnostics: Vec<Diagnostic>,
    /// The report for a class that sets model attributes but turns out to
    /// have no model base.
    pub unrecognized: Diagnostic,
}

/// A class that is not a model, such as a test case, as far as the classes
/// that inherit it need: the records its attributes hold and its methods
/// return. What it inherits is included.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlainClass {
    /// The class name.
    pub name: String,
    /// Attributes set on its receiver to records, such as `cls.order`.
    pub attributes: Vec<(String, Records)>,
    /// Methods that return records, such as `_create_order`.
    pub returns: Vec<(String, Records)>,
}

/// The base classes a file's classes inherit from other files, by their
/// full dotted name, such as `odoo.addons.stock.tests.common.TestStockCommon`.
pub type Bases<'a> = &'a dyn Fn(&str) -> Option<PlainClass>;

/// How [`parse_python_in`] reads a file.
#[derive(Clone, Copy, Default)]
pub struct ParseOptions<'a> {
    /// Whether to read what bodies use, as in [`parse_python_with`].
    pub read_code: bool,
    /// The dotted name of the file's package, such as
    /// `odoo.addons.sale_custom.tests`: what relative imports start from.
    pub package: Option<&'a str>,
    /// Looks up a base class defined in another file.
    pub bases: Option<Bases<'a>>,
}

/// What one Python file declares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PythonFile {
    /// Model classes, in source order.
    pub models: Vec<ModelDef>,
    /// Classes that may be models through a base defined in another file.
    pub candidates: Vec<Candidate>,
    /// Imports that run when the file is imported, in source order.
    pub imports: Vec<Import>,
    /// Names bound at module level when the file is imported: assignments,
    /// functions, classes and import aliases. `from . import x` may import
    /// such a name from a package's `__init__.py` instead of a file.
    pub bound_names: Vec<String>,
    /// `env.ref('module.xmlid')` calls with a string literal, anywhere in
    /// the file, in source order.
    pub xmlid_refs: Vec<XmlRef>,
    /// Decimal precisions found by name, anywhere in the file: `digits=`
    /// written as a string and `precision_get(...)` with a string literal.
    pub precision_refs: Vec<(String, pontix_core::Location)>,
    /// The fields and models used by code outside model classes: functions
    /// and the methods of other classes, such as test cases. Methods of
    /// model classes keep theirs in [`MethodDef::code_refs`].
    pub code_refs: Vec<CodeRef>,
    /// Everything that could not be read, in source order.
    pub diagnostics: Vec<Diagnostic>,
    /// Classes that are not models, with what they hold, when bodies are
    /// read: what other files' classes inherit from them.
    pub plain_classes: Vec<PlainClass>,
}

/// Reads the Odoo models declared in one Python source file.
///
/// `file` is only recorded in locations; the file is never opened here.
/// A file that is not valid Python yields a single
/// [`DiagnosticKind::SyntaxError`] and no models or imports, because Odoo
/// cannot import it.
pub fn parse_python(file: &Path, source: &str) -> PythonFile {
    parse_python_with(file, source, true)
}

/// [`parse_python`], reading what method and function bodies use only when
/// `read_code` is true: [`PythonFile::code_refs`] and
/// [`MethodDef::code_refs`] stay empty otherwise. Reading bodies costs time
/// that core modules, which are never checked, do not need.
pub fn parse_python_with(file: &Path, source: &str, read_code: bool) -> PythonFile {
    parse_python_in(
        file,
        source,
        ParseOptions {
            read_code,
            ..ParseOptions::default()
        },
    )
}

/// [`parse_python_with`], with test cases typed through base classes in
/// other files: `class TestX(TestStockCommon)` knows `cls.picking`.
pub fn parse_python_in(file: &Path, source: &str, options: ParseOptions<'_>) -> PythonFile {
    let read_code = options.read_code;
    let mut reader = Reader {
        source: SourceFile::new(file, source),
        read_code,
        aliases: Aliases::new(),
        imported: HashMap::new(),
        bases: options.bases,
        out: PythonFile::default(),
    };
    match parse_module(source) {
        Ok(parsed) => {
            let module_level = module_level::module_level(&reader.source, &parsed.syntax().body);
            reader.out.imports = module_level.imports;
            reader.out.bound_names = module_level.bound_names;
            if read_code {
                reader.imported = imported(&parsed.syntax().body, options.package);
            }
            if reader.read_code {
                let (aliases, imports) = code::aliases(&reader.source, &parsed.syntax().body);
                reader.aliases = aliases;
                reader.out.code_refs.extend(imports);
                let config =
                    code::module_config(&reader.source, &parsed.syntax().body, &reader.aliases);
                reader.out.code_refs.extend(config);
            }
            for stmt in &parsed.syntax().body {
                match stmt {
                    Stmt::ClassDef(class) => reader.class(class),
                    Stmt::FunctionDef(def) if reader.read_code => {
                        let context = Context {
                            owner: Owner::Function,
                            aliases: &reader.aliases,
                            helpers: &code::NO_HELPERS,
                            returns: &code::NO_RETURNS,
                        };
                        let refs = code::refs(&reader.source, def, context);
                        reader.out.code_refs.extend(refs);
                    }
                    Stmt::FunctionDef(_) => {}
                    compound => reader.nested_classes(compound),
                }
            }
            reader.set_fields(&parsed.syntax().body);
            let mut refs = EnvRefs::default();
            refs.visit_body(&parsed.syntax().body);
            let precisions = std::mem::take(&mut refs.precisions);
            reader.out.xmlid_refs = refs
                .resolved()
                .map(|(xmlid, kind, at)| XmlRef {
                    xmlid,
                    kind,
                    location: reader.source.location(at),
                })
                .collect();
            reader.out.precision_refs = precisions
                .into_iter()
                .map(|(name, at)| (name, reader.source.location(at)))
                .collect();
        }
        Err(error) => reader.report_line(DiagnosticKind::SyntaxError, error.location.start()),
    }
    reader.out
}

/// One file being read; collects models and diagnostics as it goes.
struct Reader<'a> {
    source: SourceFile<'a>,
    /// Whether to read what bodies use.
    read_code: bool,
    /// The framework names the file imports.
    aliases: Aliases,
    /// Every name the file imports at module level, by its full dotted
    /// name: what base classes from other files are found by.
    imported: HashMap<String, String>,
    /// Looks up base classes in other files.
    bases: Option<Bases<'a>>,
    out: PythonFile,
}

impl Reader<'_> {
    fn class(&mut self, class: &StmtClassDef) {
        let bases: Vec<&Expr> = class
            .arguments
            .as_deref()
            .map(|arguments| arguments.args.iter().collect())
            .unwrap_or_default();
        if bases
            .iter()
            .any(|base| is_model_base(base) || self.is_model_class_in_this_file(base))
        {
            let model = self.read_model(class, true);
            self.out.models.push(model);
            return;
        }

        let sets_model_attributes = class
            .body
            .iter()
            .any(|stmt| model_attribute(stmt).is_some());
        let written: Vec<String> = bases.iter().filter_map(|base| dotted_name(base)).collect();
        if written.is_empty() {
            // A plain Python class is none of our business, unless it sets the
            // attributes only a model uses: then its base is one we cannot see.
            if sets_model_attributes {
                self.report_line(
                    DiagnosticKind::UnrecognizedModelClass,
                    class.name.range.start(),
                );
            }
            return self.plain_class(class);
        }

        // Read it as a model, keeping its diagnostics apart: they only count
        // if the indexer finds that a base is a model class.
        // A class that sets no model attribute is most likely a test case or
        // a helper: its `self` is not read as records.
        if !sets_model_attributes {
            self.plain_class(class);
        }
        let before = self.out.diagnostics.len();
        let model = self.read_model(class, sets_model_attributes);
        let diagnostics = self.out.diagnostics.split_off(before);
        self.out.candidates.push(Candidate {
            model,
            bases: written,
            sets_model_attributes,
            diagnostics,
            unrecognized: self.source.line_diagnostic(
                DiagnosticKind::UnrecognizedModelClass,
                class.name.range.start(),
            ),
        });
    }

    /// The fields and models used by the methods of a class that is not a
    /// model.
    fn plain_class(&mut self, class: &StmtClassDef) {
        if !self.read_code {
            return;
        }
        let (inherited_attributes, inherited_returns) = self.inherited(class);
        // Helpers can return what `setUpClass` assigned, and `setUpClass`
        // can assign what helpers return: each is read with the other known.
        let first = code::class_returns(
            &self.source,
            class,
            Owner::Plain(&inherited_attributes),
            &self.aliases,
            &inherited_returns,
            &code::NO_RETURNS,
        );
        let attributes = code::attributes(
            &self.source,
            class,
            &self.aliases,
            &first,
            &inherited_attributes,
        );
        let returns = code::class_returns(
            &self.source,
            class,
            Owner::Plain(&attributes),
            &self.aliases,
            &inherited_returns,
            &first,
        );
        self.out.plain_classes.push(PlainClass {
            name: class.name.as_str().to_string(),
            attributes: records_of(&attributes),
            returns: records_of(&returns),
        });
        let helpers = code::helpers(class);
        for stmt in &class.body {
            if let Stmt::FunctionDef(def) = stmt {
                let context = Context {
                    owner: Owner::Plain(&attributes),
                    aliases: &self.aliases,
                    helpers: &helpers,
                    returns: &returns,
                };
                let refs = code::refs(&self.source, def, context);
                self.out.code_refs.extend(refs);
            }
        }
    }

    /// Reads a class body as a model: identity, inheritance, fields, methods.
    /// `own_refs` reads what the methods use through `self`.
    fn read_model(&mut self, class: &StmtClassDef, own_refs: bool) -> ModelDef {
        let mut model = ModelDef {
            class_name: class.name.as_str().to_string(),
            name: None,
            inherit: Inherit::Absent,
            inherits: Vec::new(),
            base: self.model_base(class),
            auto: Written::Absent,
            table_query: false,
            sql_constraints: None,
            attributes: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            location: self.source.location(class.name.range.start()),
        };

        let helpers = code::helpers(class);
        // Statements run top to bottom, so a later assignment replaces an
        // earlier one, and one we cannot read leaves the value unknown.
        for stmt in &class.body {
            if sets_sql_constraints(stmt) {
                model.sql_constraints = Some(self.source.location(stmt.start()));
            }
            if let Some(name) = private_attribute(stmt)
                && !model.attributes.iter().any(|(known, _)| known == name)
            {
                let at = self.source.location(stmt.start());
                model.attributes.push((name.to_string(), at));
            }
            if let Some(table) = table_attribute(stmt) {
                match table {
                    Table::Auto(auto) => model.auto = auto,
                    Table::Query => model.table_query = true,
                }
            }
            if let Stmt::FunctionDef(def) = stmt {
                let created = method::single_create(def, class);
                model.methods.push(MethodDef {
                    name: def.name.as_str().to_string(),
                    params: method::params(def),
                    calls_super: method::calls_super(def),
                    super_keywords: method::super_keywords(def),
                    keyword_calls: method::keyword_calls(def),
                    signals_unsupported: method::signals_unsupported(def),
                    single_vals: created.vals.map(|at| self.source.location(at)),
                    created_reads: (created.reads.into_iter())
                        .map(|(path, at)| (path, self.source.location(at)))
                        .collect(),
                    first_param_compared: method::first_param_compared(def)
                        .into_iter()
                        .map(|(literal, at)| (literal, self.source.location(at)))
                        .collect(),
                    field_paths: method::field_paths(def)
                        .into_iter()
                        .map(|(decorator, paths, at)| FieldPaths {
                            decorator,
                            paths,
                            location: self.source.location(at),
                        })
                        .collect(),
                    code_refs: if own_refs && self.read_code {
                        let context = Context {
                            owner: Owner::Model,
                            aliases: &self.aliases,
                            helpers: &helpers,
                            returns: &code::NO_RETURNS,
                        };
                        code::refs(&self.source, def, context)
                    } else {
                        Vec::new()
                    },
                    values: helpers
                        .get(def.name.as_str())
                        .map(|keys| keys.iter().map(|key| key.name.clone()).collect())
                        .unwrap_or_default(),
                    returns: {
                        let context = Context {
                            owner: Owner::Model,
                            aliases: &self.aliases,
                            helpers: &helpers,
                            returns: &code::NO_RETURNS,
                        };
                        match code::returns(&self.source, def, context) {
                            Some(code::Ty::Records(root, path)) => Some(Records { root, path }),
                            _ => None,
                        }
                    },
                    fingerprint: method::fingerprint(def),
                    location: self.source.location(def.name.range.start()),
                });
                continue;
            }
            if let Some((target, value)) = field_assignment(stmt) {
                if let Some(field) = self.field(
                    model.name.as_ref(),
                    stmt.range(),
                    target.id.as_str(),
                    target.range.start(),
                    value,
                ) {
                    model.fields.push(field);
                }
                continue;
            }
            let Some(assignment) = model_attribute(stmt) else {
                continue;
            };
            match assignment.attribute {
                Attribute::Name => {
                    model.name = assignment.value.and_then(string).map(ModelName::new);
                    if model.name.is_none() {
                        self.report(DiagnosticKind::UnrecognizedName, assignment.range);
                    }
                }
                Attribute::Inherit => match assignment
                    .value
                    .and_then(|value| inherit(value, model.name.as_ref()))
                {
                    Some(inherit) => model.inherit = inherit,
                    None => {
                        model.inherit = Inherit::Absent;
                        self.report(DiagnosticKind::UnrecognizedInherit, assignment.range);
                    }
                },
                Attribute::Inherits => match assignment.value.and_then(delegations) {
                    Some(inherits) => model.inherits = inherits,
                    None => {
                        model.inherits.clear();
                        self.report(DiagnosticKind::UnrecognizedInherits, assignment.range);
                    }
                },
            }
        }

        model
    }

    /// Reports model classes defined inside a module-level compound
    /// statement, such as `for name in MODELS: class NewModel(models.Model)`
    /// in `test_import_export` (Odoo 19).
    fn nested_classes(&mut self, stmt: &Stmt) {
        let mut finder = NestedClasses {
            reader: self,
            found: Vec::new(),
        };
        finder.visit_stmt(stmt);
        for offset in finder.found {
            self.report_line(DiagnosticKind::NestedModelClass, offset);
        }
    }

    /// The field `name = value` declares, when the value is a field.
    fn field(
        &mut self,
        model: Option<&ModelName>,
        stmt: TextRange,
        name: &str,
        at: TextSize,
        value: &Expr,
    ) -> Option<FieldDef> {
        let declaration = field::field(value, model)?;
        let Field::Declared {
            field_type,
            comodel,
            attrs,
            params,
        } = declaration
        else {
            self.report(DiagnosticKind::UnrecognizedField, stmt);
            return None;
        };
        let comodel = match comodel {
            Comodel::Absent => None,
            Comodel::Named(name) => Some(name),
            Comodel::Unreadable => {
                // The field exists either way; only its comodel is unknown.
                self.report(DiagnosticKind::UnrecognizedComodel, stmt);
                None
            }
        };
        if self.read_code
            && let Some(comodel) = &comodel
        {
            let field = FieldName::new(name);
            let domain = code::field_domain(&self.source, value, &field, comodel);
            self.out.code_refs.extend(domain);
        }
        Some(FieldDef {
            name: FieldName::new(name),
            field_type,
            comodel,
            attrs,
            params: params
                .into_iter()
                .map(|(name, start)| (name, self.source.location(start)))
                .collect(),
            location: self.source.location(at),
        })
    }

    /// Fields set on a model class after its body, as Odoo does for a name
    /// that is a Python keyword: `global_ = fields.Boolean(...)` then
    /// `setattr(IrRule, 'global', global_)`.
    fn set_fields(&mut self, body: &[Stmt]) {
        let mut values: Vec<(&str, &Expr)> = Vec::new();
        for stmt in body {
            match stmt {
                Stmt::Assign(assign) => {
                    if let [Expr::Name(target)] = assign.targets.as_slice() {
                        values.push((target.id.as_str(), &assign.value));
                    }
                }
                Stmt::Expr(expr) => {
                    let Expr::Call(call) = &*expr.value else {
                        continue;
                    };
                    let (
                        Expr::Name(function),
                        [Expr::Name(class), Expr::StringLiteral(name), value],
                    ) = (&*call.func, call.arguments.args.as_ref())
                    else {
                        continue;
                    };
                    if function.id.as_str() != "setattr" || !call.arguments.keywords.is_empty() {
                        continue;
                    }
                    let value = match value {
                        Expr::Name(bound) => match values
                            .iter()
                            .rev()
                            .find(|(name, _)| *name == bound.id.as_str())
                        {
                            Some((_, value)) => *value,
                            None => continue,
                        },
                        written => written,
                    };
                    let class = class.id.as_str();
                    let Some(model_name) = self
                        .out
                        .models
                        .iter()
                        .chain(self.out.candidates.iter().map(|candidate| &candidate.model))
                        .find(|model| model.class_name == class)
                        .map(|model| model.name.clone())
                    else {
                        continue;
                    };
                    let Some(field) = self.field(
                        model_name.as_ref(),
                        stmt.range(),
                        name.value.to_str(),
                        name.range.start(),
                        value,
                    ) else {
                        continue;
                    };
                    let model = self
                        .out
                        .models
                        .iter_mut()
                        .find(|model| model.class_name == class)
                        .or_else(|| {
                            self.out
                                .candidates
                                .iter_mut()
                                .map(|candidate| &mut candidate.model)
                                .find(|model| model.class_name == class)
                        });
                    if let Some(model) = model {
                        model.fields.push(field);
                    }
                }
                _ => {}
            }
        }
    }

    /// The `odoo.models` class the model derives from, through its first
    /// base that is one or a model class defined above in this file. A base
    /// from another file leaves it unknown.
    fn model_base(&self, class: &StmtClassDef) -> ModelBase {
        let bases = class
            .arguments
            .as_deref()
            .map(|arguments| arguments.args.iter())
            .into_iter()
            .flatten();
        for base in bases {
            if is_model_base(base) {
                let name = match base {
                    Expr::Name(name) => name.id.as_str(),
                    Expr::Attribute(attribute) => attribute.attr.as_str(),
                    _ => continue,
                };
                return match name {
                    "Model" | "CachedModel" => ModelBase::Model,
                    "TransientModel" => ModelBase::Transient,
                    _ => ModelBase::Abstract,
                };
            }
            if let Expr::Name(name) = base
                && let Some(model) = self
                    .out
                    .models
                    .iter()
                    .rev()
                    .find(|model| model.class_name == name.id.as_str())
            {
                return model.base;
            }
        }
        ModelBase::Unknown
    }

    /// A base written as the name of a model class defined earlier in this
    /// file, for example `class WebsitePublishedMultiMixin(WebsitePublishedMixin)`
    /// in `website/models/mixins.py`. Python only sees classes defined above,
    /// so earlier models are the only ones that count. Bases imported from
    /// other files stay unrecognised here.
    fn is_model_class_in_this_file(&self, base: &Expr) -> bool {
        let Expr::Name(name) = base else {
            return false;
        };
        self.out
            .models
            .iter()
            .any(|model| model.class_name == name.id.as_str())
    }

    fn report(&mut self, kind: DiagnosticKind, range: TextRange) {
        let diagnostic = self.source.diagnostic(kind, range);
        self.out.diagnostics.push(diagnostic);
    }

    fn report_line(&mut self, kind: DiagnosticKind, offset: TextSize) {
        let diagnostic = self.source.line_diagnostic(kind, offset);
        self.out.diagnostics.push(diagnostic);
    }
}

/// `name = value` or `name: T = value` with a single, non-underscore name,
/// the only shapes a field declaration takes. Names starting with `_` are
/// model attributes (`_name`, `_order`, ...), never fields.
fn field_assignment(stmt: &Stmt) -> Option<(&ExprName, &Expr)> {
    let (target, value) = match stmt {
        Stmt::Assign(assign) => match assign.targets.as_slice() {
            [target] => (target, &*assign.value),
            _ => return None,
        },
        Stmt::AnnAssign(assign) => (&*assign.target, assign.value.as_deref()?),
        _ => return None,
    };
    match target {
        Expr::Name(name) if !name.id.as_str().starts_with('_') => Some((name, value)),
        _ => None,
    }
}

/// Finds model classes inside a compound statement; functions are skipped
/// because their bodies only run when called.
struct NestedClasses<'r, 'a> {
    reader: &'r Reader<'a>,
    found: Vec<TextSize>,
}

impl<'s> Visitor<'s> for NestedClasses<'_, '_> {
    fn visit_stmt(&mut self, stmt: &'s Stmt) {
        match stmt {
            Stmt::ClassDef(class) => {
                let is_model = class.arguments.as_deref().is_some_and(|arguments| {
                    arguments.args.iter().any(|base| {
                        is_model_base(base) || self.reader.is_model_class_in_this_file(base)
                    })
                });
                if is_model {
                    self.found.push(class.name.range.start());
                }
            }
            Stmt::FunctionDef(_) => {}
            other => walk_stmt(self, other),
        }
    }
}

/// Finds `env.ref("module.xmlid")` and `self.env.ref(...)` calls whose
/// first argument is a string literal.
#[derive(Default)]
struct EnvRefs {
    found: Vec<(Named, RefKind, TextSize)>,
    /// The string literals assigned to each name or attribute, as
    /// `self.report_name = "sale.report_saleorder"`.
    assigned: HashMap<String, Vec<String>>,
    /// Decimal precision names, as `digits="Product Price"`.
    precisions: Vec<(String, TextSize)>,
    /// The names and attributes assigned `env['ir.actions.report']`.
    reports: HashSet<String>,
    /// `alias = name` assignments, as (alias, name): resolved once the
    /// file is read, so their order does not matter.
    aliases: Vec<(String, String)>,
    /// Calls that render a report on a name or attribute: a report rendered
    /// by reference when the name holds `ir.actions.report`, else the kind
    /// kept, if any (`_render` is also how other models render templates).
    maybe_reports: Vec<(String, Named, TextSize, Option<RefKind>)>,
}

/// A record name as a call writes it.
enum Named {
    Literal(String),
    /// A name or attribute: the record name is the one string literal the
    /// file assigns to it.
    Bound(String),
}

impl EnvRefs {
    fn resolved(mut self) -> impl Iterator<Item = (String, RefKind, TextSize)> {
        // Flow-insensitive: a name assigned a report anywhere in the file is
        // a report everywhere in it, and so are its aliases.
        // shortcut: no data flow, upgrade if a false positive shows it matters.
        let mut reports = std::mem::take(&mut self.reports);
        loop {
            let found: Vec<String> = self
                .aliases
                .iter()
                .filter(|(alias, name)| reports.contains(name) && !reports.contains(alias))
                .map(|(alias, _)| alias.clone())
                .collect();
            if found.is_empty() {
                break;
            }
            reports.extend(found);
        }
        self.found.extend(self.maybe_reports.drain(..).filter_map(
            |(receiver, named, at, otherwise)| {
                let kind = if reports.contains(&receiver) {
                    RefKind::ReportRef
                } else {
                    otherwise?
                };
                Some((named, kind, at))
            },
        ));
        let assigned = self.assigned;
        self.found
            .into_iter()
            .filter_map(move |(written, kind, at)| {
                let name = match written {
                    Named::Literal(name) => name,
                    Named::Bound(key) => match assigned.get(&key)?.as_slice() {
                        [name] => name.clone(),
                        _ => return None,
                    },
                };
                Some((name, kind, at))
            })
    }
}

/// The key a name or an attribute is assigned under, as written:
/// `report_name`, `self.report_name`, `wizard.report.name`. `cls.x` is
/// `self.x`: what `setUpClass` sets, test methods read through `self`.
/// `None` for anything else, such as an attribute of a call's result, so
/// that two objects never share a key.
fn bound_key(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Name(name) => Some(match name.id.as_str() {
            "cls" => "self".to_string(),
            other => other.to_string(),
        }),
        Expr::Attribute(attribute) => Some(format!(
            "{}.{}",
            bound_key(&attribute.value)?,
            attribute.attr
        )),
        _ => None,
    }
}

/// Whether `expr` is `env['ir.actions.report']`, maybe with `sudo()` or
/// `with_context(...)` after it.
fn report_model(expr: &Expr) -> bool {
    match expr {
        Expr::Call(call) => match &*call.func {
            Expr::Attribute(attribute)
                if matches!(
                    attribute.attr.as_str(),
                    "sudo" | "with_context" | "with_company" | "with_user"
                ) =>
            {
                report_model(&attribute.value)
            }
            _ => false,
        },
        Expr::Subscript(subscript) => {
            matches!(&*subscript.slice, Expr::StringLiteral(model) if model.value.to_str() == "ir.actions.report")
                && match &*subscript.value {
                    Expr::Name(name) => name.id.as_str() == "env",
                    Expr::Attribute(env) => env.attr.as_str() == "env",
                    _ => false,
                }
        }
        _ => false,
    }
}

/// The record name a call's argument writes.
fn named(expr: &Expr) -> Option<Named> {
    match expr {
        Expr::StringLiteral(literal) => Some(Named::Literal(literal.value.to_str().to_string())),
        bound => bound_key(bound).map(Named::Bound),
    }
}

impl<'s> Visitor<'s> for EnvRefs {
    fn visit_stmt(&mut self, stmt: &'s Stmt) {
        if let Stmt::Assign(assign) = stmt {
            if report_model(&assign.value) {
                self.reports
                    .extend(assign.targets.iter().filter_map(bound_key));
            } else if let Some(name) = bound_key(&assign.value) {
                self.aliases.extend(
                    assign
                        .targets
                        .iter()
                        .filter_map(bound_key)
                        .map(|alias| (alias, name.clone())),
                );
            }
        }
        if let Stmt::Assign(assign) = stmt
            && let Expr::StringLiteral(literal) = &*assign.value
        {
            for key in assign.targets.iter().filter_map(bound_key) {
                let values = self.assigned.entry(key).or_default();
                let value = literal.value.to_str().to_string();
                if !values.contains(&value) {
                    values.push(value);
                }
            }
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'s Expr) {
        // `fields.Float(digits="Product Price")`.
        if let Expr::Call(call) = expr
            && let Some(keyword) = call.arguments.find_keyword("digits")
            && let Expr::StringLiteral(literal) = &keyword.value
        {
            self.precisions
                .push((literal.value.to_str().to_string(), literal.start()));
        }
        if let Expr::Call(call) = expr
            && let Expr::Attribute(attribute) = &*call.func
            && let Some(first) = call.arguments.args.first()
        {
            let env = match &*attribute.value {
                Expr::Name(name) => name.id.as_str() == "env",
                Expr::Attribute(env) => env.attr.as_str() == "env",
                _ => false,
            };
            match (attribute.attr.as_str(), first) {
                ("precision_get", Expr::StringLiteral(literal)) => self
                    .precisions
                    .push((literal.value.to_str().to_string(), literal.start())),
                ("ref", Expr::StringLiteral(literal)) if env => self.found.push((
                    Named::Literal(literal.value.to_str().to_string()),
                    RefKind::Python,
                    call.start(),
                )),
                // `ir.actions.report` finds a report by its `report_name`.
                ("_get_report_from_name", Expr::StringLiteral(literal)) => self.found.push((
                    Named::Literal(literal.value.to_str().to_string()),
                    RefKind::ReportName,
                    call.start(),
                )),
                ("_get_report_from_name", bound) => {
                    if let Some(key) = bound_key(bound) {
                        self.found
                            .push((Named::Bound(key), RefKind::ReportName, call.start()));
                    }
                }
                // Only `ir.actions.report` has these.
                // A report by reference: its `report_name`, else its external
                // id. On a receiver not known to hold `ir.actions.report`,
                // only a matching `report_name` counts for these, whose only
                // definitions are on that model, and nothing for `_render`.
                ("_render_qweb_pdf" | "_render_qweb_html" | "_render_qweb_text", first) => {
                    if let Some(named) = named(first) {
                        let receiver = &*attribute.value;
                        // `env.ref(...)` names a record of any model: it
                        // falls to the unknown receivers below.
                        if report_model(receiver) {
                            self.found.push((named, RefKind::ReportRef, call.start()));
                        } else if let Some(key) = bound_key(receiver) {
                            self.maybe_reports.push((
                                key,
                                named,
                                call.start(),
                                Some(RefKind::ReportName),
                            ));
                        } else {
                            self.found.push((named, RefKind::ReportName, call.start()));
                        }
                    }
                }
                ("_render" | "_get_report", first) => {
                    if let Some(named) = named(first) {
                        if report_model(&attribute.value) {
                            self.found.push((named, RefKind::ReportRef, call.start()));
                        } else if let Some(receiver) = bound_key(&attribute.value) {
                            self.maybe_reports
                                .push((receiver, named, call.start(), None));
                        }
                    }
                }
                _ => {}
            }
        }
        walk_expr(self, expr);
    }
}

/// The private attribute a class-level assignment sets: `_order` in
/// `_order = "name"`, annotated or not; not a dunder.
fn private_attribute(stmt: &Stmt) -> Option<&str> {
    let target = match stmt {
        Stmt::Assign(assign) => assign.targets.first(),
        Stmt::AnnAssign(assign) if assign.value.is_some() => Some(&*assign.target),
        _ => None,
    };
    let Some(Expr::Name(name)) = target else {
        return None;
    };
    let name = name.id.as_str();
    (name.starts_with('_') && !name.starts_with("__")).then_some(name)
}

/// `_sql_constraints = ...`, annotated or not.
fn sets_sql_constraints(stmt: &Stmt) -> bool {
    let target = match stmt {
        Stmt::Assign(assign) => assign.targets.first(),
        Stmt::AnnAssign(assign) if assign.value.is_some() => Some(&*assign.target),
        _ => None,
    };
    matches!(target, Some(Expr::Name(name)) if name.id.as_str() == "_sql_constraints")
}

/// A class body statement that decides whether the model has a table.
enum Table {
    /// `_auto = ...`.
    Auto(Written<bool>),
    /// `_table_query = ...`, or `_table_query` defined as a method or
    /// property.
    Query,
}

fn table_attribute(stmt: &Stmt) -> Option<Table> {
    let (target, value) = match stmt {
        Stmt::FunctionDef(def) if def.name.as_str() == "_table_query" => return Some(Table::Query),
        Stmt::Assign(assign) => (assign.targets.first()?, Some(&*assign.value)),
        Stmt::AnnAssign(assign) => (&*assign.target, assign.value.as_deref()),
        _ => return None,
    };
    let Expr::Name(name) = target else {
        return None;
    };
    match (name.id.as_str(), value) {
        ("_auto", Some(Expr::BooleanLiteral(literal))) => {
            Some(Table::Auto(Written::Value(literal.value)))
        }
        ("_auto", Some(_)) => Some(Table::Auto(Written::Unreadable)),
        ("_table_query", Some(_)) => Some(Table::Query),
        _ => None,
    }
}

/// An assignment to `_name`, `_inherit` or `_inherits` in a class body.
struct ModelAttribute<'a> {
    attribute: Attribute,
    /// `None` when the statement changes the value in a way that cannot be
    /// read statically, for example `_inherit += [...]`.
    value: Option<&'a Expr>,
    range: TextRange,
}

/// Recognises `x = ...`, `x: T = ...` and `x += ...` for the model attributes.
/// An annotation without a value assigns nothing and is skipped.
fn model_attribute(stmt: &Stmt) -> Option<ModelAttribute<'_>> {
    let (attribute, value) = match stmt {
        Stmt::Assign(assign) => (
            assign.targets.iter().find_map(attribute_name)?,
            Some(&*assign.value),
        ),
        Stmt::AnnAssign(assign) => (
            attribute_name(&assign.target)?,
            Some(assign.value.as_deref()?),
        ),
        Stmt::AugAssign(assign) => (attribute_name(&assign.target)?, None),
        _ => return None,
    };
    Some(ModelAttribute {
        attribute,
        value,
        range: stmt.range(),
    })
}

fn attribute_name(target: &Expr) -> Option<Attribute> {
    let Expr::Name(name) = target else {
        return None;
    };
    MODEL_ATTRIBUTES
        .into_iter()
        .find_map(|(written, attribute)| (name.id.as_str() == written).then_some(attribute))
}

/// `Name` or `a.b.Name`, as written; `None` for anything else, such as a
/// call or a subscript.
/// What a class's bases give it, the first base winning as in Python:
/// a base defined earlier in this file, or one the file imports.
impl Reader<'_> {
    fn inherited(&self, class: &StmtClassDef) -> (code::Attributes, code::Returns) {
        let mut attributes = code::Attributes::new();
        let mut returns = code::Returns::new();
        let bases: Vec<&Expr> = class
            .arguments
            .as_deref()
            .map(|arguments| arguments.args.iter().collect())
            .unwrap_or_default();
        for base in bases.into_iter().rev() {
            let Some(written) = dotted_name(base) else {
                continue;
            };
            let found = self
                .out
                .plain_classes
                .iter()
                .rev()
                .find(|known| known.name == written)
                .cloned()
                .or_else(|| {
                    let full = self.full_name(&written)?;
                    (self.bases?)(&full)
                });
            let Some(found) = found else {
                continue;
            };
            for (name, records) in found.attributes {
                attributes.insert(name, Some(code::Ty::Records(records.root, records.path)));
            }
            for (name, records) in found.returns {
                returns.insert(name, Some(code::Ty::Records(records.root, records.path)));
            }
        }
        (attributes, returns)
    }

    /// The full dotted name of a name as written: `TestStockCommon` or
    /// `common.TestStockCommon`, through the file's imports.
    fn full_name(&self, written: &str) -> Option<String> {
        let (first, rest) = match written.split_once('.') {
            Some((first, rest)) => (first, Some(rest)),
            None => (written, None),
        };
        let full = self.imported.get(first)?;
        Some(match rest {
            Some(rest) => format!("{full}.{rest}"),
            None => full.clone(),
        })
    }
}

/// The records each name holds, for those that hold records.
fn records_of(types: &HashMap<String, Option<code::Ty>>) -> Vec<(String, Records)> {
    let mut found: Vec<(String, Records)> = types
        .iter()
        .filter_map(|(name, ty)| match ty {
            Some(code::Ty::Records(root, path)) => Some((
                name.clone(),
                Records {
                    root: root.clone(),
                    path: path.clone(),
                },
            )),
            _ => None,
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

/// Every name the module-level imports of `body` bind, by full dotted
/// name. Relative imports start from `package`; without it they are left
/// out.
fn imported(body: &[Stmt], package: Option<&str>) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for stmt in body {
        match stmt {
            Stmt::Import(import) => {
                for alias in &import.names {
                    let module = alias.name.as_str();
                    match &alias.asname {
                        Some(asname) => {
                            names.insert(asname.as_str().to_string(), module.to_string());
                        }
                        None => {
                            let first = module.split('.').next().unwrap_or(module);
                            names.insert(first.to_string(), first.to_string());
                        }
                    }
                }
            }
            Stmt::ImportFrom(import) => {
                let module = import.module.as_ref().map(|module| module.as_str());
                let from = if import.level == 0 {
                    module.map(str::to_string)
                } else {
                    let Some(package) = package else {
                        continue;
                    };
                    let parts: Vec<&str> = package.split('.').collect();
                    let up = import.level as usize - 1;
                    if up >= parts.len() {
                        continue;
                    }
                    let base = parts[..parts.len() - up].join(".");
                    Some(match module {
                        Some(module) => format!("{base}.{module}"),
                        None => base,
                    })
                };
                let Some(from) = from else {
                    continue;
                };
                for alias in &import.names {
                    let name = alias.name.as_str();
                    if name == "*" {
                        continue;
                    }
                    let bound = alias.asname.as_ref().map_or(name, |asname| asname.as_str());
                    names.insert(bound.to_string(), format!("{from}.{name}"));
                }
            }
            _ => {}
        }
    }
    names
}

fn dotted_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Name(name) => Some(name.id.as_str().to_string()),
        Expr::Attribute(attribute) => Some(format!(
            "{}.{}",
            dotted_name(&attribute.value)?,
            attribute.attr.as_str()
        )),
        _ => None,
    }
}

/// `models.Model`, `odoo.models.Model` or a bare `Model`, and the same for
/// every other name in [`MODEL_BASES`].
fn is_model_base(base: &Expr) -> bool {
    match base {
        Expr::Name(name) => MODEL_BASES.contains(&name.id.as_str()),
        Expr::Attribute(attribute) => {
            let from_models = match &*attribute.value {
                Expr::Name(module) => module.id.as_str() == "models",
                Expr::Attribute(module) => module.attr.as_str() == "models",
                _ => false,
            };
            from_models && MODEL_BASES.contains(&attribute.attr.as_str())
        }
        _ => false,
    }
}

/// A string literal, implicit concatenation included; nothing else.
fn string(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::StringLiteral(literal) => Some(literal.value.to_str()),
        _ => None,
    }
}

/// A string, or a list or tuple whose items are all strings. `_name`, alone
/// or as a list item, refers to the value assigned to `_name` above it in the
/// same class body: `_inherit = _name` (`website/models/ir_module_module.py`,
/// Odoo 18) and `_inherit = [_name, "stock.invoice.state.mixin"]`
/// (`stock_picking_invoicing`, OCA 19.0).
fn inherit(expr: &Expr, name: Option<&ModelName>) -> Option<Inherit> {
    let model_name = |item: &Expr| match item {
        Expr::Name(reference) if reference.id.as_str() == "_name" => name.cloned(),
        other => string(other).map(ModelName::new),
    };
    match expr {
        Expr::List(ExprList { elts, .. }) | Expr::Tuple(ExprTuple { elts, .. }) => elts
            .iter()
            .map(model_name)
            .collect::<Option<Vec<_>>>()
            .map(Inherit::List),
        single => model_name(single).map(Inherit::Single),
    }
}

/// A dict literal whose keys and values are all strings. A repeated key keeps
/// its first position and its last value, exactly as a Python dict does.
fn delegations(expr: &Expr) -> Option<Vec<Delegation>> {
    let Expr::Dict(dict) = expr else {
        return None;
    };
    let mut entries: Vec<Delegation> = Vec::with_capacity(dict.items.len());
    for item in &dict.items {
        let parent = ModelName::new(string(item.key.as_ref()?)?);
        let field = FieldName::new(string(&item.value)?);
        match entries.iter_mut().find(|entry| entry.parent == parent) {
            Some(entry) => entry.field = field,
            None => entries.push(Delegation { parent, field }),
        }
    }
    Some(entries)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use pontix_core::Location;

    use super::*;

    const FILE: &str = "models/sale_order.py";

    fn parse(lines: &[&str]) -> PythonFile {
        parse_python(Path::new(FILE), &lines.join("\n"))
    }

    fn only_model(file: &PythonFile) -> &ModelDef {
        assert_eq!(file.models.len(), 1, "expected one model: {file:?}");
        &file.models[0]
    }

    fn name(value: &str) -> ModelName {
        ModelName::new(value)
    }

    #[test]
    fn fields_set_on_the_class_after_its_body_are_read() {
        let file = parse(&[
            "from odoo import fields, models",
            "",
            "class IrRule(models.Model):",
            "    _name = 'ir.rule'",
            "    name = fields.Char()",
            "",
            "global_ = fields.Boolean(compute='_compute_global', store=True)",
            "setattr(IrRule, 'global', global_)",
            "setattr(IrRule, 'other', fields.Char())",
            "setattr(Unknown, 'lost', fields.Char())",
            "setattr(IrRule, 'not_a_field', 3)",
        ]);
        let fields: Vec<&str> = only_model(&file)
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .collect();
        assert_eq!(fields, ["name", "global", "other"]);
        assert_eq!(only_model(&file).fields[1].location.line.get(), 8);
    }

    #[test]
    fn reads_name_inherit_and_inherits() {
        let file = parse(&[
            "from odoo import fields, models",
            "",
            "",
            "class ResUsers(models.Model):",
            "    _name = 'res.users'",
            "    _inherit = ['mail.thread', 'avatar.mixin']",
            "    _inherits = {'res.partner': 'partner_id'}",
        ]);
        let model = only_model(&file);
        assert_eq!(model.class_name, "ResUsers");
        assert_eq!(model.name, Some(name("res.users")));
        assert_eq!(
            model.inherit,
            Inherit::List(vec![name("mail.thread"), name("avatar.mixin")])
        );
        assert_eq!(
            model.inherits,
            [Delegation {
                parent: name("res.partner"),
                field: FieldName::new("partner_id"),
            }]
        );
        assert_eq!(model.location.to_string(), format!("{FILE}:4"));
        assert!(file.diagnostics.is_empty());
    }

    #[test]
    fn string_inherit_is_single_and_tuple_is_a_list() {
        let file = parse(&[
            "class A(models.Model):",
            "    _inherit = 'sale.order'",
            "class B(models.Model):",
            "    _inherit = ('sale.order',)",
        ]);
        assert_eq!(file.models[0].inherit, Inherit::Single(name("sale.order")));
        assert_eq!(
            file.models[1].inherit,
            Inherit::List(vec![name("sale.order")])
        );
    }

    #[test]
    fn recognises_every_model_base() {
        let file = parse(&[
            "class A(models.Model): pass",
            "class B(models.AbstractModel): pass",
            "class C(models.TransientModel): pass",
            "class D(odoo.models.Model): pass",
            "class E(Model): pass",
            "class F(models.Model, SomeMixin): pass",
            "class G(models.BaseModel): pass",
            "class H(models.CachedModel): pass",
        ]);
        let classes: Vec<&str> = file.models.iter().map(|m| m.class_name.as_str()).collect();
        assert_eq!(classes, ["A", "B", "C", "D", "E", "F", "G", "H"]);
        assert_eq!(file.models[7].base, ModelBase::Model);
    }

    #[test]
    fn finds_env_ref_calls_anywhere() {
        let file = parse(&[
            "GROUP = 'base.group_user'",
            "class Order(models.Model):",
            "    _name = 'sale.order'",
            "    def action(self):",
            "        template = self.env.ref('sale.email_template_edi_sale')",
            "        return self.env.ref(GROUP)",
            "def hook(env):",
            "    env.ref(\"base.main_company\").write({})",
        ]);
        let refs: Vec<(&str, u32)> = file
            .xmlid_refs
            .iter()
            .map(|r| (r.xmlid.as_str(), r.location.line.get()))
            .collect();
        assert_eq!(
            refs,
            [
                ("sale.email_template_edi_sale", 5),
                ("base.main_company", 8)
            ]
        );
    }

    #[test]
    fn decimal_precisions_are_read_from_digits_and_precision_get() {
        let file = parse(&[
            "class Line(models.Model):",
            "    _name = 'sale.line'",
            "    qty = fields.Float(digits='Product Unit of Measure')",
            "    price = fields.Float(digits=(16, 2))",
            "    def _round(self):",
            "        return self.env['decimal.precision'].precision_get('Discount')",
        ]);
        let found: Vec<(&str, u32)> = file
            .precision_refs
            .iter()
            .map(|(name, at)| (name.as_str(), at.line.get()))
            .collect();
        assert_eq!(found, [("Product Unit of Measure", 3), ("Discount", 6)]);
    }

    #[test]
    fn domains_of_field_definitions_are_read_on_the_comodel() {
        let file = parse(&[
            "class Profile(models.Model):",
            "    _name = 'asset.profile'",
            "    account_id = fields.Many2one(",
            "        'account.account',",
            "        domain=[('deprecated', '=', False), '|', ('company_id.name', '!=', 'x')],",
            "    )",
            "    uom_id = fields.Many2one(",
            "        comodel_name='uom.uom',",
            "        domain=\"[('category_id', '=', uom_category_id)]\",",
            "    )",
            "    partner_id = fields.Many2one(domain=[('active', '=', True)])",
            "    user_id = fields.Many2one('res.users', domain=lambda self: [('share', '=', False)])",
        ]);
        let refs: Vec<String> = file
            .code_refs
            .iter()
            .map(|r| match &r.root {
                pontix_core::CodeRoot::Comodel(field) => format!(
                    "{} {}:{} {}",
                    field.1,
                    field.0,
                    r.path.join("."),
                    r.location.line
                ),
                other => format!("{other:?}"),
            })
            .collect();
        // Without a comodel or with a callable, the domain is left alone.
        assert_eq!(
            refs,
            [
                "account_id account.account:deprecated 5",
                "account_id account.account:company_id.name 5",
                "uom_id uom.uom:category_id 9",
            ]
        );
    }

    #[test]
    fn reports_found_by_name_are_read_from_literals_and_names_bound_once() {
        let file = parse(&[
            "class TestReport(TransactionCase):",
            "    def setUp(self):",
            "        self.report_name = 'report_csv.partner_csv'",
            "        self.report = self.env['ir.actions.report']._get_report_from_name(self.report_name)",
            "    def test_sale(self):",
            "        Report = self.env['ir.actions.report']",
            "        Report._get_report_from_name('sale.report_saleorder')",
            "        name = 'a.one'",
            "        name = 'a.two'",
            "        Report._get_report_from_name(name)",
            "        Report._get_report_from_name(self.unknown)",
        ]);
        let refs: Vec<(&str, RefKind, u32)> = file
            .xmlid_refs
            .iter()
            .map(|r| (r.xmlid.as_str(), r.kind, r.location.line.get()))
            .collect();
        // A name bound to two values is left alone.
        assert_eq!(
            refs,
            [
                ("report_csv.partner_csv", RefKind::ReportName, 4),
                ("sale.report_saleorder", RefKind::ReportName, 7),
            ]
        );
    }

    #[test]
    fn reports_rendered_by_reference_are_read_on_report_records_only() {
        let file = parse(&[
            "class TestReport(TransactionCase):",
            "    def setUp(self):",
            "        self.report_name = 'mod.report_one'",
            "        report_obj = self.env['ir.actions.report']",
            "        report_object = report_obj",
            "        report_object._render(self.report_name, [1], False)",
            "        self.env['ir.actions.report'].sudo()._render_qweb_pdf('mod.action_two', [1])",
            "        self.env['ir.qweb']._render('mod.template', {})",
            "        view._render('mod.template2', {})",
            "        self.anything._render_qweb_html('mod.report_three', [1])",
            "        self.env.ref('mod.action_four')._render_qweb_pdf('mod.report_four', [1])",
            "        (self.anything or x)._render_qweb_text('mod.report_five', [1])",
        ]);
        let refs: Vec<(&str, RefKind, u32)> = file
            .xmlid_refs
            .iter()
            .map(|r| (r.xmlid.as_str(), r.kind, r.location.line.get()))
            .collect();
        // `ir.qweb` and other models render templates with `_render` too;
        // on a receiver not known to be a report, `env.ref(...)` included,
        // the `_render_qweb_*` methods only count as a `report_name`, never
        // as an external id.
        assert_eq!(
            refs,
            [
                ("mod.action_two", RefKind::ReportRef, 7),
                ("mod.report_four", RefKind::ReportName, 11),
                ("mod.action_four", RefKind::Python, 11),
                ("mod.report_five", RefKind::ReportName, 12),
                ("mod.report_one", RefKind::ReportRef, 6),
                ("mod.report_three", RefKind::ReportName, 10),
            ]
        );
    }

    #[test]
    fn names_are_bound_per_object_and_aliases_in_any_order() {
        let file = parse(&[
            "class TestReport(TransactionCase):",
            "    @classmethod",
            "    def setUpClass(cls):",
            "        cls.report_name = 'mod.report_one'",
            "    def test_alias_first(self):",
            "        report_alias = report_obj",
            "        report_alias._render(self.report_name, [1])",
            "    def test_late(self):",
            "        report_obj = self.env['ir.actions.report']",
            "    def test_other(self):",
            "        wizard.report = self.env['ir.actions.report']",
            "        other.report._render('mod.report_two', [1])",
            "        other.name = 'mod.report_three'",
            "        self.env['ir.actions.report']._render(wizard.name, [1])",
        ]);
        let refs: Vec<(&str, RefKind, u32)> = file
            .xmlid_refs
            .iter()
            .map(|r| (r.xmlid.as_str(), r.kind, r.location.line.get()))
            .collect();
        // `cls.report_name` is read as `self.report_name`; `other.report`
        // is not `wizard.report`, and `wizard.name` was never assigned.
        assert_eq!(refs, [("mod.report_one", RefKind::ReportRef, 7)]);
    }

    #[test]
    fn the_base_and_table_attributes_decide_the_table() {
        let file = parse(&[
            "class A(models.Model): pass",
            "class B(models.AbstractModel): pass",
            "class C(models.TransientModel): pass",
            "class D(B): pass",
            "class Report(models.Model):",
            "    _auto = False",
            "class Query(models.Model):",
            "    @property",
            "    def _table_query(self):",
            "        return 'SELECT 1'",
            "class Flag(models.Model):",
            "    _auto = AUTO",
        ]);
        let tables: Vec<(ModelBase, Written<bool>, bool)> = file
            .models
            .iter()
            .map(|model| (model.base, model.auto.clone(), model.table_query))
            .collect();
        assert_eq!(
            tables,
            [
                (ModelBase::Model, Written::Absent, false),
                (ModelBase::Abstract, Written::Absent, false),
                (ModelBase::Transient, Written::Absent, false),
                (ModelBase::Abstract, Written::Absent, false),
                (ModelBase::Model, Written::Value(false), false),
                (ModelBase::Model, Written::Absent, true),
                (ModelBase::Model, Written::Unreadable, false),
            ]
        );
    }

    #[test]
    fn where_a_class_sets_sql_constraints_is_kept() {
        let file = parse(&[
            "class A(models.Model):",
            "    _name = 'a'",
            "    _sql_constraints = [('uniq', 'unique(name)', 'Unique')]",
            "class B(models.Model):",
            "    _name = 'b'",
            "    _uniq = models.Constraint('unique(name)', 'Unique')",
            "    _sql_constraints: list = []",
        ]);
        let lines: Vec<Option<u32>> = file
            .models
            .iter()
            .map(|model| model.sql_constraints.as_ref().map(|at| at.line.get()))
            .collect();
        assert_eq!(lines, [Some(3), Some(7)]);
    }

    #[test]
    fn private_class_attributes_are_kept_where_first_set() {
        let file = parse(&[
            "class A(models.Model):",
            "    _name = 'a'",
            "    __slots__ = ()",
            "    _table_query: str = 'SELECT 1 AS id'",
            "    name = fields.Char()",
            "    _name = 'b'",
        ]);
        let found: Vec<(&str, u32)> = file.models[0]
            .attributes
            .iter()
            .map(|(name, at)| (name.as_str(), at.line.get()))
            .collect();
        assert_eq!(found, [("_name", 2), ("_table_query", 4)]);
    }

    #[test]
    fn fields_keep_the_arguments_that_decide_storage() {
        let file = parse(&[
            "class Order(models.Model):",
            "    _name = 'sale.order'",
            "    amount = fields.Monetary(compute='_compute_amount', store=True)",
        ]);
        let attrs = &file.models[0].fields[0].attrs;
        assert_eq!(attrs.compute, Written::Value("_compute_amount".to_string()));
        assert_eq!(attrs.store, Written::Value(true));
    }

    #[test]
    fn a_model_class_defined_earlier_counts_as_a_base() {
        let file = parse(&[
            "class PublishedMixin(models.AbstractModel):",
            "    _name = 'published.mixin'",
            "class PublishedMultiMixin(PublishedMixin):",
            "    _name = 'published.multi.mixin'",
        ]);
        let names: Vec<Option<&str>> = file
            .models
            .iter()
            .map(|model| model.name.as_ref().map(ModelName::as_str))
            .collect();
        assert_eq!(
            names,
            [Some("published.mixin"), Some("published.multi.mixin")]
        );
        assert!(file.diagnostics.is_empty());
    }

    #[test]
    fn a_model_class_defined_later_does_not_count() {
        let file = parse(&[
            "class Early(Late):",
            "    _name = 'early'",
            "class Late(models.Model):",
            "    _name = 'late'",
        ]);
        assert_eq!(only_model(&file).class_name, "Late");
        assert_eq!(file.candidates[0].bases, ["Late"]);
    }

    #[test]
    fn annotated_assignment_is_read_and_bare_annotation_is_not() {
        let file = parse(&[
            "class A(models.Model):",
            "    _name: str = 'a.model'",
            "    _inherit: list",
        ]);
        let model = only_model(&file);
        assert_eq!(model.name, Some(name("a.model")));
        assert_eq!(model.inherit, Inherit::Absent);
        assert!(file.diagnostics.is_empty());
    }

    #[test]
    fn inherit_may_refer_to_name_assigned_above() {
        let file = parse(&[
            "class A(models.Model):",
            "    _name = 'ir.module.module'",
            "    _inherit = _name",
            "class B(models.Model):",
            "    _inherit = _name",
        ]);
        assert_eq!(
            file.models[0].inherit,
            Inherit::Single(name("ir.module.module"))
        );
        assert_eq!(file.models[1].inherit, Inherit::Absent);
        assert_eq!(file.diagnostics.len(), 1);
        assert_eq!(file.diagnostics[0].snippet, "_inherit = _name");
    }

    #[test]
    fn inherit_lists_may_name_the_model_itself() {
        let file = parse(&[
            "class StockMove(models.Model):",
            "    _name = 'stock.move'",
            "    _inherit = [",
            "        _name,",
            "        'stock.invoice.state.mixin',",
            "    ]",
        ]);
        assert_eq!(
            only_model(&file).inherit,
            Inherit::List(vec![name("stock.move"), name("stock.invoice.state.mixin")])
        );
        assert!(file.diagnostics.is_empty());
    }

    #[test]
    fn last_assignment_wins() {
        let file = parse(&[
            "class A(models.Model):",
            "    _name = 'first'",
            "    _name = 'second'",
        ]);
        assert_eq!(only_model(&file).name, Some(name("second")));
    }

    #[test]
    fn repeated_inherits_key_keeps_its_last_value() {
        let file = parse(&[
            "class A(models.Model):",
            "    _inherits = {'res.partner': 'old_id', 'res.company': 'company_id', 'res.partner': 'partner_id'}",
        ]);
        let fields: Vec<&str> = only_model(&file)
            .inherits
            .iter()
            .map(|entry| entry.field.as_str())
            .collect();
        assert_eq!(fields, ["partner_id", "company_id"]);
    }

    #[test]
    fn unreadable_values_are_reported_verbatim() {
        let file = parse(&[
            "class A(models.Model):",
            "    _name = MODEL_NAME",
            "    _inherit = [",
            "        'mail.thread',",
            "        BASE,",
            "    ]",
            "    _inherits = {**PARENTS}",
            "    _inherit += ['x']",
        ]);
        let model = only_model(&file);
        assert_eq!(model.name, None);
        assert_eq!(model.inherit, Inherit::Absent);
        assert!(model.inherits.is_empty());

        let seen: Vec<(DiagnosticKind, String, &str)> = file
            .diagnostics
            .iter()
            .map(|d| (d.kind, d.location.to_string(), d.snippet.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                (
                    DiagnosticKind::UnrecognizedName,
                    format!("{FILE}:2"),
                    "_name = MODEL_NAME"
                ),
                (
                    DiagnosticKind::UnrecognizedInherit,
                    format!("{FILE}:3"),
                    "_inherit = [\n        'mail.thread',\n        BASE,\n    ]",
                ),
                (
                    DiagnosticKind::UnrecognizedInherits,
                    format!("{FILE}:7"),
                    "_inherits = {**PARENTS}"
                ),
                (
                    DiagnosticKind::UnrecognizedInherit,
                    format!("{FILE}:8"),
                    "_inherit += ['x']"
                ),
            ]
        );
    }

    #[test]
    fn a_later_unreadable_assignment_clears_the_earlier_value() {
        let file = parse(&[
            "class A(models.Model):",
            "    _inherit = 'sale.order'",
            "    _inherit = PARENT",
        ]);
        assert_eq!(only_model(&file).inherit, Inherit::Absent);
        assert_eq!(file.diagnostics.len(), 1);
    }

    #[test]
    fn plain_classes_are_ignored() {
        let file = parse(&[
            "class Helper:",
            "    _cache = {}",
            "class Wizard(models.Model):",
            "    class Inner(models.Model):",
            "        _name = 'not.module.level'",
        ]);
        assert_eq!(only_model(&file).class_name, "Wizard");
        assert!(file.diagnostics.is_empty());
    }

    #[test]
    fn classes_on_unknown_bases_become_candidates() {
        let file = parse(&[
            "class SaleOrder(CustomBase):",
            "    _inherit = 'sale.order'",
            "    note = Char()",
            "class Passkeys(res_users.CheckIdentity):",
            "    pass",
            "class Built(make_base()):",
            "    _inherit = 'res.partner'",
        ]);
        assert!(file.models.is_empty());
        let candidates: Vec<(&str, Vec<&str>, bool, usize)> = file
            .candidates
            .iter()
            .map(|c| {
                (
                    c.model.class_name.as_str(),
                    c.bases.iter().map(String::as_str).collect(),
                    c.sets_model_attributes,
                    c.diagnostics.len(),
                )
            })
            .collect();
        assert_eq!(
            candidates,
            [
                ("SaleOrder", vec!["CustomBase"], true, 1),
                ("Passkeys", vec!["res_users.CheckIdentity"], false, 0),
            ]
        );
        assert_eq!(
            file.candidates[0].model.inherit,
            Inherit::Single(name("sale.order"))
        );
        assert_eq!(
            file.candidates[0].unrecognized.snippet,
            "class SaleOrder(CustomBase):"
        );
        // A base that is not a name cannot be resolved later either.
        let seen: Vec<(DiagnosticKind, &str)> = file
            .diagnostics
            .iter()
            .map(|d| (d.kind, d.snippet.as_str()))
            .collect();
        assert_eq!(
            seen,
            [(
                DiagnosticKind::UnrecognizedModelClass,
                "class Built(make_base()):"
            )]
        );
    }

    #[test]
    fn invalid_python_is_one_syntax_error_and_no_models() {
        let file = parse(&[
            "class A(models.Model):",
            "    _name = ",
            "class B(models.Model): pass",
        ]);
        assert!(file.models.is_empty());
        assert_eq!(file.diagnostics.len(), 1);
        assert_eq!(file.diagnostics[0].kind, DiagnosticKind::SyntaxError);
        assert_eq!(
            file.diagnostics[0].location.to_string(),
            format!("{FILE}:2")
        );
        assert_eq!(file.diagnostics[0].snippet, "    _name = ");
    }

    #[test]
    fn reads_fields_and_methods_in_source_order() {
        let file = parse(&[
            "class SaleOrder(models.Model):",
            "    _inherit = 'sale.order'",
            "",
            "    partner_id = fields.Many2one(ondelete='restrict')",
            "    carrier_id: fields.Many2one = fields.Many2one('delivery.carrier')",
            "    _sql_constraints = [('name_uniq', 'unique(name)', 'Must be unique')]",
            "    _name_uniq = models.Constraint('UNIQUE(name)', 'Must be unique')",
            "",
            "    def action_confirm(self):",
            "        return super().action_confirm()",
        ]);
        let model = only_model(&file);
        let fields: Vec<(&str, &str, Option<&str>, String)> = model
            .fields
            .iter()
            .map(|f| {
                (
                    f.name.as_str(),
                    f.field_type.as_str(),
                    f.comodel.as_ref().map(ModelName::as_str),
                    f.location.to_string(),
                )
            })
            .collect();
        assert_eq!(
            fields,
            [
                ("partner_id", "Many2one", None, format!("{FILE}:4")),
                (
                    "carrier_id",
                    "Many2one",
                    Some("delivery.carrier"),
                    format!("{FILE}:5")
                ),
            ]
        );
        let method = &model.methods[0];
        assert_eq!(model.methods.len(), 1);
        assert_eq!(method.name, "action_confirm");
        assert!(method.params.is_empty());
        assert!(method.calls_super);
        assert_eq!(
            method.location,
            Location::new(FILE, NonZeroU32::new(9).expect("nine is not zero"))
        );
        assert!(file.diagnostics.is_empty());
    }

    #[test]
    fn unreadable_fields_are_reported_and_unreadable_comodels_keep_the_field() {
        let file = parse(&[
            "class A(models.Model):",
            "    name = Char(string='Name')",
            "    partner_id = fields.Many2one(PARTNER)",
        ]);
        let model = only_model(&file);
        assert_eq!(model.fields.len(), 1);
        assert_eq!(model.fields[0].name.as_str(), "partner_id");
        assert_eq!(model.fields[0].comodel, None);
        let kinds: Vec<(DiagnosticKind, &str)> = file
            .diagnostics
            .iter()
            .map(|d| (d.kind, d.snippet.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                (
                    DiagnosticKind::UnrecognizedField,
                    "name = Char(string='Name')"
                ),
                (
                    DiagnosticKind::UnrecognizedComodel,
                    "partner_id = fields.Many2one(PARTNER)"
                ),
            ]
        );
    }

    #[test]
    fn collects_imports_that_run_on_import() {
        let file = parse(&[
            "from . import models, wizard",
            "from .models import sale_order as so",
            "from .. import tools",
            "import odoo.addons.sale.models, logging",
            "try:",
            "    from . import optional",
            "except ImportError:",
            "    from .vendor import fallback",
            "def helper():",
            "    from . import lazy",
            "class Thing:",
            "    from . import inside_class",
        ]);
        let seen: Vec<(u32, Option<&str>, Vec<&str>, String)> = file
            .imports
            .iter()
            .map(|import| {
                (
                    import.level,
                    import.module.as_deref(),
                    import.names.iter().map(String::as_str).collect(),
                    import.location.to_string(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                (1, None, vec!["models", "wizard"], format!("{FILE}:1")),
                (1, Some("models"), vec!["sale_order"], format!("{FILE}:2")),
                (2, None, vec!["tools"], format!("{FILE}:3")),
                (
                    0,
                    Some("odoo.addons.sale.models"),
                    vec![],
                    format!("{FILE}:4")
                ),
                (0, Some("logging"), vec![], format!("{FILE}:4")),
                (1, None, vec!["optional"], format!("{FILE}:6")),
            ]
        );
        assert_eq!(
            file.imports[1].statement,
            "from .models import sale_order as so"
        );
        assert_eq!(
            file.bound_names,
            [
                "models", "wizard", "so", "tools", "odoo", "logging", "optional", "helper", "Thing"
            ]
        );
        assert_eq!(file.imports[1].bindings, ["so"]);
        assert_eq!(file.imports[3].bindings, ["odoo"]);
    }

    #[test]
    fn bound_names_cover_assignments_and_unpacking() {
        let file = parse(&[
            "NOTICE = 'deprecated'",
            "a, (b, *rest) = 1, (2, 3)",
            "TIMEOUT: int = 5",
            "declared_only: int",
            "if True:",
            "    FLAG = True",
        ]);
        assert_eq!(
            file.bound_names,
            ["NOTICE", "a", "b", "rest", "TIMEOUT", "FLAG"]
        );
    }

    #[test]
    fn model_classes_in_compound_statements_are_reported_not_read() {
        let file = parse(&[
            "for name, field in MODELS:",
            "    class NewModel(models.Model):",
            "        _name = f'export.{name}'",
            "if DEBUG:",
            "    class Helper:",
            "        pass",
            "def factory():",
            "    class Built(models.Model):",
            "        pass",
        ]);
        assert!(file.models.is_empty());
        let seen: Vec<(DiagnosticKind, &str)> = file
            .diagnostics
            .iter()
            .map(|d| (d.kind, d.snippet.as_str()))
            .collect();
        assert_eq!(
            seen,
            [(
                DiagnosticKind::NestedModelClass,
                "    class NewModel(models.Model):"
            )]
        );
    }
}
