//! The fields and models a function body uses, wherever the model is certain.
//!
//! A small, local type inference: an expression has a known type only when
//! it comes from `self` in a model's method, from `env["model"]` with a
//! literal name, from `env.ref("module.xmlid")`, or from a variable or test
//! class attribute assigned one of those. Fields are followed by name; the
//! indexer later resolves each step against the models of a version. Any
//! expression whose type is not certain is left out, never guessed.

use std::collections::{HashMap, HashSet};

use pontix_core::{CodeRef, CodeRoot, CodeUse, FieldName, ModelName, Records, Returned};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{
    BoolOp, CmpOp, Comprehension, Expr, ExprAttribute, ExprCall, ExprContext, ExprLambda, Operator,
    Stmt, StmtClassDef, StmtFunctionDef,
};
use ruff_python_parser::parse_expression;
use ruff_text_size::{Ranged, TextSize};

use super::given::{Given, given};
use super::method::is_staticmethod;
use crate::source::SourceFile;

/// Methods that return records of the same model as their receiver.
const SAME_RECORDS: [&str; 17] = [
    "browse",
    "copy",
    "create",
    // `Form`: the line being edited in a one2many.
    "edit",
    "ensure_one",
    "exists",
    "filtered",
    "filtered_domain",
    "new",
    "search",
    "sorted",
    "sudo",
    "with_company",
    "with_context",
    "with_env",
    "with_prefetch",
    "with_user",
];

/// Methods whose first argument, or `vals`, holds field values.
const WRITE_VALUES: [&str; 5] = ["copy", "create", "new", "update", "write"];

/// Methods whose first argument, or `domain`, is a domain.
const DOMAIN_ARGUMENT: [&str; 8] = [
    "_read_group",
    "_search",
    "filtered_domain",
    "formatted_read_group",
    "read_group",
    "search",
    "search_count",
    "search_read",
];

/// Methods whose string arguments are field paths.
const FIELD_STRINGS: [&str; 4] = ["filtered", "mapped", "read", "sorted"];

/// Methods whose function argument is called with each record.
const RECORD_CALLBACKS: [&str; 3] = ["filtered", "mapped", "sorted"];

/// Record attributes that are not fields.
const NOT_FIELDS: [&str; 2] = ["env", "ids"];

/// The class of `env.registry` and of a model's `pool`, under the name every
/// version has: 19.0 moved it to `odoo.orm.registry`.
const REGISTRY: &str = "odoo.modules.registry.Registry";

/// The class of `env.cr`.
const CURSOR: &str = "odoo.sql_db.Cursor";

/// The class of `env`.
const ENVIRONMENT: &str = "odoo.api.Environment";

/// The request a controller serves, whose `env` is an environment.
const REQUEST: &str = "odoo.http.request";

/// Attributes of the environment that are records.
const ENV_RECORDS: [(&str, &str); 3] = [
    ("companies", "res.company"),
    ("company", "res.company"),
    ("user", "res.users"),
];

/// What an expression is known to be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Ty {
    /// Records reached from `root` through the fields in `path`.
    Records(CodeRoot, Vec<String>),
    /// An Odoo environment.
    Env,
    /// `self` or `cls` of a class that is not a model, such as a test case:
    /// its attributes are the ones its methods assign.
    Plain,
    /// A name of the Odoo framework, in full: an `odoo` module imported by
    /// the file, or something reached from one.
    Framework(String),
}

/// Names a file binds to the Odoo framework by importing it, with what
/// each stands for in full: `from odoo import tools` binds `tools` to
/// `odoo.tools`.
pub(super) type Aliases = HashMap<String, String>;

/// The framework names a file imports, anywhere in it, and the imports
/// themselves as references. Imports of addons are modules, not framework.
pub(super) fn aliases(source: &SourceFile<'_>, body: &[Stmt]) -> (Aliases, Vec<CodeRef>) {
    let mut aliases = Aliases::new();
    let mut refs = Vec::new();
    collect_imports(source, body, &mut aliases, &mut refs);
    (aliases, refs)
}

fn framework_module(module: &str) -> bool {
    (module == "odoo" || module.starts_with("odoo."))
        && module != "odoo.addons"
        && !module.starts_with("odoo.addons.")
}

fn import_ref(source: &SourceFile<'_>, name: String, at: TextSize) -> CodeRef {
    CodeRef {
        root: CodeRoot::Framework(name),
        path: Vec::new(),
        how: CodeUse::Import,
        location: source.location(at),
        written_from: 0,
    }
}

fn collect_imports(
    source: &SourceFile<'_>,
    body: &[Stmt],
    aliases: &mut Aliases,
    refs: &mut Vec<CodeRef>,
) {
    for stmt in body {
        match stmt {
            Stmt::Import(import) => {
                for alias in &import.names {
                    let module = alias.name.as_str();
                    if !framework_module(module) {
                        continue;
                    }
                    match &alias.asname {
                        Some(asname) => {
                            aliases.insert(asname.as_str().to_string(), module.to_string());
                        }
                        None => {
                            aliases.insert("odoo".to_string(), "odoo".to_string());
                        }
                    }
                    if module != "odoo" {
                        refs.push(import_ref(source, module.to_string(), stmt.start()));
                    }
                }
            }
            Stmt::ImportFrom(import) if import.level == 0 => {
                let Some(module) = import.module.as_ref().map(|m| m.as_str()) else {
                    continue;
                };
                if !framework_module(module) {
                    continue;
                }
                for alias in &import.names {
                    let name = alias.name.as_str();
                    if name == "*" {
                        continue;
                    }
                    let full = format!("{module}.{name}");
                    let bound = alias.asname.as_ref().map_or(name, |asname| asname.as_str());
                    aliases.insert(bound.to_string(), full.clone());
                    refs.push(import_ref(source, full, stmt.start()));
                }
            }
            Stmt::FunctionDef(def) => collect_imports(source, &def.body, aliases, refs),
            Stmt::ClassDef(class) => collect_imports(source, &class.body, aliases, refs),
            Stmt::If(if_stmt) => {
                collect_imports(source, &if_stmt.body, aliases, refs);
                for clause in &if_stmt.elif_else_clauses {
                    collect_imports(source, &clause.body, aliases, refs);
                }
            }
            Stmt::Try(try_stmt) => {
                collect_imports(source, &try_stmt.body, aliases, refs);
                for handler in &try_stmt.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(handler) = handler;
                    collect_imports(source, &handler.body, aliases, refs);
                }
                collect_imports(source, &try_stmt.orelse, aliases, refs);
                collect_imports(source, &try_stmt.finalbody, aliases, refs);
            }
            _ => {}
        }
    }
}

/// Attributes that the methods of a non-model class assign on `self` or
/// `cls`. `None` marks one assigned values of different types.
pub(super) type Attributes = HashMap<String, Option<Ty>>;

/// The kind of function being read, and the file's framework imports.
#[derive(Clone, Copy)]
pub(super) struct Context<'a> {
    pub(super) owner: Owner<'a>,
    pub(super) aliases: &'a Aliases,
    /// The values dicts the methods of the class return, by method name.
    pub(super) helpers: &'a Helpers,
    /// What the methods of a non-model class return, by method name.
    pub(super) returns: &'a Returns,
}

/// What each method of a non-model class returns, when certain: a test
/// case's `_create_order` returning `Form(...).save()`. A model's methods
/// are looked up on the model instead, overrides included.
pub(super) type Returns = HashMap<String, Option<Ty>>;

/// No returns: a model's methods, or a function outside any class.
pub(super) static NO_RETURNS: std::sync::LazyLock<Returns> = std::sync::LazyLock::new(HashMap::new);

/// The keys of the values dicts each method of a class returns, with where
/// each key is written: `_get_move_values` returning `{"name": ...}`.
pub(super) type Helpers = HashMap<String, Vec<Key>>;

/// A key of a values dict.
#[derive(Debug, Clone)]
pub(super) struct Key {
    pub(super) name: String,
    /// Where it is written.
    at: TextSize,
    /// The plain string it is given, with where.
    value: Option<(String, TextSize)>,
}

impl Key {
    fn new(key: &Expr, value: Option<&Expr>) -> Option<Self> {
        Some(Self {
            name: literal(key)?.to_string(),
            at: key.start(),
            value: value.and_then(|value| Some((plain(value)?.to_string(), value.start()))),
        })
    }
}

/// No helpers: a function outside any class.
pub(super) static NO_HELPERS: std::sync::LazyLock<Helpers> = std::sync::LazyLock::new(HashMap::new);

/// The keys of the values dict each method of a class returns: a dict
/// literal, or a name the method binds to one and fills with `update(...)`,
/// `name["key"] = ...` or `setdefault("key", ...)`. What the method gets
/// elsewhere, such as from `super()`, adds no keys.
pub(super) fn helpers(class: &StmtClassDef) -> Helpers {
    let mut found = Helpers::new();
    for stmt in &class.body {
        let Stmt::FunctionDef(def) = stmt else {
            continue;
        };
        let built = dict_vars(&def.body, None);
        let mut keys = Vec::new();
        returned(&def.body, &built, &mut keys);
        if !keys.is_empty() {
            found.insert(def.name.as_str().to_string(), keys);
        }
    }
    found
}

/// The keys of the dicts a body returns, in statement order.
fn returned(body: &[Stmt], built: &HashMap<String, Vec<Key>>, keys: &mut Vec<Key>) {
    for stmt in body {
        match stmt {
            Stmt::Return(ret) => match ret.value.as_deref() {
                Some(Expr::Dict(dict)) => keys.extend(dict_literal_keys(dict)),
                Some(Expr::Name(name)) => {
                    if let Some(found) = built.get(name.id.as_str()) {
                        keys.extend(found.iter().cloned());
                    }
                }
                _ => {}
            },
            Stmt::If(if_stmt) => {
                returned(&if_stmt.body, built, keys);
                for clause in &if_stmt.elif_else_clauses {
                    returned(&clause.body, built, keys);
                }
            }
            Stmt::For(for_stmt) => returned(&for_stmt.body, built, keys),
            Stmt::While(while_stmt) => returned(&while_stmt.body, built, keys),
            Stmt::With(with) => returned(&with.body, built, keys),
            Stmt::Try(try_stmt) => {
                returned(&try_stmt.body, built, keys);
                returned(&try_stmt.orelse, built, keys);
                returned(&try_stmt.finalbody, built, keys);
            }
            _ => {}
        }
    }
}

/// The literal string keys of a dict, with where each is.
fn dict_literal_keys(dict: &ruff_python_ast::ExprDict) -> Vec<Key> {
    dict.items
        .iter()
        .filter_map(|item| Key::new(item.key.as_ref()?, Some(&item.value)))
        .collect()
}

/// The keys of the values dicts a body builds in each local name,
/// flow-insensitive: `vals = {...}`, `vals = self.helper(...)`,
/// `vals.update({...})`, `vals["key"] = ...`, `vals.setdefault("key", ...)`.
/// Nested functions and classes are not entered.
fn dict_vars(body: &[Stmt], helper_keys: Option<(&str, &Helpers)>) -> HashMap<String, Vec<Key>> {
    let mut vars: HashMap<String, Vec<Key>> = HashMap::new();
    let mut pending: Vec<&[Stmt]> = vec![body];
    while let Some(stmts) = pending.pop() {
        for stmt in stmts {
            match stmt {
                Stmt::Assign(assign) => {
                    let keys = match &*assign.value {
                        Expr::Dict(dict) => Some(dict_literal_keys(dict)),
                        Expr::Call(call) => helper_keys
                            .and_then(|(receiver, helpers)| helper_call(call, receiver, helpers))
                            .cloned(),
                        _ => None,
                    };
                    for target in &assign.targets {
                        match target {
                            Expr::Name(name) => {
                                if let Some(keys) = &keys {
                                    vars.entry(name.id.as_str().to_string())
                                        .or_default()
                                        .extend(keys.iter().cloned());
                                }
                            }
                            Expr::Subscript(subscript) => {
                                if let (Expr::Name(name), Some(key)) = (
                                    &*subscript.value,
                                    Key::new(&subscript.slice, Some(&assign.value)),
                                ) {
                                    vars.entry(name.id.as_str().to_string())
                                        .or_default()
                                        .push(key);
                                }
                            }
                            _ => {}
                        }
                    }
                }
                Stmt::Expr(expression) => {
                    let Expr::Call(call) = &*expression.value else {
                        continue;
                    };
                    let Expr::Attribute(method) = &*call.func else {
                        continue;
                    };
                    let Expr::Name(name) = &*method.value else {
                        continue;
                    };
                    let added: Vec<Key> = match (method.attr.as_str(), call.arguments.args.first())
                    {
                        ("update", Some(Expr::Dict(dict))) => dict_literal_keys(dict),
                        ("setdefault", Some(key)) => Key::new(key, call.arguments.args.get(1))
                            .into_iter()
                            .collect(),
                        _ => Vec::new(),
                    };
                    if !added.is_empty() {
                        vars.entry(name.id.as_str().to_string())
                            .or_default()
                            .extend(added);
                    }
                }
                Stmt::If(if_stmt) => {
                    pending.push(&if_stmt.body);
                    for clause in &if_stmt.elif_else_clauses {
                        pending.push(&clause.body);
                    }
                }
                Stmt::For(for_stmt) => pending.push(&for_stmt.body),
                Stmt::While(while_stmt) => pending.push(&while_stmt.body),
                Stmt::With(with) => pending.push(&with.body),
                Stmt::Try(try_stmt) => {
                    pending.push(&try_stmt.body);
                    pending.push(&try_stmt.orelse);
                    pending.push(&try_stmt.finalbody);
                }
                _ => {}
            }
        }
    }
    vars
}

/// The keys a call `self.method(...)` returns, when `method` is a helper.
fn helper_call<'h>(
    call: &ruff_python_ast::ExprCall,
    receiver: &str,
    helpers: &'h Helpers,
) -> Option<&'h Vec<Key>> {
    let Expr::Attribute(method) = &*call.func else {
        return None;
    };
    let Expr::Name(object) = &*method.value else {
        return None;
    };
    if object.id.as_str() != receiver {
        return None;
    }
    helpers.get(method.attr.as_str())
}

/// The kind of function being read.
#[derive(Clone, Copy)]
pub(super) enum Owner<'a> {
    /// A method of a model class: `self` is the model's records.
    Model,
    /// A method of another class, with the attributes its methods assign.
    Plain(&'a Attributes),
    /// A function outside any class.
    Function,
}

/// The references `def` makes, its decorators included, in source order of
/// their expressions.
pub(super) fn refs(
    source: &SourceFile<'_>,
    def: &StmtFunctionDef,
    context: Context<'_>,
) -> Vec<CodeRef> {
    let mut code = Code::new(source, def, context);
    code.bind_body(&def.body);
    for decorator in &def.decorator_list {
        code.expr(&decorator.expression, false);
    }
    code.visit_body(&def.body);
    code.out.sort_by_key(|(at, _)| *at);
    code.out.into_iter().map(|(_, found)| found).collect()
}

/// The configuration keys statements at module level use, as in
/// `if not config.get("without_demo"):` in an `__init__.py`. Functions and
/// classes are read on their own.
pub(super) fn module_config(
    source: &SourceFile<'_>,
    body: &[Stmt],
    aliases: &Aliases,
) -> Vec<CodeRef> {
    let context = Context {
        owner: Owner::Function,
        aliases,
        helpers: &NO_HELPERS,
        returns: &NO_RETURNS,
    };
    let mut code = Code::bare(source, context);
    code.tested = tested(body);
    code.bind_body(body);
    for stmt in body {
        if !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            code.visit_stmt(stmt);
        }
    }
    code.out.sort_by_key(|(at, _)| *at);
    code.out
        .into_iter()
        .map(|(_, found)| found)
        .filter(|found| found.root == CodeRoot::Config)
        .collect()
}

/// Whether a framework name is the server configuration: the
/// `configmanager` instance, `odoo.tools.config`, or its `options`.
fn is_config(full: &str) -> bool {
    let full = full.strip_suffix(".options").unwrap_or(full);
    matches!(full, "odoo.tools.config" | "odoo.tools.config.config")
}

/// The attributes the methods of a non-model class assign on their receiver,
/// typed in source order, so `setUpClass` can build on attributes it
/// assigned before.
pub(super) fn attributes(
    source: &SourceFile<'_>,
    class: &StmtClassDef,
    aliases: &Aliases,
    returns: &Returns,
    inherited: &Attributes,
) -> Attributes {
    let mut attributes = Attributes::new();
    for stmt in &class.body {
        let Stmt::FunctionDef(def) = stmt else {
            continue;
        };
        let known = overlay(inherited, &attributes);
        let assigned = {
            let context = Context {
                owner: Owner::Plain(&known),
                aliases,
                helpers: &NO_HELPERS,
                returns,
            };
            let mut code = Code::new(source, def, context);
            code.bind_body(&def.body);
            let mut assigned = Vec::new();
            code.receiver_assignments(&def.body, &mut assigned);
            assigned
        };
        for (name, ty) in assigned {
            merge(&mut attributes, name, ty);
        }
    }
    // What the class sets itself wins over what it inherits.
    overlay(inherited, &attributes)
}

/// `base` with every entry of `top` put over it.
pub(super) fn overlay<V: Clone>(
    base: &HashMap<String, V>,
    top: &HashMap<String, V>,
) -> HashMap<String, V> {
    let mut merged = base.clone();
    merged.extend(
        top.iter()
            .map(|(name, value)| (name.clone(), value.clone())),
    );
    merged
}

/// Records `ty` for `name`; a name given two different types has none.
fn merge(types: &mut HashMap<String, Option<Ty>>, name: String, ty: Option<Ty>) {
    match types.get(&name) {
        None => {
            types.insert(name, ty);
        }
        Some(known) if *known != ty => {
            types.insert(name, None);
        }
        Some(_) => {}
    }
}

/// One function being read.
struct Code<'a, 's> {
    source: &'a SourceFile<'s>,
    owner: Owner<'a>,
    aliases: &'a Aliases,
    /// Name of `self` or `cls`, when the function has a receiver.
    receiver: Option<String>,
    /// Local variables, flow-insensitive.
    vars: HashMap<String, Option<Ty>>,
    /// Lambda parameters and comprehension targets in scope, innermost last.
    scopes: Vec<(String, Option<Ty>)>,
    /// The values dicts the methods of the class return.
    helpers: &'a Helpers,
    /// The keys of the values dicts local names hold.
    dict_vars: HashMap<String, Vec<Key>>,
    /// What the methods of a non-model class return.
    returns: &'a Returns,
    /// Local names that only ever hold a test `Form`.
    forms: HashSet<String>,
    /// Where expressions start whose value is only tested: in a condition
    /// or on the right of `in`.
    tested: HashSet<TextSize>,
    /// The values a model's method is given.
    given: Given,
    /// What was found, with where it starts.
    out: Vec<(TextSize, CodeRef)>,
}

impl<'a, 's> Code<'a, 's> {
    fn new(source: &'a SourceFile<'s>, def: &StmtFunctionDef, context: Context<'a>) -> Self {
        let owner = context.owner;
        let receiver = match owner {
            Owner::Function => None,
            Owner::Model | Owner::Plain(_) if is_staticmethod(def) => None,
            Owner::Model | Owner::Plain(_) => def
                .parameters
                .posonlyargs
                .iter()
                .chain(&def.parameters.args)
                .next()
                .map(|parameter| parameter.parameter.name.as_str().to_string()),
        };
        let dict_vars = dict_vars(
            &def.body,
            receiver
                .as_deref()
                .map(|receiver| (receiver, context.helpers)),
        );
        // A parameter hides the import of the same name: `def x(self, request)`.
        let vars = def
            .parameters
            .iter()
            .map(|parameter| parameter.name().as_str())
            .filter(|name| context.aliases.contains_key(*name))
            .map(|name| (name.to_string(), None))
            .collect();
        Self {
            source,
            owner,
            aliases: context.aliases,
            receiver,
            vars,
            scopes: Vec::new(),
            helpers: context.helpers,
            dict_vars,
            returns: context.returns,
            forms: HashSet::new(),
            tested: tested(&def.body),
            given: match owner {
                Owner::Model => given(def),
                Owner::Plain(_) | Owner::Function => Given::default(),
            },
            out: Vec::new(),
        }
    }

    /// A reader for code outside any function: no receiver, no values dicts.
    fn bare(source: &'a SourceFile<'s>, context: Context<'a>) -> Self {
        Self {
            source,
            owner: context.owner,
            aliases: context.aliases,
            receiver: None,
            vars: HashMap::new(),
            scopes: Vec::new(),
            helpers: context.helpers,
            dict_vars: HashMap::new(),
            returns: context.returns,
            forms: HashSet::new(),
            tested: HashSet::new(),
            given: Given::default(),
            out: Vec::new(),
        }
    }

    /// Types the variables the body assigns, in statement order. Functions
    /// and classes nested in it are not entered: their names are their own.
    fn bind_body(&mut self, body: &[Stmt]) {
        for stmt in body {
            match stmt {
                Stmt::Assign(assign) => {
                    let ty = self.ty(&assign.value);
                    for target in &assign.targets {
                        if is_form_call(&assign.value)
                            && let Expr::Name(name) = target
                        {
                            self.forms.insert(name.id.as_str().to_string());
                        }
                        self.bind_target(target, ty.clone());
                    }
                }
                Stmt::AnnAssign(assign) => {
                    let ty = assign.value.as_deref().and_then(|value| self.ty(value));
                    self.bind_target(&assign.target, ty);
                }
                // `records |= other` keeps the records' model: Odoo refuses
                // to mix two.
                Stmt::AugAssign(assign)
                    if matches!(
                        assign.op,
                        Operator::BitOr | Operator::BitAnd | Operator::Sub
                    ) => {}
                Stmt::AugAssign(assign) => {
                    let ty = self.ty(&assign.value);
                    self.bind_target(&assign.target, ty);
                }
                Stmt::For(for_stmt) => {
                    let ty = self.records(&for_stmt.iter);
                    self.bind_target(&for_stmt.target, ty);
                    self.bind_body(&for_stmt.body);
                    self.bind_body(&for_stmt.orelse);
                }
                Stmt::While(while_stmt) => {
                    self.bind_body(&while_stmt.body);
                    self.bind_body(&while_stmt.orelse);
                }
                Stmt::If(if_stmt) => {
                    self.bind_body(&if_stmt.body);
                    for clause in &if_stmt.elif_else_clauses {
                        self.bind_body(&clause.body);
                    }
                }
                Stmt::With(with) => {
                    for item in &with.items {
                        if let Some(target) = &item.optional_vars {
                            // `with Form(record) as form` and
                            // `with form.line_ids.new() as line`.
                            if is_form_call(&item.context_expr)
                                && let Expr::Name(name) = &**target
                            {
                                self.forms.insert(name.id.as_str().to_string());
                            }
                            let ty = self.records(&item.context_expr);
                            self.bind_target(target, ty);
                        }
                    }
                    self.bind_body(&with.body);
                }
                Stmt::Try(try_stmt) => {
                    self.bind_body(&try_stmt.body);
                    for handler in &try_stmt.handlers {
                        let ruff_python_ast::ExceptHandler::ExceptHandler(handler) = handler;
                        self.bind_body(&handler.body);
                    }
                    self.bind_body(&try_stmt.orelse);
                    self.bind_body(&try_stmt.finalbody);
                }
                Stmt::FunctionDef(def) => self.bind_name(def.name.as_str(), None),
                Stmt::ClassDef(class) => self.bind_name(class.name.as_str(), None),
                _ => {}
            }
        }
    }

    fn bind_target(&mut self, target: &Expr, ty: Option<Ty>) {
        match target {
            Expr::Name(name) => self.bind_name(name.id.as_str(), ty),
            // Unpacking gives each name an element we cannot type.
            Expr::Tuple(tuple) => tuple
                .elts
                .iter()
                .for_each(|elt| self.bind_target(elt, None)),
            Expr::List(list) => list.elts.iter().for_each(|elt| self.bind_target(elt, None)),
            Expr::Starred(starred) => self.bind_target(&starred.value, None),
            _ => {}
        }
    }

    fn bind_name(&mut self, name: &str, ty: Option<Ty>) {
        merge(&mut self.vars, name.to_string(), ty);
    }

    /// `self.x = value` and `cls.x = value` in `body`, for [`attributes`].
    fn receiver_assignments(&self, body: &[Stmt], found: &mut Vec<(String, Option<Ty>)>) {
        let Some(receiver) = &self.receiver else {
            return;
        };
        for stmt in body {
            match stmt {
                Stmt::Assign(assign) => {
                    for target in &assign.targets {
                        if let Expr::Attribute(attribute) = target
                            && let Expr::Name(name) = &*attribute.value
                            && name.id.as_str() == receiver
                        {
                            found.push((
                                attribute.attr.as_str().to_string(),
                                self.ty(&assign.value),
                            ));
                        }
                    }
                }
                Stmt::For(for_stmt) => self.receiver_assignments(&for_stmt.body, found),
                Stmt::If(if_stmt) => {
                    self.receiver_assignments(&if_stmt.body, found);
                    for clause in &if_stmt.elif_else_clauses {
                        self.receiver_assignments(&clause.body, found);
                    }
                }
                Stmt::With(with) => self.receiver_assignments(&with.body, found),
                _ => {}
            }
        }
    }

    /// The type of `expr`, when it is certain.
    fn ty(&self, expr: &Expr) -> Option<Ty> {
        match expr {
            Expr::Name(name) => self.name(name.id.as_str()),
            Expr::Attribute(attribute) => self.attribute(attribute),
            Expr::Subscript(subscript) => match self.ty(&subscript.value)? {
                Ty::Env => model_name(&subscript.slice)
                    .map(|model| Ty::Records(CodeRoot::Model(model), Vec::new())),
                records @ Ty::Records(..) => matches!(
                    &*subscript.slice,
                    Expr::NumberLiteral(_) | Expr::Slice(_) | Expr::UnaryOp(_)
                )
                .then_some(records),
                Ty::Plain | Ty::Framework(_) => None,
            },
            Expr::Call(call) => self.call(call),
            // `a | b`, `a & b`, `a - b` on records give records of `a`'s
            // model: Odoo refuses to mix two.
            Expr::BinOp(binop)
                if matches!(binop.op, Operator::BitOr | Operator::BitAnd | Operator::Sub) =>
            {
                self.records(&binop.left)
            }
            // `records and records.sorted(...)[:1]`: what it gives is one of
            // its parts, so all of them must agree.
            Expr::BoolOp(boolop) if matches!(boolop.op, BoolOp::And | BoolOp::Or) => {
                let (first, rest) = boolop.values.split_first()?;
                let ty = self.ty(first)?;
                rest.iter()
                    .all(|value| self.ty(value).as_ref() == Some(&ty))
                    .then_some(ty)
            }
            Expr::If(if_exp) => {
                let ty = self.ty(&if_exp.body)?;
                (self.ty(&if_exp.orelse)? == ty).then_some(ty)
            }
            _ => None,
        }
    }

    /// Whether `expr` is a test `Form`: `Form(...)` itself or a name that
    /// only ever holds one.
    fn is_form(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Name(name) => self.forms.contains(name.id.as_str()),
            expr => is_form_call(expr),
        }
    }

    /// Records only: what a `for` loop over `expr` gives each time.
    fn records(&self, expr: &Expr) -> Option<Ty> {
        self.ty(expr).filter(|ty| matches!(ty, Ty::Records(..)))
    }

    fn name(&self, name: &str) -> Option<Ty> {
        if let Some((_, ty)) = self.scopes.iter().rev().find(|(scoped, _)| scoped == name) {
            return ty.clone();
        }
        if let Some(ty) = self.vars.get(name) {
            // What a method returns and is then filled as a values dict
            // (`vals = self._prepare(); vals.update(...)`) is that dict.
            if matches!(ty, Some(Ty::Records(CodeRoot::Returned(_), _)))
                && self.dict_vars.contains_key(name)
            {
                return None;
            }
            return ty.clone();
        }
        if self.receiver.as_deref() == Some(name) {
            return match self.owner {
                Owner::Model => Some(Ty::Records(CodeRoot::Own, Vec::new())),
                Owner::Plain(_) => Some(Ty::Plain),
                Owner::Function => None,
            };
        }
        if let Some(full) = self.aliases.get(name) {
            return Some(Ty::Framework(full.clone()));
        }
        (name == "env").then_some(Ty::Env)
    }

    fn attribute(&self, attribute: &ExprAttribute) -> Option<Ty> {
        let attr = attribute.attr.as_str();
        match self.ty(&attribute.value)? {
            Ty::Records(root, mut path) => {
                if attr == "env" {
                    return Some(Ty::Env);
                }
                if attr == "pool" {
                    return Some(Ty::Framework(REGISTRY.to_string()));
                }
                if attr == "_origin" {
                    return Some(Ty::Records(root, path));
                }
                // `_cr`, `_context` and other private names are no fields, but
                // the check reads them as `BaseModel` members.
                if NOT_FIELDS.contains(&attr) {
                    return None;
                }
                path.push(attr.to_string());
                Some(Ty::Records(root, path))
            }
            Ty::Env => Some(match attr {
                "registry" => Ty::Framework(REGISTRY.to_string()),
                "cr" => Ty::Framework(CURSOR.to_string()),
                _ => match ENV_RECORDS.iter().find(|(name, _)| *name == attr) {
                    Some((_, model)) => {
                        Ty::Records(CodeRoot::Model(ModelName::new(*model)), Vec::new())
                    }
                    None => Ty::Framework(format!("{ENVIRONMENT}.{attr}")),
                },
            }),
            Ty::Plain => {
                if attr == "env" {
                    return Some(Ty::Env);
                }
                match self.owner {
                    Owner::Plain(attributes) => attributes.get(attr).cloned().flatten(),
                    Owner::Model | Owner::Function => None,
                }
            }
            Ty::Framework(full) if full == REQUEST && attr == "env" => Some(Ty::Env),
            Ty::Framework(full) => Some(Ty::Framework(format!("{full}.{attr}"))),
        }
    }

    fn call(&self, call: &ExprCall) -> Option<Ty> {
        let Expr::Attribute(func) = &*call.func else {
            return match &*call.func {
                // A test `Form` reads and writes the fields of its record.
                Expr::Name(name) if name.id.as_str() == "Form" => {
                    self.records(call.arguments.args.first()?)
                }
                // `super().method()` calls the method on the same records.
                Expr::Name(name)
                    if name.id.as_str() == "super"
                        && matches!(self.owner, Owner::Model)
                        && self.receiver.is_some() =>
                {
                    Some(Ty::Records(CodeRoot::Own, Vec::new()))
                }
                // A framework function: what it returns is the framework's
                // to tell.
                func => match self.ty(func)? {
                    Ty::Framework(full) => Some(Ty::Records(CodeRoot::Called(full), Vec::new())),
                    _ => None,
                },
            };
        };
        let method = func.attr.as_str();
        match self.ty(&func.value)? {
            Ty::Env if method == "ref" => call
                .arguments
                .args
                .first()
                .and_then(literal)
                .map(|xmlid| Ty::Records(CodeRoot::Xmlid(xmlid.to_string()), Vec::new())),
            Ty::Records(root, mut path) => {
                if SAME_RECORDS.contains(&method) {
                    return Some(Ty::Records(root, path));
                }
                if method == "mapped" {
                    path.extend(split(call.arguments.args.first().and_then(literal)?));
                    return Some(Ty::Records(root, path));
                }
                // `Form(...).save()` gives the record the form edited.
                if method == "save" && self.is_form(&func.value) {
                    return Some(Ty::Records(root, path));
                }
                // A method of the same class that returns a values dict.
                let dict_helper =
                    root == CodeRoot::Own && path.is_empty() && self.helpers.contains_key(method);
                if NOT_FIELDS.contains(&method) || method.starts_with("__") || dict_helper {
                    return None;
                }
                // What any other method returns is looked up on the model.
                let returned = Returned {
                    records: Records { root, path },
                    method: method.to_string(),
                };
                Some(Ty::Records(
                    CodeRoot::Returned(Box::new(returned)),
                    Vec::new(),
                ))
            }
            // A helper of the same non-model class.
            Ty::Plain => self.returns.get(method).cloned().flatten(),
            Ty::Framework(full) => Some(Ty::Records(
                CodeRoot::Called(format!("{full}.{method}")),
                Vec::new(),
            )),
            Ty::Env => None,
        }
    }

    fn emit(&mut self, root: CodeRoot, path: Vec<String>, how: CodeUse, at: TextSize) {
        self.emit_from(root, path, how, at, 0);
    }

    fn emit_from(
        &mut self,
        root: CodeRoot,
        path: Vec<String>,
        how: CodeUse,
        at: TextSize,
        written_from: usize,
    ) {
        let location = self.source.location(at);
        self.out.push((
            at,
            CodeRef {
                root,
                path,
                how,
                location,
                written_from,
            },
        ));
    }

    /// How many fields of the path of `expr` come from the name it starts
    /// with: one in `line.name` after `line = picking.move_ids`.
    fn inherited(&self, expr: &Expr) -> usize {
        let mut base = expr;
        loop {
            base = match base {
                Expr::Attribute(attribute) => &attribute.value,
                Expr::Subscript(subscript) => &subscript.value,
                Expr::Call(call) => match &*call.func {
                    Expr::Attribute(attribute) => &attribute.value,
                    _ => break,
                },
                _ => break,
            };
        }
        match self.ty(base) {
            Some(Ty::Records(_, path)) if matches!(base, Expr::Name(_)) => path.len(),
            _ => 0,
        }
    }

    /// Visits `expr`; `chained` is true when it is part of a longer chain of
    /// fields that is reported whole.
    fn expr(&mut self, expr: &Expr, chained: bool) {
        self.given_key(expr);
        match expr {
            Expr::Attribute(attribute) => {
                let ty = self.attribute(attribute);
                if !chained {
                    match &ty {
                        Some(Ty::Records(root, path)) if !path.is_empty() => {
                            let from = self.inherited(expr);
                            let (root, path) = (root.clone(), path.clone());
                            self.emit_from(root, path, CodeUse::Attribute, expr.start(), from);
                        }
                        Some(Ty::Framework(full)) => {
                            let root = CodeRoot::Framework(full.clone());
                            self.emit(root, Vec::new(), CodeUse::Attribute, expr.start());
                        }
                        _ => {}
                    }
                }
                let continues = matches!(ty, Some(Ty::Records(..) | Ty::Framework(_)));
                self.expr(&attribute.value, continues);
            }
            Expr::Subscript(subscript) => {
                match self.ty(&subscript.value) {
                    Some(Ty::Env) => {
                        if let Some(model) = model_name(&subscript.slice) {
                            self.emit(
                                CodeRoot::Model(model),
                                Vec::new(),
                                CodeUse::Attribute,
                                expr.start(),
                            );
                        }
                    }
                    Some(Ty::Framework(full)) if is_config(&full) => {
                        if let Some(key) = literal(&subscript.slice) {
                            let how = match subscript.ctx {
                                ExprContext::Load if self.tested.contains(&expr.start()) => {
                                    CodeUse::ConfigItemTested
                                }
                                ExprContext::Load => CodeUse::ConfigItem,
                                _ => CodeUse::ConfigSet,
                            };
                            self.emit(CodeRoot::Config, vec![key.to_string()], how, expr.start());
                        }
                    }
                    _ => {}
                }
                let keeps = matches!(self.ty(expr), Some(Ty::Records(..)));
                self.expr(&subscript.value, chained && keeps);
                self.expr(&subscript.slice, false);
            }
            Expr::Call(call) => self.call_expr(expr, call, chained),
            Expr::ListComp(comp) => self.comprehension(&comp.generators, &[&comp.elt]),
            Expr::SetComp(comp) => self.comprehension(&comp.generators, &[&comp.elt]),
            Expr::Generator(comp) => self.comprehension(&comp.generators, &[&comp.elt]),
            Expr::DictComp(comp) => {
                let mut parts: Vec<&Expr> = vec![&comp.value];
                parts.extend(comp.key.as_deref());
                self.comprehension(&comp.generators, &parts);
            }
            _ => walk_expr(self, expr),
        }
    }

    fn call_expr(&mut self, expr: &Expr, call: &ExprCall, chained: bool) {
        if let Some(kind) = call.arguments.find_keyword("type")
            && literal(&kind.value) == Some("json")
            && let Some(Ty::Framework(full)) = self.ty(&call.func)
            && full == "odoo.http.route"
        {
            let root = CodeRoot::Framework(full);
            self.emit(root, Vec::new(), CodeUse::JsonRoute, kind.start());
        }
        if base64_call(call, &["b64decode", "decodebytes", "standard_b64decode"])
            && let Some(Expr::Attribute(read)) = call.arguments.args.first()
            && let Some(Ty::Records(root, path)) = self.attribute(read)
            && !path.is_empty()
        {
            let from = self.inherited(&call.arguments.args[0]);
            self.emit_from(root, path, CodeUse::Base64Decoded, read.start(), from);
        }
        let Expr::Attribute(func) = &*call.func else {
            return walk_expr(self, expr);
        };
        let method = func.attr.as_str();
        let receiver = self.ty(&func.value);
        let mut handled: Vec<&Expr> = Vec::new();
        // Called, it is used whatever the chain after it reads.
        let class = match &receiver {
            Some(Ty::Framework(full)) => Some(full.as_str()),
            Some(Ty::Env) => Some(ENVIRONMENT),
            _ => None,
        };
        if let Some(class) = class {
            let root = CodeRoot::Framework(format!("{class}.{method}"));
            self.emit(root, Vec::new(), CodeUse::Attribute, func.start());
        }
        if let Some(Ty::Framework(full)) = &receiver
            && is_config(full)
            && method == "get"
            && let Some(key) = call.arguments.args.first().and_then(literal)
        {
            let how = if self.tested.contains(&expr.start()) {
                CodeUse::ConfigGetTested
            } else {
                CodeUse::ConfigGet
            };
            self.emit(CodeRoot::Config, vec![key.to_string()], how, expr.start());
        }
        if let Some(Ty::Records(root, path)) = &receiver {
            // `records.env(...)` calls the environment, not a method.
            if !NOT_FIELDS.contains(&method) {
                let mut called = path.clone();
                called.push(method.to_string());
                let from = self.inherited(&func.value);
                self.emit_from(root.clone(), called, CodeUse::Call, func.attr.start(), from);
            }
            let arguments = &call.arguments;
            if WRITE_VALUES.contains(&method) {
                let values = arguments
                    .args
                    .first()
                    .or_else(|| arguments.find_keyword("vals").map(|keyword| &keyword.value))
                    .or_else(|| {
                        arguments
                            .find_keyword("default")
                            .map(|keyword| &keyword.value)
                    });
                if let Some(values) = values {
                    self.values(values, root, path);
                }
            }
            if DOMAIN_ARGUMENT.contains(&method) {
                let domain = arguments.args.first().or_else(|| {
                    arguments
                        .find_keyword("domain")
                        .map(|keyword| &keyword.value)
                });
                if let Some(domain) = domain {
                    self.domain(domain, root, path);
                }
            }
            if FIELD_STRINGS.contains(&method) {
                for argument in &arguments.args {
                    self.field_strings(argument, root, path);
                }
            }
            if RECORD_CALLBACKS.contains(&method) {
                let callbacks = arguments
                    .args
                    .iter()
                    .chain(arguments.keywords.iter().map(|keyword| &keyword.value));
                for argument in callbacks {
                    if let Expr::Lambda(lambda) = argument {
                        self.lambda(lambda, Ty::Records(root.clone(), path.clone()));
                        handled.push(argument);
                    }
                }
            }
        }
        let keeps = match receiver {
            Some(Ty::Records(..)) => SAME_RECORDS.contains(&method) || method == "mapped",
            Some(Ty::Framework(_)) => true,
            _ => false,
        };
        self.expr(&func.value, chained && keeps);
        for argument in &call.arguments.args {
            if !handled.iter().any(|done| std::ptr::eq(*done, argument)) {
                self.expr(argument, false);
            }
        }
        for keyword in &call.arguments.keywords {
            if !handled
                .iter()
                .any(|done| std::ptr::eq(*done, &keyword.value))
            {
                self.expr(&keyword.value, false);
            }
        }
    }

    fn lambda(&mut self, lambda: &ExprLambda, record: Ty) {
        let parameters = lambda.parameters.as_deref();
        let first = parameters.and_then(|parameters| {
            parameters
                .posonlyargs
                .iter()
                .chain(&parameters.args)
                .next()
                .map(|parameter| parameter.parameter.name.as_str().to_string())
        });
        let scoped = self.scopes.len();
        if let Some(first) = first {
            self.scopes.push((first, Some(record)));
        }
        self.expr(&lambda.body, false);
        self.scopes.truncate(scoped);
    }

    fn comprehension(&mut self, generators: &[Comprehension], parts: &[&Expr]) {
        let scoped = self.scopes.len();
        for generator in generators {
            self.expr(&generator.iter, false);
            let ty = self.records(&generator.iter);
            match &generator.target {
                Expr::Name(name) => self.scopes.push((name.id.as_str().to_string(), ty)),
                target => {
                    for name in names(target) {
                        self.scopes.push((name, None));
                    }
                }
            }
            for condition in &generator.ifs {
                self.expr(condition, false);
            }
        }
        for part in parts {
            self.expr(part, false);
        }
        self.scopes.truncate(scoped);
    }

    /// The keys of a values dict, or of a list of them, on records reached
    /// through `path`. One2many and many2many commands that carry values
    /// are followed into the comodel.
    fn values(&mut self, expr: &Expr, root: &CodeRoot, path: &[String]) {
        match expr {
            Expr::Dict(dict) => {
                for item in &dict.items {
                    let Some(key) = item.key.as_ref() else {
                        continue;
                    };
                    let Some(field) = literal(key) else {
                        continue;
                    };
                    let mut field_path = path.to_vec();
                    field_path.push(field.to_string());
                    // The receiver's fields are reported at the call.
                    self.emit_from(
                        root.clone(),
                        field_path.clone(),
                        CodeUse::Values,
                        key.start(),
                        path.len(),
                    );
                    if base64_bytes(&item.value) {
                        self.emit_from(
                            root.clone(),
                            field_path.clone(),
                            CodeUse::Base64Bytes,
                            item.value.start(),
                            path.len(),
                        );
                    }
                    if let Some(value) = plain(&item.value) {
                        self.key_set(root, &field_path, value, item.value.start(), path.len());
                    }
                    for command in elements(&item.value) {
                        if let Some(values) = command_values(command) {
                            self.values(values, root, &field_path);
                        }
                    }
                }
            }
            Expr::List(_) | Expr::Tuple(_) => {
                for element in elements(expr) {
                    if matches!(element, Expr::Dict(_) | Expr::Name(_) | Expr::Call(_)) {
                        self.values(element, root, path);
                    }
                }
            }
            // A name the function fills with values, or a helper method of
            // the class that returns them: the keys are where they are
            // written.
            Expr::Name(name) => {
                if let Some(keys) = self.dict_vars.get(name.id.as_str()).cloned() {
                    self.keys(&keys, root, path);
                }
            }
            Expr::Call(call) => {
                let keys = self
                    .receiver
                    .as_deref()
                    .and_then(|receiver| helper_call(call, receiver, self.helpers))
                    .cloned();
                if let Some(keys) = keys {
                    self.keys(&keys, root, path);
                }
            }
            _ => {}
        }
    }

    fn keys(&mut self, keys: &[Key], root: &CodeRoot, path: &[String]) {
        for key in keys {
            let mut field_path = path.to_vec();
            field_path.push(key.name.clone());
            if let Some((value, at)) = &key.value {
                self.key_set(root, &field_path, value, *at, path.len());
            }
            self.emit_from(
                root.clone(),
                field_path,
                CodeUse::Values,
                key.at,
                path.len(),
            );
        }
    }

    /// The plain string `value` written to the field at the end of `path`.
    fn key_set(
        &mut self,
        root: &CodeRoot,
        path: &[String],
        value: &str,
        at: TextSize,
        from: usize,
    ) {
        let mut path = path.to_vec();
        path.push(value.to_string());
        self.emit_from(root.clone(), path, CodeUse::KeySet, at, from);
    }

    /// `target = value`, for a field or a key of values the method is given.
    fn assigned_key(&mut self, target: &Expr, value: &Expr) {
        let Some(key) = plain(value) else {
            return;
        };
        match target {
            Expr::Attribute(attribute) => {
                if let Some(Ty::Records(root, path)) = self.attribute(attribute)
                    && !path.is_empty()
                {
                    let from = self.inherited(target);
                    self.key_set(&root, &path, key, value.start(), from);
                }
            }
            Expr::Subscript(subscript) => {
                if let (Some(root), Some(field)) =
                    (self.given_root(&subscript.value), literal(&subscript.slice))
                {
                    self.key_set(&root, &[field.to_string()], key, value.start(), 0);
                }
            }
            _ => {}
        }
    }

    /// `order.state == "done"`, or `in` a list of that one string: with
    /// others beside it, the comparison still finds records.
    fn compared_key(&mut self, compare: &ruff_python_ast::ExprCompare) {
        for (index, op) in compare.ops.iter().enumerate() {
            let (left, right) = (&compare.operands[index], &compare.operands[index + 1]);
            let (field, value) = match op {
                CmpOp::Eq | CmpOp::NotEq if plain(left).is_some() => (right, left),
                CmpOp::Eq | CmpOp::NotEq => (left, right),
                CmpOp::In | CmpOp::NotIn => match elements(right).as_slice() {
                    [one] => (left, *one),
                    _ => continue,
                },
                _ => continue,
            };
            if let (Expr::Attribute(attribute), Some(value)) = (field, plain(value))
                && let Some(Ty::Records(root, mut path)) = self.attribute(attribute)
                && !path.is_empty()
            {
                path.push(value.to_string());
                let from = self.inherited(field);
                self.emit_from(root, path, CodeUse::KeyCompared, field.start(), from);
            }
        }
    }

    /// A key read from or written to values the method is given.
    fn given_key(&mut self, expr: &Expr) {
        match expr {
            Expr::Subscript(subscript) => {
                if let Some(root) = self.given_root(&subscript.value) {
                    let how = match subscript.ctx {
                        ExprContext::Store => CodeUse::Values,
                        _ => CodeUse::ValuesItem,
                    };
                    self.key(root, &subscript.slice, how);
                }
            }
            Expr::Compare(compare) => {
                self.compared_key(compare);
                for (index, op) in compare.ops.iter().enumerate() {
                    if matches!(op, CmpOp::In | CmpOp::NotIn)
                        && let Some(root) = self.given_root(&compare.operands[index + 1])
                    {
                        self.key(root, &compare.operands[index], CodeUse::ValuesRead);
                    }
                }
            }
            Expr::Call(call) => {
                let Expr::Attribute(func) = &*call.func else {
                    return;
                };
                let (Some(root), arguments) = (self.given_root(&func.value), &call.arguments)
                else {
                    return;
                };
                let how = match (func.attr.as_str(), arguments.args.len()) {
                    ("get", _) | ("pop", 2) => CodeUse::ValuesRead,
                    ("pop", _) => CodeUse::ValuesItem,
                    ("setdefault", _) => CodeUse::Values,
                    ("update", _) => {
                        for argument in &arguments.args {
                            self.values(argument, &root, &[]);
                        }
                        for keyword in &arguments.keywords {
                            if let Some(name) = &keyword.arg {
                                let path = vec![name.as_str().to_string()];
                                if let Some(value) = plain(&keyword.value) {
                                    self.key_set(&root, &path, value, keyword.value.start(), 0);
                                }
                                self.emit(root.clone(), path, CodeUse::Values, keyword.start());
                            }
                        }
                        return;
                    }
                    _ => return,
                };
                if let Some(first) = arguments.args.first() {
                    self.key(root, first, how);
                }
            }
            _ => {}
        }
    }

    /// Whose values `expr` holds, when it is a name of [`Given`].
    fn given_root(&self, expr: &Expr) -> Option<CodeRoot> {
        match expr {
            Expr::Name(name) => self.given.names.get(name.id.as_str()).cloned(),
            _ => None,
        }
    }

    fn key(&mut self, root: CodeRoot, key: &Expr, how: CodeUse) {
        let Some(field) = literal(key) else {
            return;
        };
        let how = match how {
            CodeUse::ValuesItem if self.given.tested.contains(field) => CodeUse::ValuesRead,
            how => how,
        };
        self.emit(root, vec![field.to_string()], how, key.start());
    }

    /// The field paths of the conditions of a literal domain.
    fn domain(&mut self, expr: &Expr, root: &CodeRoot, path: &[String]) {
        for condition in elements(expr) {
            let parts = elements(condition);
            if parts.len() != 3 {
                continue;
            }
            if let Some(field) = literal(parts[0]) {
                let mut field_path = path.to_vec();
                field_path.extend(split(field));
                self.emit_from(
                    root.clone(),
                    field_path,
                    CodeUse::Domain,
                    parts[0].start(),
                    path.len(),
                );
                if let Some(value) = domain_key(&parts) {
                    let mut key_path = path.to_vec();
                    key_path.extend(split(field));
                    key_path.push(value.to_string());
                    self.emit_from(
                        root.clone(),
                        key_path,
                        CodeUse::KeyCompared,
                        parts[0].start(),
                        path.len(),
                    );
                }
            }
        }
    }

    /// A field path given as a string, or a list of them, as in
    /// `read(["name", "email"])`.
    fn field_strings(&mut self, expr: &Expr, root: &CodeRoot, path: &[String]) {
        let strings: Vec<&Expr> = match expr {
            Expr::StringLiteral(_) => vec![expr],
            Expr::List(_) | Expr::Tuple(_) => elements(expr),
            _ => Vec::new(),
        };
        for string in strings {
            if let Some(field) = literal(string) {
                let mut field_path = path.to_vec();
                field_path.extend(split(field));
                self.emit_from(
                    root.clone(),
                    field_path,
                    CodeUse::FieldString,
                    string.start(),
                    path.len(),
                );
            }
        }
    }
}

impl<'e> Visitor<'e> for Code<'_, '_> {
    fn visit_stmt(&mut self, stmt: &'e Stmt) {
        match stmt {
            // A nested class has a body of its own.
            Stmt::ClassDef(_) => {}
            Stmt::Assign(assign) if base64_bytes(&assign.value) => {
                for target in &assign.targets {
                    if let Expr::Attribute(attribute) = target
                        && let Some(Ty::Records(root, path)) = self.attribute(attribute)
                        && !path.is_empty()
                    {
                        let from = self.inherited(target);
                        self.emit_from(
                            root,
                            path,
                            CodeUse::Base64Bytes,
                            assign.value.start(),
                            from,
                        );
                    }
                }
                walk_stmt(self, stmt);
            }
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    self.assigned_key(target, &assign.value);
                }
                walk_stmt(self, stmt);
            }
            other => walk_stmt(self, other),
        }
    }

    fn visit_expr(&mut self, expr: &'e Expr) {
        self.expr(expr, false);
    }
}

/// A call of a `base64` function named in `names`, as `base64.b64encode(x)`
/// or `b64encode(x)` after `from base64 import b64encode`.
fn base64_call(call: &ExprCall, names: &[&str]) -> bool {
    match &*call.func {
        Expr::Attribute(func) => {
            matches!(&*func.value, Expr::Name(module) if module.id.as_str() == "base64")
                && names.contains(&func.attr.as_str())
        }
        Expr::Name(name) => names.contains(&name.id.as_str()),
        _ => false,
    }
}

/// The bytes `base64.b64encode(x)` returns, not decoded to a string.
fn base64_bytes(value: &Expr) -> bool {
    matches!(value, Expr::Call(call)
        if base64_call(call, &["b64encode", "encodebytes", "standard_b64encode"]))
}

/// The values a one2many or many2many command carries: `Command.create(v)`,
/// `Command.update(id, v)`, `(0, 0, v)` and `(1, id, v)`.
fn command_values(command: &Expr) -> Option<&Expr> {
    match command {
        Expr::Call(call) => {
            let Expr::Attribute(func) = &*call.func else {
                return None;
            };
            let is_command = match &*func.value {
                Expr::Name(name) => name.id.as_str() == "Command",
                Expr::Attribute(attribute) => attribute.attr.as_str() == "Command",
                _ => false,
            };
            if !is_command {
                return None;
            }
            match func.attr.as_str() {
                "create" => call.arguments.args.first(),
                "update" => call.arguments.args.get(1),
                _ => None,
            }
        }
        Expr::Tuple(_) | Expr::List(_) => {
            let parts = elements(command);
            let Expr::NumberLiteral(code) = parts.first()? else {
                return None;
            };
            let code = code.value.as_int()?.as_u8()?;
            (matches!(code, 0 | 1) && parts.len() == 3).then(|| parts[2])
        }
        _ => None,
    }
}

/// The field paths of the conditions of `domain=` in a field definition,
/// on its comodel: a literal list, or a string that holds one. A field of a
/// string domain is placed at the string.
pub(super) fn field_domain(
    source: &SourceFile<'_>,
    value: &Expr,
    field: &FieldName,
    comodel: &ModelName,
) -> Vec<CodeRef> {
    let Expr::Call(call) = value else {
        return Vec::new();
    };
    let Some(domain) = call
        .arguments
        .find_keyword("domain")
        .map(|keyword| &keyword.value)
    else {
        return Vec::new();
    };
    let parsed;
    let (domain, at) = match domain {
        Expr::StringLiteral(text) => {
            let Ok(found) = parse_expression(text.value.to_str().trim()) else {
                return Vec::new();
            };
            parsed = found;
            (&*parsed.syntax().body, Some(text.start()))
        }
        written => (written, None),
    };
    elements(domain)
        .into_iter()
        .filter_map(|condition| {
            let [path, _, _] = elements(condition)[..] else {
                return None;
            };
            Some(CodeRef {
                root: CodeRoot::Comodel(Box::new((comodel.clone(), field.clone()))),
                path: split(literal(path)?).collect(),
                how: CodeUse::Domain,
                location: source.location(at.unwrap_or(path.start())),
                written_from: 0,
            })
        })
        .collect()
}

/// The elements of a list or tuple literal, or the element a list
/// comprehension builds; nothing for anything else.
pub(crate) fn elements(expr: &Expr) -> Vec<&Expr> {
    match expr {
        Expr::List(list) => list.elts.iter().collect(),
        Expr::Tuple(tuple) => tuple.elts.iter().collect(),
        Expr::ListComp(comp) => vec![&comp.elt],
        _ => Vec::new(),
    }
}

/// Names bound by an unpacking target.
fn names(target: &Expr) -> Vec<String> {
    match target {
        Expr::Name(name) => vec![name.id.as_str().to_string()],
        Expr::Tuple(_) | Expr::List(_) => elements(target).into_iter().flat_map(names).collect(),
        Expr::Starred(starred) => names(&starred.value),
        _ => Vec::new(),
    }
}

/// Where the expressions of `body` start whose value is only tested: a
/// condition (`if`, `while`, `assert`, `x if c else y`, also through `and`,
/// `or` and `not`) or the container of `in` and `not in`.
fn tested(body: &[Stmt]) -> HashSet<TextSize> {
    struct Tested(HashSet<TextSize>);
    impl Tested {
        fn condition(&mut self, expr: &Expr) {
            self.0.insert(expr.start());
            match expr {
                Expr::BoolOp(boolop) => {
                    for value in &boolop.values {
                        self.condition(value);
                    }
                }
                Expr::UnaryOp(unary) if unary.op == ruff_python_ast::UnaryOp::Not => {
                    self.condition(&unary.operand);
                }
                _ => {}
            }
        }
    }
    impl<'e> Visitor<'e> for Tested {
        fn visit_stmt(&mut self, stmt: &'e Stmt) {
            match stmt {
                Stmt::If(if_stmt) => {
                    self.condition(&if_stmt.test);
                    for clause in &if_stmt.elif_else_clauses {
                        if let Some(test) = &clause.test {
                            self.condition(test);
                        }
                    }
                }
                Stmt::While(while_stmt) => self.condition(&while_stmt.test),
                Stmt::Assert(assert) => self.condition(&assert.test),
                _ => {}
            }
            walk_stmt(self, stmt);
        }
        fn visit_expr(&mut self, expr: &'e Expr) {
            match expr {
                Expr::If(if_exp) => self.condition(&if_exp.test),
                Expr::Compare(compare)
                    if compare.ops.iter().all(|op| {
                        matches!(
                            op,
                            ruff_python_ast::CmpOp::In | ruff_python_ast::CmpOp::NotIn
                        )
                    }) =>
                {
                    for comparator in compare.comparators() {
                        self.0.insert(comparator.start());
                    }
                }
                _ => {}
            }
            walk_expr(self, expr);
        }
    }
    let mut found = Tested(HashSet::new());
    found.visit_body(body);
    found.0
}

fn is_form_call(expr: &Expr) -> bool {
    matches!(expr, Expr::Call(call) if matches!(&*call.func, Expr::Name(name) if name.id.as_str() == "Form"))
}

/// What every `return` of `def` gives, when it is the same records each
/// time. `return`, `return None` and `return False` do not count; any other
/// value Pontix cannot type makes it unknown.
pub(super) fn returns(
    source: &SourceFile<'_>,
    def: &StmtFunctionDef,
    context: Context<'_>,
) -> Option<Ty> {
    let mut values = Vec::new();
    return_values(&def.body, &mut values);
    if values.is_empty() {
        return None;
    }
    let mut code = Code::new(source, def, context);
    code.bind_body(&def.body);
    let mut found: Option<Ty> = None;
    for value in values {
        // `return name` gives what the name last holds there, when that is
        // certain; otherwise what it holds anywhere in the method.
        let reaching = match value {
            Expr::Name(name) => reaching(&def.body, value, name.id.as_str()),
            _ => None,
        };
        let ty = code
            .ty(reaching.unwrap_or(value))
            .filter(|ty| matches!(ty, Ty::Records(..)))?;
        match &found {
            None => found = Some(ty),
            Some(known) if *known != ty => return None,
            Some(_) => {}
        }
    }
    found
}

/// What each method of a non-model class returns. A method returning what
/// another one does is typed once that one is: two rounds cover a helper
/// calling a helper.
pub(super) fn class_returns(
    source: &SourceFile<'_>,
    class: &StmtClassDef,
    owner: Owner<'_>,
    aliases: &Aliases,
    inherited: &Returns,
    known: &Returns,
) -> Returns {
    let mut found = overlay(inherited, known);
    for _ in 0..2 {
        // A method the class defines replaces the one it inherits.
        let mut round = inherited.clone();
        for stmt in &class.body {
            if let Stmt::FunctionDef(def) = stmt {
                let context = Context {
                    owner,
                    aliases,
                    helpers: &NO_HELPERS,
                    returns: &found,
                };
                round.insert(def.name.as_str().to_string(), returns(source, def, context));
            }
        }
        found = round;
    }
    found
}

/// What `name` holds where `value` is returned: the value of the last
/// `name = ...` before that `return`, on the way out through the blocks
/// around it. `None` when that is not certain, as when a branch before it,
/// a loop or a `try` around it, or an unpacking assigns the name.
fn reaching<'e>(body: &'e [Stmt], value: &Expr, name: &str) -> Option<&'e Expr> {
    match reach(body, value, name) {
        Reach::Value(found) => Some(found),
        _ => None,
    }
}

enum Reach<'e> {
    /// The `return` is not in the block.
    Absent,
    /// It is, and nothing before it in the block assigns the name.
    Open,
    /// The value the name last holds.
    Value(&'e Expr),
    /// Assigned in a way Pontix cannot follow.
    Unknown,
}

fn reach<'e>(body: &'e [Stmt], value: &Expr, name: &str) -> Reach<'e> {
    for (index, stmt) in body.iter().enumerate() {
        let here = matches!(stmt, Stmt::Return(ret)
            if ret.value.as_deref().is_some_and(|found| std::ptr::eq(found, value)));
        if !here {
            let inner = blocks(stmt)
                .into_iter()
                .map(|block| reach(block, value, name))
                .find(|found| !matches!(found, Reach::Absent));
            match inner {
                None => continue,
                Some(Reach::Open) => {}
                Some(decided) => return decided,
            }
            // Out of a loop or a `try`, an assignment in any of its blocks
            // may have run last; `with ... as name` assigns before its body.
            let around = matches!(stmt, Stmt::For(_) | Stmt::While(_) | Stmt::Try(_))
                || matches!(stmt, Stmt::With(with) if with.items.iter().any(|item| {
                    item.optional_vars
                        .as_deref()
                        .is_some_and(|target| names(target).iter().any(|bound| bound == name))
                }));
            if around && assigns(std::slice::from_ref(stmt), name) {
                return Reach::Unknown;
            }
        }
        for before in body[..index].iter().rev() {
            if let Stmt::Assign(assign) = before
                && let [Expr::Name(target)] = assign.targets.as_slice()
                && target.id.as_str() == name
            {
                return Reach::Value(&assign.value);
            }
            if assigns(std::slice::from_ref(before), name) {
                return Reach::Unknown;
            }
        }
        return Reach::Open;
    }
    Reach::Absent
}

/// The blocks a compound statement holds; nested functions and classes are
/// their own scope.
fn blocks(stmt: &Stmt) -> Vec<&[Stmt]> {
    match stmt {
        Stmt::If(if_stmt) => std::iter::once(&if_stmt.body[..])
            .chain(
                if_stmt
                    .elif_else_clauses
                    .iter()
                    .map(|clause| &clause.body[..]),
            )
            .collect(),
        Stmt::For(for_stmt) => vec![&for_stmt.body, &for_stmt.orelse],
        Stmt::While(while_stmt) => vec![&while_stmt.body, &while_stmt.orelse],
        Stmt::With(with) => vec![&with.body],
        Stmt::Try(try_stmt) => std::iter::once(&try_stmt.body[..])
            .chain(try_stmt.handlers.iter().map(|handler| {
                let ruff_python_ast::ExceptHandler::ExceptHandler(handler) = handler;
                &handler.body[..]
            }))
            .chain([&try_stmt.orelse[..], &try_stmt.finalbody[..]])
            .collect(),
        Stmt::Match(match_stmt) => match_stmt.cases.iter().map(|case| &case.body[..]).collect(),
        _ => Vec::new(),
    }
}

/// Whether any statement of `stmts`, or of the blocks they hold, binds
/// `name`.
fn assigns(stmts: &[Stmt], name: &str) -> bool {
    stmts.iter().any(|stmt| {
        let bound = |target: &Expr| names(target).iter().any(|found| found == name);
        let here = match stmt {
            Stmt::Assign(assign) => assign.targets.iter().any(bound),
            Stmt::AnnAssign(assign) => bound(&assign.target),
            Stmt::AugAssign(assign) => bound(&assign.target),
            Stmt::For(for_stmt) => bound(&for_stmt.target),
            Stmt::With(with) => with
                .items
                .iter()
                .any(|item| item.optional_vars.as_deref().is_some_and(bound)),
            Stmt::Import(import) => import.names.iter().any(|alias| {
                alias
                    .asname
                    .as_ref()
                    .unwrap_or(&alias.name)
                    .as_str()
                    .split('.')
                    .next()
                    == Some(name)
            }),
            Stmt::ImportFrom(import) => import
                .names
                .iter()
                .any(|alias| alias.asname.as_ref().unwrap_or(&alias.name).as_str() == name),
            Stmt::FunctionDef(def) => def.name.as_str() == name,
            Stmt::ClassDef(class) => class.name.as_str() == name,
            _ => false,
        };
        here || blocks(stmt).into_iter().any(|block| assigns(block, name))
    })
}

/// The values `body` returns, without the bare `return`, `None` and
/// `False`, and without what nested functions and classes return.
fn return_values<'e>(body: &'e [Stmt], values: &mut Vec<&'e Expr>) {
    for stmt in body {
        match stmt {
            Stmt::Return(ret) => match ret.value.as_deref() {
                None | Some(Expr::NoneLiteral(_)) => {}
                Some(Expr::BooleanLiteral(literal)) if !literal.value => {}
                Some(value) => values.push(value),
            },
            Stmt::If(if_stmt) => {
                return_values(&if_stmt.body, values);
                for clause in &if_stmt.elif_else_clauses {
                    return_values(&clause.body, values);
                }
            }
            Stmt::For(for_stmt) => {
                return_values(&for_stmt.body, values);
                return_values(&for_stmt.orelse, values);
            }
            Stmt::While(while_stmt) => {
                return_values(&while_stmt.body, values);
                return_values(&while_stmt.orelse, values);
            }
            Stmt::With(with) => return_values(&with.body, values),
            Stmt::Try(try_stmt) => {
                return_values(&try_stmt.body, values);
                for handler in &try_stmt.handlers {
                    let ruff_python_ast::ExceptHandler::ExceptHandler(handler) = handler;
                    return_values(&handler.body, values);
                }
                return_values(&try_stmt.orelse, values);
                return_values(&try_stmt.finalbody, values);
            }
            Stmt::Match(match_stmt) => {
                for case in &match_stmt.cases {
                    return_values(&case.body, values);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn literal(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::StringLiteral(literal) => Some(literal.value.to_str()),
        _ => None,
    }
}

/// The one plain string a domain condition compares its field with:
/// `("state", "=", "done")`, or `in` a list of that string alone.
pub(crate) fn domain_key<'e>(condition: &[&'e Expr]) -> Option<&'e str> {
    let [_, operator, value] = condition else {
        return None;
    };
    match literal(operator)? {
        "=" | "!=" => plain(value),
        "in" | "not in" => match elements(value).as_slice() {
            [one] => plain(one),
            _ => None,
        },
        _ => None,
    }
}

/// A literal that may be the key of a selection: short, without spaces.
pub(crate) fn plain(expr: &Expr) -> Option<&str> {
    literal(expr).filter(|value| crate::source::is_key(value))
}

fn model_name(expr: &Expr) -> Option<ModelName> {
    literal(expr)
        .filter(|name| !name.is_empty())
        .map(ModelName::new)
}

fn split(path: &str) -> impl Iterator<Item = String> + '_ {
    path.split('.')
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use pontix_core::{CodeRef, CodeRoot, CodeUse, Returned};

    use crate::python::parse_python;

    /// Each field or model reference as `root:path how line`, for easy
    /// comparison: method calls, selection keys and framework names are left to
    /// [`show_all`].
    fn show(refs: &[CodeRef]) -> Vec<String> {
        let fields: Vec<CodeRef> = refs
            .iter()
            .filter(|r| {
                !matches!(
                    r.how,
                    CodeUse::Call | CodeUse::KeySet | CodeUse::KeyCompared
                ) && !matches!(r.root, CodeRoot::Framework(_))
            })
            .cloned()
            .collect();
        show_all(&fields)
    }

    fn returned_text(returned: &Returned) -> String {
        let root = match &returned.records.root {
            CodeRoot::Own => "self".to_string(),
            CodeRoot::Model(model) => model.to_string(),
            CodeRoot::Comodel(field) => format!("{} of {}", field.0, field.1),
            CodeRoot::Xmlid(xmlid) => format!("ref({xmlid})"),
            CodeRoot::Prepared(method) => format!("{method}()"),
            CodeRoot::Returned(inner) => returned_text(inner),
            CodeRoot::Framework(name) => name.clone(),
            CodeRoot::Called(function) => format!("{function}()"),
            CodeRoot::Config => "config".to_string(),
        };
        let mut parts = vec![root];
        parts.extend(returned.records.path.iter().cloned());
        format!("{}.{}()", parts.join("."), returned.method)
    }

    fn show_all(refs: &[CodeRef]) -> Vec<String> {
        refs.iter()
            .map(|r| {
                let root = match &r.root {
                    CodeRoot::Own => "self".to_string(),
                    CodeRoot::Model(model) => model.to_string(),
                    CodeRoot::Comodel(field) => format!("{} of {}", field.0, field.1),
                    CodeRoot::Xmlid(xmlid) => format!("ref({xmlid})"),
                    CodeRoot::Prepared(method) => format!("{method}()"),
                    CodeRoot::Framework(name) => name.clone(),
                    CodeRoot::Config => "config".to_string(),
                    CodeRoot::Returned(returned) => returned_text(returned),
                    CodeRoot::Called(function) => format!("{function}()"),
                };
                let how = match r.how {
                    CodeUse::Attribute => "attr",
                    CodeUse::Values => "vals",
                    CodeUse::ValuesRead => "vals-read",
                    CodeUse::ValuesItem => "vals-item",
                    CodeUse::KeySet => "key-set",
                    CodeUse::KeyCompared => "key-compared",
                    CodeUse::Domain => "domain",
                    CodeUse::FieldString => "string",
                    CodeUse::Call => "call",
                    CodeUse::Import => "import",
                    CodeUse::ConfigItem => "item",
                    CodeUse::ConfigGet => "get",
                    CodeUse::ConfigItemTested => "item-tested",
                    CodeUse::ConfigGetTested => "get-tested",
                    CodeUse::OrmCall => "orm-call",
                    CodeUse::OrmRead => "orm-read",
                    CodeUse::OrmValues => "orm-vals",
                    CodeUse::OrmDomain => "orm-domain",
                    CodeUse::Base64Bytes => "b64-bytes",
                    CodeUse::Base64Decoded => "b64-decoded",
                    CodeUse::ConfigSet => "set",
                    CodeUse::JsonRoute => "json-route",
                };
                format!("{root}:{} {how} {}", r.path.join("."), r.location.line)
            })
            .collect()
    }

    fn model_refs(lines: &[&str]) -> Vec<String> {
        let file = parse_python(Path::new("models/x.py"), &lines.join("\n"));
        let refs: Vec<CodeRef> = file
            .models
            .iter()
            .flat_map(|model| &model.methods)
            .flat_map(|method| method.code_refs.clone())
            .collect();
        show(&refs)
    }

    fn other_refs(lines: &[&str]) -> Vec<String> {
        show(&parse_python(Path::new("tests/test_x.py"), &lines.join("\n")).code_refs)
    }

    #[test]
    fn the_registry_is_the_framework_registry_class() {
        let file = parse_python(
            Path::new("models/x.py"),
            &[
                "from odoo import models",
                "class Partner(models.Model):",
                "    _inherit = 'res.partner'",
                "    def x(self):",
                "        self.env.registry.clear_cache()",
                "        self.pool.cursor()",
            ]
            .join("\n"),
        );
        let names: Vec<&str> = file.models[0].methods[0]
            .code_refs
            .iter()
            .filter_map(|found| match &found.root {
                CodeRoot::Framework(name) if found.how == CodeUse::Attribute => Some(name.as_str()),
                _ => None,
            })
            .collect();
        assert!(names.contains(&"odoo.modules.registry.Registry.clear_cache"));
        assert!(names.contains(&"odoo.modules.registry.Registry.cursor"));
    }

    #[test]
    fn the_environment_and_its_cursor_are_framework_classes() {
        let file = parse_python(
            Path::new("models/x.py"),
            &[
                "from odoo import models",
                "from odoo.http import request",
                "class Partner(models.Model):",
                "    _inherit = 'res.partner'",
                "    def x(self):",
                "        cr = self.env.cr",
                "        cr.split_for_in_conditions(self.ids)",
                "        self.env.reset()",
                "        request.context.get('lang')",
                "        self.env.user.name",
            ]
            .join("\n"),
        );
        let refs = &file.models[0].methods[0].code_refs;
        let mut names: Vec<&str> = refs
            .iter()
            .filter_map(|found| match &found.root {
                CodeRoot::Framework(name) if found.how == CodeUse::Attribute => Some(name.as_str()),
                _ => None,
            })
            .collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(
            names,
            [
                "odoo.api.Environment.reset",
                "odoo.http.request.context",
                "odoo.http.request.context.get",
                "odoo.sql_db.Cursor",
                "odoo.sql_db.Cursor.split_for_in_conditions",
            ]
        );
        assert!(refs.iter().any(|found| found.root
            == CodeRoot::Model(pontix_core::ModelName::new("res.users"))
            && found.path == ["name"]));
    }

    #[test]
    fn fields_taken_from_a_bound_name_are_not_written_again() {
        let file = parse_python(
            Path::new("models/x.py"),
            &[
                "from odoo import models",
                "class StockPicking(models.Model):",
                "    _inherit = 'stock.picking'",
                "    def _x(self):",
                "        lines = self.move_line_ids_without_package",
                "        lines.product_id = False",
                "        lines.write({'lot_id': False})",
                "        for move in self.move_ids.filtered('picked'):",
                "            move.name",
            ]
            .join("\n"),
        );
        let written: Vec<(String, usize, u32)> = file.models[0].methods[0]
            .code_refs
            .iter()
            .map(|found| {
                (
                    found.path.join("."),
                    found.written_from,
                    found.location.line.get(),
                )
            })
            .collect();
        assert_eq!(
            written,
            [
                ("move_line_ids_without_package".to_string(), 0, 5),
                ("move_line_ids_without_package.product_id".to_string(), 1, 6),
                ("move_line_ids_without_package.write".to_string(), 1, 7),
                ("move_line_ids_without_package.lot_id".to_string(), 1, 7),
                ("move_ids".to_string(), 0, 8),
                ("move_ids.filtered".to_string(), 0, 8),
                // The field name given as a string: only it is written.
                ("move_ids.picked".to_string(), 1, 8),
                ("move_ids.name".to_string(), 1, 9),
            ]
        );
    }

    #[test]
    fn follows_self_and_reports_each_chain_once() {
        let refs = model_refs(&[
            "from odoo import models",
            "class SaleOrder(models.Model):",
            "    _inherit = 'sale.order'",
            "    def _compute(self):",
            "        for order in self:",
            "            order.x_total = order.order_line.sudo().product_uom.name",
            "            order.partner_id.write({'email': False})",
            "            self._context.get('lang')",
            "            order.action_confirm()",
        ]);
        assert_eq!(
            refs,
            [
                "self:x_total attr 6",
                "self:order_line.product_uom.name attr 6",
                "self:partner_id attr 7",
                "self:partner_id.email vals 7",
                // Read as a `BaseModel` member, deprecated in 19.
                "self:_context attr 8",
            ]
        );
    }

    #[test]
    fn base64_writes_and_decodes_of_fields() {
        let refs = model_refs(&[
            "import base64",
            "from base64 import b64decode",
            "from odoo import models",
            "class Partner(models.Model):",
            "    _inherit = 'res.partner'",
            "    def run(self, content):",
            "        self.env['ir.attachment'].create({'raw': base64.b64encode(content), 'name': base64.b64encode(content).decode()})",
            "        self.image_1920 = base64.b64encode(content)",
            "        base64.b64decode(self.image_1920)",
            "        b64decode(self.parent_id.image_128)",
            "        base64.b64decode(content)",
        ]);
        let base64: Vec<&String> = refs.iter().filter(|r| r.contains(" b64-")).collect();
        assert_eq!(
            base64,
            [
                "ir.attachment:raw b64-bytes 7",
                "self:image_1920 b64-bytes 8",
                "self:image_1920 b64-decoded 9",
                "self:parent_id.image_128 b64-decoded 10",
            ]
        );
    }

    #[test]
    fn env_models_values_domains_and_strings() {
        let refs = model_refs(&[
            "from odoo import Command, models",
            "class Picking(models.Model):",
            "    _inherit = 'stock.picking'",
            "    def run(self):",
            "        packs = self.env['stock.quant.package'].search([('name', '=', 'x'), '|', ('location_id.usage', '=', 'internal')])",
            "        lines = self.move_ids.mapped('move_line_ids')",
            "        lines.filtered(lambda l: l.result_package_id)",
            "        self.env['sale.order'].create({'order_line': [Command.create({'product_uom': 1}), (0, 0, {'tax_id': []})]})",
            "        self.read(['state', 'note'])",
            "        self.env['purchase.order'].create({'order_line': [(0, 0, {'product_uom': p}) for p in packs]})",
            "        self.env.user.company_id",
            "        self.env.ref('base.main_company').partner_id",
        ]);
        assert_eq!(
            refs,
            [
                "stock.quant.package: attr 5",
                "stock.quant.package:name domain 5",
                "stock.quant.package:location_id.usage domain 5",
                "self:move_ids attr 6",
                "self:move_ids.move_line_ids string 6",
                "self:move_ids.move_line_ids.result_package_id attr 7",
                "sale.order: attr 8",
                "sale.order:order_line vals 8",
                "sale.order:order_line.product_uom vals 8",
                "sale.order:order_line.tax_id vals 8",
                "self:state string 9",
                "self:note string 9",
                "purchase.order: attr 10",
                "purchase.order:order_line vals 10",
                "purchase.order:order_line.product_uom vals 10",
                "res.users:company_id attr 11",
                "ref(base.main_company):partner_id attr 12",
            ]
        );
    }

    #[test]
    fn values_built_by_helpers_and_local_names_are_followed() {
        let refs = model_refs(&[
            "from odoo import models",
            "class Wizard(models.TransientModel):",
            "    _name = 'wiz.move'",
            "    def _get_move_values(self, line):",
            "        return {",
            "            'name': line.name,",
            "            'product_uom': 1,",
            "        }",
            "    def _prepare_extra(self):",
            "        res = super()._prepare_extra()",
            "        res.update({'origin': 'x'})",
            "        res['note'] = 'y'",
            "        return res",
            "    def _not_values(self):",
            "        return 42",
            "    def action(self):",
            "        self.env['stock.move'].create(self._get_move_values(self))",
            "        vals = self._prepare_extra()",
            "        vals.setdefault('priority', '1')",
            "        self.env['stock.picking'].create([vals])",
            "        local = {'state': 'draft'}",
            "        self.env['stock.quant'].create(local)",
            "        self.env['stock.lot'].create(self._not_values())",
            "        other.create(self._get_move_values(self))",
        ]);
        assert_eq!(
            refs,
            [
                // On what `super()` prepares, too.
                "_prepare_extra():origin vals 11",
                "_prepare_extra():note vals 12",
                // Each key where it is written, in the helper.
                "stock.move:name vals 6",
                "stock.move:product_uom vals 7",
                "stock.picking:origin vals 11",
                "stock.picking:note vals 12",
                "stock.move: attr 17",
                "stock.picking:priority vals 19",
                "stock.picking: attr 20",
                "stock.quant:state vals 21",
                "stock.quant: attr 22",
                "stock.lot: attr 23",
            ]
        );
    }

    #[test]
    fn keys_of_values_a_method_is_given_are_read() {
        let keys = |lines: &[&str]| -> Vec<String> {
            model_refs(lines)
                .into_iter()
                .filter(|found| found.contains("vals"))
                .collect()
        };
        assert_eq!(
            keys(&[
                "from odoo import models",
                "class Move(models.Model):",
                "    _inherit = 'stock.move'",
                "    def create(self, vals_list):",
                "        for index, vals in enumerate(vals_list):",
                "            if vals.get('group_id'):",
                "                self.check(vals['group_id'])",
                "            vals['name'] = vals['origin']",
                "        return super().create(vals_list)",
                "    def write(self, vals):",
                "        copied = dict(vals)",
                "        copied.pop('state')",
                "        copied.update({'date': 1}, note=2)",
                "        return 'priority' in vals",
            ]),
            [
                "self:group_id vals-read 6",
                "self:group_id vals-read 7",
                "self:name vals 8",
                "self:origin vals-item 8",
                "self:state vals-item 12",
                "self:date vals 13",
                "self:note vals 13",
                "self:priority vals-read 14",
            ]
        );
        // What `super()` prepares; and names that may hold something else.
        assert_eq!(
            keys(&[
                "from odoo import models",
                "class Rule(models.Model):",
                "    _inherit = 'stock.rule'",
                "    def _get_stock_move_values(self, product):",
                "        vals = super()._get_stock_move_values(product)",
                "        vals['name'] = product.name",
                "        other = super()._get_other(product)",
                "        other['name'] = 1",
                "        return vals",
                "    def write(self, vals):",
                "        vals = self._clean(vals)",
                "        return vals['name']",
                "    def _prepare(self, vals):",
                "        return vals['name']",
            ]),
            ["_get_stock_move_values():name vals 6"]
        );
    }

    #[test]
    fn records_combined_with_operators_keep_the_left_model() {
        let refs = model_refs(&[
            "from odoo import models",
            "class Move(models.Model):",
            "    _inherit = 'account.move'",
            "    def run(self, other):",
            "        menus = self.env['ir.ui.menu'].browse()",
            "        root = self.env.ref('base.menu_root')",
            "        (menus - root).groups_id = False",
            "        (menus & root).name",
            "        (self.line_ids | other).quantity",
            "        (other - menus).name",
        ]);
        assert_eq!(
            refs,
            [
                "ir.ui.menu: attr 5",
                "ir.ui.menu:groups_id attr 7",
                "ir.ui.menu:name attr 8",
                "self:line_ids.quantity attr 9",
                "self:line_ids attr 9",
            ]
        );
    }

    #[test]
    fn variables_with_two_types_and_parameters_are_unknown() {
        let refs = model_refs(&[
            "from odoo import models",
            "class Move(models.Model):",
            "    _inherit = 'account.move'",
            "    def run(self, other):",
            "        rec = self.partner_id",
            "        if other:",
            "            rec = self.company_id",
            "        rec.name",
            "        other.name",
            "        x, y = self, self",
            "        x.name",
        ]);
        assert_eq!(refs, ["self:partner_id attr 5", "self:company_id attr 7"]);
    }

    #[test]
    fn test_cases_type_the_attributes_their_setup_assigns() {
        let refs = other_refs(&[
            "from odoo.tests import TransactionCase",
            "class TestX(TransactionCase):",
            "    @classmethod",
            "    def setUpClass(cls):",
            "        super().setUpClass()",
            "        cls.partner = cls.env['res.partner'].create({'name': 'A'})",
            "        cls.order = cls.env['sale.order'].create({'partner_id': cls.partner.id})",
            "    def test_one(self):",
            "        self.order.order_line.product_uom",
            "        self.partner.write({'groups_id': []})",
            "        self.unknown.name",
            "        with Form(self.env['purchase.order']) as po:",
            "            with po.order_line.new() as line:",
            "                line.taxes_id.clear()",
        ]);
        assert_eq!(
            refs,
            [
                "res.partner: attr 6",
                "res.partner:name vals 6",
                "sale.order: attr 7",
                "sale.order:partner_id vals 7",
                "res.partner:id attr 7",
                "sale.order:order_line.product_uom attr 9",
                "res.partner:groups_id vals 10",
                "purchase.order: attr 12",
                "purchase.order:order_line attr 13",
                "purchase.order:order_line.taxes_id attr 14",
            ]
        );
    }

    #[test]
    fn functions_use_env_and_never_type_self() {
        let refs = other_refs(&[
            "def post_init_hook(env):",
            "    env['res.partner'].search([('ref', '!=', False)]).write({'ref': False})",
            "class Helper:",
            "    def run(self):",
            "        self.partner_id.name",
        ]);
        assert_eq!(
            refs,
            [
                "res.partner: attr 2",
                "res.partner:ref domain 2",
                "res.partner:ref vals 2",
            ]
        );
    }

    #[test]
    fn a_controller_reaches_models_through_the_request() {
        let refs = other_refs(&[
            "from odoo import http",
            "from odoo.http import request",
            "class Portal(http.Controller):",
            "    def home(self, **post):",
            "        request.env['res.partner'].sudo().create({'mobile': post})",
            "        return http.request.env.user.groups_id",
            "    def other(self, request):",
            "        return request.env['res.partner'].mobile",
        ]);
        let models: Vec<&str> = refs
            .iter()
            .map(String::as_str)
            .filter(|found| found.starts_with("res."))
            .collect();
        assert_eq!(
            models,
            [
                "res.partner: attr 5",
                "res.partner:mobile vals 5",
                "res.users:groups_id attr 6",
            ]
        );
    }

    #[test]
    fn framework_names_and_record_calls() {
        let file = parse_python(
            Path::new("models/x.py"),
            &[
                "from odoo import api, models, tools",
                "from odoo.osv import expression",
                "from odoo.addons.sale.models import sale_order",
                "class Order(models.Model):",
                "    _inherit = 'sale.order'",
                "    @tools.ormcache_context('self.env.uid', keys=('lang',))",
                "    def run(self):",
                "        domain = expression.AND([[], []])",
                "        return self.read_group(domain, [], [])",
                "def hook(env):",
                "    import odoo.tools.misc as misc",
                "    env['res.partner']._where_calc([])",
                "    misc.format_date(env, False)",
                "    sale_order.anything",
                "    from odoo import fields",
                "    from odoo.tests import new_test_user",
                // A framework call is a use of the name, whatever follows.
                "    fields.first(env['res.partner']).name",
                "    new_test_user(env).login",
            ]
            .join("\n"),
        );
        let mut refs = file.code_refs.clone();
        refs.extend(file.models[0].methods[0].code_refs.clone());
        assert_eq!(
            show_all(&refs),
            [
                "odoo.api: import 1",
                "odoo.models: import 1",
                "odoo.tools: import 1",
                "odoo.osv.expression: import 2",
                "odoo.tools.misc: import 11",
                "odoo.fields: import 15",
                "odoo.tests.new_test_user: import 16",
                "res.partner: attr 12",
                "res.partner:_where_calc call 12",
                "odoo.tools.misc.format_date: attr 13",
                "odoo.fields.first():name attr 17",
                "odoo.fields.first: attr 17",
                "res.partner: attr 17",
                "odoo.tests.new_test_user():login attr 18",
                "odoo.tools.ormcache_context: attr 6",
                "odoo.osv.expression.AND: attr 8",
                "self:read_group call 9",
            ]
        );
    }

    #[test]
    fn configuration_keys_are_read_as_items_with_get_and_at_module_level() {
        let file = parse_python(
            Path::new("models/__init__.py"),
            &[
                "from odoo import tools",
                "from odoo.tools import config",
                "from odoo.tools.config import config as cfg",
                "if not config.get('without_demo'):",
                "    pass",
                "def hook(env):",
                "    path = tools.config['root_path']",
                "    lang = cfg.options.get('language', 'en_US')",
                "    config['my_own_key'] = True",
                "    tools.config.get(name)",
                "    other = {}",
                "    other['demo']",
                "    if config.get('proxy_mode') and 'x' in config.get('server_wide_modules'):",
                "        return config['db_name'].split(',')",
            ]
            .join("\n"),
        );
        let config: Vec<CodeRef> = file
            .code_refs
            .iter()
            .filter(|found| found.root == CodeRoot::Config)
            .cloned()
            .collect();
        assert_eq!(
            show_all(&config),
            [
                // Only tested: reads the same whatever the value holds.
                "config:without_demo get-tested 4",
                "config:root_path item 7",
                "config:language get 8",
                "config:my_own_key set 9",
                "config:proxy_mode get-tested 13",
                "config:server_wide_modules get-tested 13",
                "config:db_name item 14",
            ]
        );
    }

    #[test]
    fn a_method_returns_records_only_when_every_return_agrees() {
        let file = parse_python(
            Path::new("models/x.py"),
            &[
                "from odoo import models",
                "class Product(models.Model):",
                "    _inherit = 'product.product'",
                "    def _select_seller(self, partner_id=False):",
                "        sellers = self._get_filtered_sellers(partner_id=partner_id)",
                "        res = self.env['product.supplierinfo']",
                "        for seller in sellers:",
                "            res |= seller",
                "        return res and res.sorted('price')[:1]",
                "    def _own(self):",
                "        if not self:",
                "            return False",
                "        return self.filtered('active')",
                "    def _lines(self):",
                "        return self.seller_ids.product_id",
                "    def _overridden(self):",
                "        res = super()._overridden()",
                "        return res",
                "    def _mixed(self):",
                "        if self:",
                "            return self.env['res.partner']",
                "        return self.env['res.users']",
                "    def _action(self):",
                "        return {'type': 'ir.actions.act_window'}",
                "    def _nothing(self):",
                "        self.ensure_one()",
                // A name assigned twice: what it holds where it is returned.
                "    def _current(self):",
                "        website_id = self.env.context.get('website_id')",
                "        if website_id:",
                "            return self.browse(website_id)",
                "        website_id = self.browse(1).exists()",
                "        return website_id",
                "    def _branch(self):",
                "        res = self.env['res.partner']",
                "        if self:",
                "            res = self.env['res.users']",
                "        return res",
                "    def _loop(self):",
                "        res = self.env['res.partner']",
                "        for line in self:",
                "            if line:",
                "                return res",
                "            res = self.env['res.users']",
            ]
            .join("\n"),
        );
        let returns: Vec<(String, String)> = file
            .models
            .iter()
            .flat_map(|model| &model.methods)
            .map(|method| {
                let shown = match &method.returns {
                    None => "-".to_string(),
                    Some(records) => {
                        let root = match &records.root {
                            CodeRoot::Own => "self".to_string(),
                            CodeRoot::Model(model) => model.to_string(),
                            CodeRoot::Returned(returned) => returned_text(returned),
                            other => format!("{other:?}"),
                        };
                        std::iter::once(root)
                            .chain(records.path.iter().cloned())
                            .collect::<Vec<_>>()
                            .join(".")
                    }
                };
                (method.name.clone(), shown)
            })
            .collect();
        let expected = [
            ("_select_seller", "product.supplierinfo"),
            ("_own", "self"),
            ("_lines", "self.seller_ids.product_id"),
            // What `super()` returns: the other definitions say.
            ("_overridden", "self._overridden()"),
            ("_mixed", "-"),
            ("_action", "-"),
            ("_nothing", "-"),
            ("_current", "self"),
            // A branch or a loop may have assigned it last.
            ("_branch", "-"),
            ("_loop", "-"),
        ];
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|(name, shown)| (name.to_string(), shown.to_string()))
            .collect();
        assert_eq!(returns, expected);
    }

    #[test]
    fn what_a_method_returns_is_left_for_the_model_to_tell() {
        let refs = model_refs(&[
            "from odoo import models",
            "class StockMove(models.Model):",
            "    _inherit = 'stock.move'",
            "    def _get_price(self):",
            "        seller = self.product_id._select_seller()",
            "        unit = seller.product_uom",
            "        vals = self._prepare_vals()",
            "        vals.update({'name': 'x'})",
            "        return self._get_moves().picking_id",
        ]);
        assert_eq!(
            refs,
            [
                "self:product_id attr 5",
                "self.product_id._select_seller():product_uom attr 6",
                "self._get_moves():picking_id attr 9",
            ]
        );
    }

    #[test]
    fn helpers_of_a_test_case_type_what_they_return() {
        let refs = other_refs(&[
            "from odoo.tests import Form, TransactionCase",
            "class TestProduction(TransactionCase):",
            "    @classmethod",
            "    def setUpClass(cls):",
            "        super().setUpClass()",
            "        cls.order = cls._create_order(cls.env.ref('mrp.bom_1'))",
            "    @classmethod",
            "    def _create_order(cls, bom):",
            "        form = Form(cls.env['mrp.production'])",
            "        form.bom_id = bom",
            "        return form.save()",
            "    def _latest(self):",
            "        return self._create_order(False)",
            "    def test_lot(self):",
            "        self.assertFalse(self.order.lot_producing_id)",
            "        self._latest().write({'lot_producing_id': 1})",
        ]);
        assert_eq!(
            refs,
            [
                "mrp.production: attr 9",
                "mrp.production:bom_id attr 10",
                "mrp.production:lot_producing_id attr 15",
                "mrp.production:lot_producing_id vals 16",
            ]
        );
    }

    #[test]
    fn test_cases_inherit_what_their_bases_hold_in_other_files() {
        use crate::python::{ParseOptions, PlainClass, parse_python_in};
        use pontix_core::Records;

        let model = |name: &str| Records {
            root: CodeRoot::Model(pontix_core::ModelName::new(name)),
            path: Vec::new(),
        };
        let asked = std::cell::RefCell::new(Vec::new());
        let bases = |full: &str| {
            asked.borrow_mut().push(full.to_string());
            match full {
                "odoo.addons.stock.tests.common.TestStockCommon" => Some(PlainClass {
                    name: "TestStockCommon".to_string(),
                    attributes: vec![("picking".to_string(), model("stock.picking"))],
                    returns: vec![("_create_move".to_string(), model("stock.move"))],
                }),
                "odoo.addons.custom_stock.tests.common.Common" => Some(PlainClass {
                    name: "Common".to_string(),
                    // The class below sets its own `picking`: its wins.
                    attributes: vec![("picking".to_string(), model("res.partner"))],
                    returns: Vec::new(),
                }),
                _ => None,
            }
        };
        let source = [
            "from odoo.addons.stock.tests import common as stock_common",
            "from .common import Common",
            "class TestMove(stock_common.TestStockCommon):",
            "    def test_move(self):",
            "        self.picking.move_ids_without_package",
            "        self._create_move().name",
            "class TestOwn(Common, TestMove):",
            "    @classmethod",
            "    def setUpClass(cls):",
            "        cls.picking = cls.env['stock.picking'].create({})",
            "    def test_own(self):",
            "        self.picking.group_id",
            "        self._create_move().procure_method",
        ]
        .join("\n");
        let file = parse_python_in(
            Path::new("custom_stock/tests/test_move.py"),
            &source,
            ParseOptions {
                read_code: true,
                package: Some("odoo.addons.custom_stock.tests"),
                bases: Some(&bases),
            },
        );
        assert_eq!(
            show(&file.code_refs),
            [
                "stock.picking:move_ids_without_package attr 5",
                "stock.move:name attr 6",
                "stock.picking: attr 10",
                "stock.picking:group_id attr 12",
                // `TestMove` in this file passes on what it inherits.
                "stock.move:procure_method attr 13",
            ]
        );
        assert_eq!(
            asked.into_inner(),
            [
                "odoo.addons.stock.tests.common.TestStockCommon",
                "odoo.addons.custom_stock.tests.common.Common",
            ]
        );
        let own = file
            .plain_classes
            .iter()
            .find(|class| class.name == "TestOwn")
            .expect("TestOwn is summed up");
        assert_eq!(
            own.attributes,
            [("picking".to_string(), model("stock.picking"))]
        );
        assert_eq!(
            own.returns,
            [("_create_move".to_string(), model("stock.move"))]
        );
    }
}
