//! The Odoo framework's own Python files (`odoo/tools`, `odoo/orm`, ...):
//! the names each module binds, the methods of its classes, and which of
//! them core marks as deprecated.
//!
//! Core marks a deprecation in two ways, both read here: a
//! `warnings.warn(..., DeprecationWarning)` that runs every time the
//! function does (a statement of its body, not one inside a condition), or
//! a docstring that starts with "Deprecated".

pub use super::config::ConfigKey;
use std::path::Path;

use pontix_core::{CodeRoot, Location, ModelName};
use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{Expr, ExprContext, Stmt, StmtClassDef, StmtFunctionDef};
use ruff_python_parser::parse_module;
use ruff_text_size::Ranged;

use crate::source::SourceFile;

/// What one framework module defines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameworkFile {
    /// Names bound at module level, in source order.
    pub bindings: Vec<Binding>,
    /// Modules imported with `from module import *`.
    pub stars: Vec<String>,
    /// A module-level `__getattr__`: other names may exist at run time.
    pub dynamic: bool,
    /// A `DeprecationWarning` raised when the module is imported.
    pub deprecated: Option<Location>,
    /// Classes defined at module level, with their members.
    pub classes: Vec<FrameworkClass>,
    /// Whether the file could be parsed at all.
    pub parsed: bool,
    /// Functions at module level whose every `return` gives records of one
    /// model taken from an environment, as `new_test_user` returns
    /// `env['res.users'].create(...)`.
    pub returns: Vec<(String, ModelName)>,
    /// For `odoo.tools.config` only: the keys of the server configuration
    /// it declares, with where, in source order.
    pub config_keys: Vec<ConfigKey>,
    /// Attributes it sets at module level on a module it imports, as
    /// `odoo.Command = Command` after `import odoo`: the module in full, the
    /// attribute and where.
    pub sets: Vec<(String, String, Location)>,
}

/// A name a module binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// The name bound.
    pub name: String,
    /// What binds it.
    pub kind: BindingKind,
    /// Where.
    pub location: Location,
}

/// How a module binds a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingKind {
    /// A function, a class or an assignment, with the deprecation core
    /// marks on it.
    Def {
        /// Where core marks it deprecated.
        deprecated: Option<Location>,
    },
    /// `from module import name`, under the name bound here.
    From {
        /// The module imported from, in full.
        module: String,
        /// The name in that module.
        name: String,
    },
    /// `import a.b as c` binds `c` to `a.b`; `import a.b` binds `a` to `a`.
    Module {
        /// The module, in full.
        module: String,
    },
}

/// A class and the names its body binds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameworkClass {
    /// The class name.
    pub name: String,
    /// The names of its bases as last written: `fields.Field` and
    /// `Field[int]` give `Field`. A base made by a call, such as a
    /// metaclass's dummy class, is left out.
    pub bases: Vec<String>,
    /// Its methods and attributes, in source order.
    pub members: Vec<Member>,
    /// The attributes its methods assign on `self`, as `self.sid = sid`.
    pub assigned: Vec<String>,
    /// The parameters its own `__init__` takes by name, without `*args`
    /// and `**kwargs`.
    pub init_params: Vec<String>,
}

/// A method or attribute of a framework class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The member's name.
    pub name: String,
    /// Where it is defined.
    pub location: Location,
    /// Where core marks it deprecated.
    pub deprecated: Option<Location>,
    /// Of a method, its parameters as [`pontix_core::MethodDef::params`]
    /// gives them; `None` for a value.
    pub params: Option<Vec<String>>,
}

/// Reads a framework file. `dotted` is its module name, such as
/// `odoo.tools.cache`; `package` is true for an `__init__.py`.
pub fn parse_framework(file: &Path, source: &str, dotted: &str, package: bool) -> FrameworkFile {
    let mut out = FrameworkFile::default();
    let Ok(parsed) = parse_module(source) else {
        return out;
    };
    out.parsed = true;
    let reader = Reader {
        source: SourceFile::new(file, source),
        package: if package {
            dotted.to_string()
        } else {
            dotted
                .rsplit_once('.')
                .map_or_else(String::new, |(parent, _)| parent.to_string())
        },
    };
    reader.body(&parsed.syntax().body, &mut out);
    if dotted == "odoo.tools.config" {
        out.config_keys = super::config::config_keys(&reader.source, &parsed.syntax().body);
    }
    out
}

struct Reader<'a> {
    source: SourceFile<'a>,
    /// The package relative imports start from.
    package: String,
}

impl Reader<'_> {
    fn body(&self, body: &[Stmt], out: &mut FrameworkFile) {
        for stmt in body {
            match stmt {
                Stmt::FunctionDef(def) => {
                    if def.name.as_str() == "__getattr__" {
                        out.dynamic = true;
                    }
                    if let Some(model) = self.returned_model(def) {
                        out.returns.push((def.name.as_str().to_string(), model));
                    }
                    self.def(def.name.as_str(), self.function(def), stmt, out);
                }
                Stmt::ClassDef(class) => {
                    let (members, deprecated) = self.class(class);
                    out.classes.push(FrameworkClass {
                        name: class.name.as_str().to_string(),
                        bases: class
                            .arguments
                            .as_deref()
                            .map(|arguments| arguments.args.iter().filter_map(base_name).collect())
                            .unwrap_or_default(),
                        members,
                        assigned: assigned(class),
                        init_params: class
                            .body
                            .iter()
                            .find_map(|stmt| match stmt {
                                Stmt::FunctionDef(def) if def.name.as_str() == "__init__" => {
                                    Some(super::method::params(def))
                                }
                                _ => None,
                            })
                            .unwrap_or_default()
                            .into_iter()
                            .filter(|param| !param.starts_with('*'))
                            .collect(),
                    });
                    self.def(class.name.as_str(), deprecated, stmt, out);
                }
                Stmt::Assign(assign) => {
                    for target in &assign.targets {
                        for name in names(target) {
                            self.def(&name, None, stmt, out);
                        }
                        if let Expr::Attribute(attribute) = target
                            && let Expr::Name(base) = &*attribute.value
                            && let Some(module) =
                                out.bindings
                                    .iter()
                                    .rev()
                                    .find_map(|binding| match &binding.kind {
                                        BindingKind::Module { module }
                                            if binding.name == base.id.as_str() =>
                                        {
                                            Some(module.clone())
                                        }
                                        _ => None,
                                    })
                        {
                            out.sets.push((
                                module,
                                attribute.attr.to_string(),
                                self.source.location(stmt.start()),
                            ));
                        }
                    }
                }
                Stmt::AnnAssign(assign) => {
                    for name in names(&assign.target) {
                        self.def(&name, None, stmt, out);
                    }
                }
                Stmt::Import(import) => {
                    for alias in &import.names {
                        let module = alias.name.as_str();
                        let (name, bound) = match &alias.asname {
                            Some(asname) => (asname.as_str().to_string(), module.to_string()),
                            None => {
                                let first = module.split('.').next().unwrap_or(module);
                                (first.to_string(), first.to_string())
                            }
                        };
                        out.bindings.push(Binding {
                            name,
                            kind: BindingKind::Module { module: bound },
                            location: self.source.location(stmt.start()),
                        });
                    }
                }
                Stmt::ImportFrom(import) => {
                    let Some(module) =
                        self.absolute(import.level, import.module.as_ref().map(|m| m.as_str()))
                    else {
                        continue;
                    };
                    for alias in &import.names {
                        let name = alias.name.as_str();
                        if name == "*" {
                            out.stars.push(module.clone());
                            continue;
                        }
                        let bound = alias.asname.as_ref().map_or(name, |asname| asname.as_str());
                        out.bindings.push(Binding {
                            name: bound.to_string(),
                            kind: BindingKind::From {
                                module: module.clone(),
                                name: name.to_string(),
                            },
                            location: self.source.location(stmt.start()),
                        });
                    }
                }
                Stmt::Expr(expr) if out.deprecated.is_none() && warns_deprecation(&expr.value) => {
                    out.deprecated = Some(self.source.location(stmt.start()));
                }
                // Names bound under a condition, such as an optional
                // dependency, may exist: they count as bound.
                Stmt::If(if_stmt) => {
                    self.nested(&if_stmt.body, out);
                    for clause in &if_stmt.elif_else_clauses {
                        self.nested(&clause.body, out);
                    }
                }
                Stmt::Try(try_stmt) => {
                    self.nested(&try_stmt.body, out);
                    for handler in &try_stmt.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(handler) = handler;
                        self.nested(&handler.body, out);
                    }
                    self.nested(&try_stmt.orelse, out);
                    self.nested(&try_stmt.finalbody, out);
                }
                _ => {}
            }
        }
    }

    /// The model of the records every `return` of a function gives, when
    /// an environment gives them: `env['res.users']...`.
    fn returned_model(&self, def: &StmtFunctionDef) -> Option<ModelName> {
        let aliases = super::code::Aliases::new();
        let context = super::code::Context {
            owner: super::code::Owner::Function,
            aliases: &aliases,
            helpers: &super::code::NO_HELPERS,
            returns: &super::code::NO_RETURNS,
        };
        match super::code::returns(&self.source, def, context)? {
            super::code::Ty::Records(CodeRoot::Model(model), path) if path.is_empty() => {
                Some(model)
            }
            _ => None,
        }
    }

    /// A conditional block: its bindings count, its warnings do not.
    fn nested(&self, body: &[Stmt], out: &mut FrameworkFile) {
        let deprecated = out.deprecated.clone();
        self.body(body, out);
        out.deprecated = deprecated;
    }

    fn def(&self, name: &str, deprecated: Option<Location>, stmt: &Stmt, out: &mut FrameworkFile) {
        out.bindings.push(Binding {
            name: name.to_string(),
            kind: BindingKind::Def { deprecated },
            location: self.source.location(stmt.start()),
        });
    }

    /// Where core marks the function deprecated, if it does.
    fn function(&self, def: &StmtFunctionDef) -> Option<Location> {
        // `@api.deprecated("...")`, as Odoo 19 marks `_cr` and `read_group`.
        if let Some(decorator) = def
            .decorator_list
            .iter()
            .find(|decorator| is_deprecated(&decorator.expression))
        {
            return Some(self.source.location(decorator.range.start()));
        }
        let docstring = def.body.first().and_then(|first| match first {
            Stmt::Expr(expr) => match &*expr.value {
                Expr::StringLiteral(literal) => Some(literal.value.to_str()),
                _ => None,
            },
            _ => None,
        });
        if docstring.is_some_and(|text| {
            text.trim_start()
                .get(..10)
                .is_some_and(|start| start.eq_ignore_ascii_case("deprecated"))
        }) {
            return Some(self.source.location(def.name.start()));
        }
        def.body.iter().find_map(|stmt| match stmt {
            Stmt::Expr(expr) if warns_deprecation(&expr.value) => {
                Some(self.source.location(stmt.start()))
            }
            _ => None,
        })
    }

    /// The class's members, and where it is deprecated: its `__init__` or
    /// `__new__` warning every time.
    fn class(&self, class: &StmtClassDef) -> (Vec<Member>, Option<Location>) {
        let mut members = Vec::new();
        let mut deprecated = None;
        for stmt in &class.body {
            match stmt {
                // `@uid.setter` adds to the property above, which carries
                // the deprecation.
                Stmt::FunctionDef(def) if is_accessor(def) => {}
                Stmt::FunctionDef(def) => {
                    let warned = self.function(def);
                    if matches!(def.name.as_str(), "__init__" | "__new__") && deprecated.is_none() {
                        deprecated.clone_from(&warned);
                    }
                    members.push(Member {
                        name: def.name.as_str().to_string(),
                        location: self.source.location(def.name.start()),
                        deprecated: warned,
                        params: Some(super::method::params(def)),
                    });
                }
                Stmt::Assign(assign) => {
                    // `_cr = cr` is that member under another name.
                    let same = match &*assign.value {
                        Expr::Name(name) => members
                            .iter()
                            .rev()
                            .find(|member: &&Member| member.name == name.id.as_str())
                            .and_then(|member| member.deprecated.clone()),
                        _ => None,
                    };
                    for target in &assign.targets {
                        for name in names(target) {
                            // `__slots__ = ['env', ...]` declares attributes.
                            if name == "__slots__" {
                                for slot in slots(&assign.value) {
                                    members.push(Member {
                                        name: slot,
                                        location: self.source.location(stmt.start()),
                                        deprecated: None,
                                        params: None,
                                    });
                                }
                            }
                            members.push(Member {
                                name,
                                location: self.source.location(stmt.start()),
                                deprecated: same.clone(),
                                params: None,
                            });
                        }
                    }
                }
                Stmt::AnnAssign(assign) => {
                    for name in names(&assign.target) {
                        members.push(Member {
                            name,
                            location: self.source.location(stmt.start()),
                            deprecated: None,
                            params: None,
                        });
                    }
                }
                _ => {}
            }
        }
        (members, deprecated)
    }

    /// The absolute name of the module an import names.
    fn absolute(&self, level: u32, module: Option<&str>) -> Option<String> {
        if level == 0 {
            return module.map(str::to_string);
        }
        let mut base = self.package.clone();
        for _ in 1..level {
            base = base.rsplit_once('.')?.0.to_string();
        }
        Some(match module {
            Some(module) => format!("{base}.{module}"),
            None => base,
        })
    }
}

/// The attributes the class's methods assign on their first parameter.
fn assigned(class: &StmtClassDef) -> Vec<String> {
    let mut found = Vec::new();
    for stmt in &class.body {
        if let Stmt::FunctionDef(def) = stmt
            && let Some(receiver) = def.parameters.iter_non_variadic_params().next()
        {
            let receiver = receiver.parameter.name.as_str();
            Assigned {
                receiver,
                found: &mut found,
            }
            .visit_body(&def.body);
        }
    }
    found
}

/// Collects the attributes assigned on `receiver`.
struct Assigned<'a> {
    receiver: &'a str,
    found: &'a mut Vec<String>,
}

impl Visitor<'_> for Assigned<'_> {
    fn visit_expr(&mut self, expr: &Expr) {
        if let Expr::Attribute(attribute) = expr
            && attribute.ctx == ExprContext::Store
            && let Expr::Name(name) = &*attribute.value
            && name.id.as_str() == self.receiver
        {
            self.found.push(attribute.attr.as_str().to_string());
        }
        walk_expr(self, expr);
    }
}

/// Whether a method is the setter or deleter of a property.
fn is_accessor(def: &StmtFunctionDef) -> bool {
    def.decorator_list.iter().any(|decorator| {
        matches!(&decorator.expression, Expr::Attribute(attribute)
            if matches!(attribute.attr.as_str(), "setter" | "deleter"))
    })
}

/// `deprecated` or `api.deprecated`, called with a message or not.
fn is_deprecated(expr: &Expr) -> bool {
    match expr {
        Expr::Call(call) => is_deprecated(&call.func),
        Expr::Name(name) => name.id.as_str() == "deprecated",
        Expr::Attribute(attribute) => attribute.attr.as_str() == "deprecated",
        _ => false,
    }
}

/// `warnings.warn(..., DeprecationWarning)` or `warn(...)` with that
/// category, given as the second argument or as `category=`.
fn warns_deprecation(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let named_warn = match &*call.func {
        Expr::Attribute(attribute) => attribute.attr.as_str() == "warn",
        Expr::Name(name) => name.id.as_str() == "warn",
        _ => false,
    };
    if !named_warn {
        return false;
    }
    let is_deprecation = |expr: &Expr| match expr {
        Expr::Name(name) => name.id.as_str() == "DeprecationWarning",
        Expr::Attribute(attribute) => attribute.attr.as_str() == "DeprecationWarning",
        _ => false,
    };
    call.arguments.args.get(1).is_some_and(is_deprecation)
        || call
            .arguments
            .find_keyword("category")
            .is_some_and(|keyword| is_deprecation(&keyword.value))
}

/// The names a `__slots__` literal lists.
fn slots(value: &Expr) -> Vec<String> {
    let elements: &[Expr] = match value {
        Expr::List(list) => &list.elts,
        Expr::Tuple(tuple) => &tuple.elts,
        _ => &[],
    };
    elements
        .iter()
        .filter_map(|element| match element {
            Expr::StringLiteral(literal) => Some(literal.value.to_str().to_string()),
            _ => None,
        })
        .collect()
}

fn names(target: &Expr) -> Vec<String> {
    match target {
        Expr::Name(name) => vec![name.id.as_str().to_string()],
        Expr::Tuple(tuple) => tuple.elts.iter().flat_map(names).collect(),
        Expr::List(list) => list.elts.iter().flat_map(names).collect(),
        _ => Vec::new(),
    }
}

/// The name a class base is written with: `Field`, `fields.Field` or
/// `Field[int]`.
fn base_name(base: &Expr) -> Option<String> {
    match base {
        Expr::Name(name) => Some(name.id.as_str().to_string()),
        Expr::Attribute(attribute) => Some(attribute.attr.as_str().to_string()),
        Expr::Subscript(subscript) => base_name(&subscript.value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deprecated_names(file: &FrameworkFile) -> Vec<&str> {
        file.bindings
            .iter()
            .filter(|binding| {
                matches!(
                    binding.kind,
                    BindingKind::Def {
                        deprecated: Some(_)
                    }
                )
            })
            .map(|binding| binding.name.as_str())
            .collect()
    }

    #[test]
    fn a_property_keeps_the_deprecation_of_its_getter() {
        let source = [
            "class Request:",
            "    def __init__(self, session):",
            "        self.session, self.db = session",
            "    @property",
            "    def uid(self):",
            "        warnings.warn('use env.uid', DeprecationWarning)",
            "        return self.env.uid",
            "    @uid.setter",
            "    def uid(self, value):",
            "        raise NotImplementedError",
            "    _uid = uid",
            "    lang = None",
        ]
        .join("\n");
        let file = parse_framework(Path::new("odoo/http.py"), &source, "odoo.http", false);
        let class = &file.classes[0];
        let members: Vec<(&str, bool)> = class
            .members
            .iter()
            .map(|member| (member.name.as_str(), member.deprecated.is_some()))
            .collect();
        assert_eq!(
            members,
            [
                ("__init__", false),
                ("uid", true),
                ("_uid", true),
                ("lang", false)
            ]
        );
        assert_eq!(class.assigned, ["session", "db"]);
    }

    #[test]
    fn reads_bindings_imports_and_deprecations() {
        let source = [
            "import warnings",
            "import odoo.orm.domains as domains",
            "from .cache import ormcache, ormcache_context as oc",
            "from ..misc import *",
            "try:",
            "    import babel",
            "except ImportError:",
            "    babel = None",
            "def AND(domains):",
            "    warnings.warn('Since 19.0, use Domain', DeprecationWarning)",
            "def maybe(x):",
            "    if x:",
            "        warnings.warn('conditional', DeprecationWarning)",
            "def old():",
            "    \"\"\"Deprecated - use new().\"\"\"",
            "class ormcache_context:",
            "    def __init__(self, *args, keys):",
            "        warnings.warn('use ormcache', category=DeprecationWarning)",
            "    def determine_key(self):",
            "        pass",
            "    __slots__ = ['env', '_ids']",
            "TRUE_LEAF = (1, '=', 1)",
        ]
        .join("\n");
        let file = parse_framework(Path::new("odoo/tools/x.py"), &source, "odoo.tools.x", false);
        assert!(file.parsed);
        assert_eq!(deprecated_names(&file), ["AND", "old", "ormcache_context"]);
        assert_eq!(file.stars, ["odoo.misc"]);
        let froms: Vec<(&str, &str, &str)> = file
            .bindings
            .iter()
            .filter_map(|binding| match &binding.kind {
                BindingKind::From { module, name } => {
                    Some((binding.name.as_str(), module.as_str(), name.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            froms,
            [
                ("ormcache", "odoo.tools.cache", "ormcache"),
                ("oc", "odoo.tools.cache", "ormcache_context"),
            ]
        );
        assert!(file.bindings.iter().any(|binding| binding.name == "domains"
            && binding.kind
                == BindingKind::Module {
                    module: "odoo.orm.domains".to_string()
                }));
        assert!(file.bindings.iter().any(|binding| binding.name == "babel"));
        let class = &file.classes[0];
        assert_eq!(class.members[1].name, "determine_key");
        let members: Vec<&str> = class.members.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(members[2..], ["env", "_ids", "__slots__"]);
        assert!(class.members[1].deprecated.is_none());
        assert!(file.deprecated.is_none());
        assert!(!file.dynamic);
    }

    #[test]
    fn functions_returning_records_of_an_environment_keep_their_model() {
        let source = [
            "def new_test_user(env, login=''):",
            "    if not login:",
            "        return env['res.users'].browse()",
            "    return env['res.users'].with_context().create({'login': login})",
            "def mixed(env):",
            "    if env:",
            "        return env['res.users']",
            "    return env['res.partner']",
            "def other(value):",
            "    return value",
        ]
        .join("\n");
        let file = parse_framework(
            Path::new("odoo/tests/common.py"),
            &source,
            "odoo.tests.common",
            false,
        );
        assert_eq!(
            file.returns,
            [("new_test_user".to_string(), ModelName::new("res.users"))]
        );
    }

    #[test]
    fn a_deprecated_decorator_deprecates_the_member() {
        let source = [
            "class BaseModel:",
            "    @property",
            "    @api.deprecated('Deprecated since 19.0, use self.env.cr directly')",
            "    def _cr(self):",
            "        return self.env.cr",
            "    @deprecated",
            "    def old(self): pass",
            "    @api.model",
            "    def search(self): pass",
        ]
        .join("\n");
        let file = parse_framework(
            Path::new("odoo/orm/models.py"),
            &source,
            "odoo.orm.models",
            false,
        );
        let deprecated: Vec<(&str, Option<u32>)> = file.classes[0]
            .members
            .iter()
            .map(|member| {
                (
                    member.name.as_str(),
                    member.deprecated.as_ref().map(|at| at.line.get()),
                )
            })
            .collect();
        assert_eq!(
            deprecated,
            [("_cr", Some(3)), ("old", Some(6)), ("search", None)]
        );
    }

    #[test]
    fn a_module_level_warning_deprecates_the_module() {
        let source = "import warnings\nwarnings.warn('gone soon', DeprecationWarning)\n";
        let file = parse_framework(Path::new("odoo/osv/__init__.py"), source, "odoo.osv", true);
        assert!(file.deprecated.is_some());
        let source = "def __getattr__(name):\n    return name\n";
        assert!(parse_framework(Path::new("odoo/x.py"), source, "odoo.x", false).dynamic);
    }
}
