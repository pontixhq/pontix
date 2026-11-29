//! The fields and models a function body uses, wherever the model is certain.
//!
//! A small, local type inference: an expression has a known type only when
//! it comes from `self` in a model's method, from `env["model"]` with a
//! literal name, from `env.ref("module.xmlid")`, or from a variable or test
//! class attribute assigned one of those. Fields are followed by name; the
//! indexer later resolves each step against the models of a version. Any
//! expression whose type is not certain is left out, never guessed.

use std::collections::HashMap;

use pontix_core::{CodeRef, CodeRoot, CodeUse, ModelName};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{
    Comprehension, Expr, ExprAttribute, ExprCall, ExprContext, ExprLambda, Operator, Stmt,
    StmtClassDef, StmtFunctionDef,
};
use ruff_text_size::{Ranged, TextSize};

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
}

/// The keys of the values dicts each method of a class returns, with where
/// each key is written: `_get_move_values` returning `{"name": ...}`.
pub(super) type Helpers = HashMap<String, Vec<(String, TextSize)>>;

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
fn returned(
    body: &[Stmt],
    built: &HashMap<String, Vec<(String, TextSize)>>,
    keys: &mut Vec<(String, TextSize)>,
) {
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
fn dict_literal_keys(dict: &ruff_python_ast::ExprDict) -> Vec<(String, TextSize)> {
    dict.items
        .iter()
        .filter_map(|item| {
            let key = item.key.as_ref()?;
            literal(key).map(|name| (name.to_string(), key.start()))
        })
        .collect()
}

/// The keys of the values dicts a body builds in each local name,
/// flow-insensitive: `vals = {...}`, `vals = self.helper(...)`,
/// `vals.update({...})`, `vals["key"] = ...`, `vals.setdefault("key", ...)`.
/// Nested functions and classes are not entered.
fn dict_vars(
    body: &[Stmt],
    helper_keys: Option<(&str, &Helpers)>,
) -> HashMap<String, Vec<(String, TextSize)>> {
    let mut vars: HashMap<String, Vec<(String, TextSize)>> = HashMap::new();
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
                                if let (Expr::Name(name), Some(key)) =
                                    (&*subscript.value, literal(&subscript.slice))
                                {
                                    vars.entry(name.id.as_str().to_string())
                                        .or_default()
                                        .push((key.to_string(), subscript.slice.start()));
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
                    let added: Vec<(String, TextSize)> =
                        match (method.attr.as_str(), call.arguments.args.first()) {
                            ("update", Some(Expr::Dict(dict))) => dict_literal_keys(dict),
                            ("setdefault", Some(key)) => literal(key)
                                .map(|found| vec![(found.to_string(), key.start())])
                                .unwrap_or_default(),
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
) -> Option<&'h Vec<(String, TextSize)>> {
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
    };
    let mut code = Code::bare(source, context);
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
) -> Attributes {
    let mut attributes = Attributes::new();
    for stmt in &class.body {
        let Stmt::FunctionDef(def) = stmt else {
            continue;
        };
        let assigned = {
            let context = Context {
                owner: Owner::Plain(&attributes),
                aliases,
                helpers: &NO_HELPERS,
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
    attributes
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
    dict_vars: HashMap<String, Vec<(String, TextSize)>>,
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
        Self {
            source,
            owner,
            aliases: context.aliases,
            receiver,
            vars: HashMap::new(),
            scopes: Vec::new(),
            helpers: context.helpers,
            dict_vars,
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
                        self.bind_target(target, ty.clone());
                    }
                }
                Stmt::AnnAssign(assign) => {
                    let ty = assign.value.as_deref().and_then(|value| self.ty(value));
                    self.bind_target(&assign.target, ty);
                }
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
            Expr::BinOp(binop) if binop.op == Operator::BitOr => {
                let left = self.ty(&binop.left)?;
                (self.ty(&binop.right)? == left).then_some(left)
            }
            _ => None,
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
                if attr == "_origin" {
                    return Some(Ty::Records(root, path));
                }
                if attr.starts_with('_') || NOT_FIELDS.contains(&attr) {
                    return None;
                }
                path.push(attr.to_string());
                Some(Ty::Records(root, path))
            }
            Ty::Env => ENV_RECORDS
                .iter()
                .find(|(name, _)| *name == attr)
                .map(|(_, model)| Ty::Records(CodeRoot::Model(ModelName::new(*model)), Vec::new())),
            Ty::Plain => {
                if attr == "env" {
                    return Some(Ty::Env);
                }
                match self.owner {
                    Owner::Plain(attributes) => attributes.get(attr).cloned().flatten(),
                    Owner::Model | Owner::Function => None,
                }
            }
            Ty::Framework(full) => Some(Ty::Framework(format!("{full}.{attr}"))),
        }
    }

    fn call(&self, call: &ExprCall) -> Option<Ty> {
        let Expr::Attribute(func) = &*call.func else {
            // A test `Form` reads and writes the fields of its record.
            return match &*call.func {
                Expr::Name(name) if name.id.as_str() == "Form" => {
                    self.records(call.arguments.args.first()?)
                }
                _ => None,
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
                None
            }
            Ty::Env | Ty::Plain | Ty::Framework(_) => None,
        }
    }

    fn emit(&mut self, root: CodeRoot, path: Vec<String>, how: CodeUse, at: TextSize) {
        let location = self.source.location(at);
        self.out.push((
            at,
            CodeRef {
                root,
                path,
                how,
                location,
            },
        ));
    }

    /// Visits `expr`; `chained` is true when it is part of a longer chain of
    /// fields that is reported whole.
    fn expr(&mut self, expr: &Expr, chained: bool) {
        match expr {
            Expr::Attribute(attribute) => {
                let ty = self.attribute(attribute);
                if !chained {
                    match &ty {
                        Some(Ty::Records(root, path)) if !path.is_empty() => {
                            self.emit(root.clone(), path.clone(), CodeUse::Attribute, expr.start());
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
        let Expr::Attribute(func) = &*call.func else {
            return walk_expr(self, expr);
        };
        let method = func.attr.as_str();
        let receiver = self.ty(&func.value);
        let mut handled: Vec<&Expr> = Vec::new();
        if let Some(Ty::Framework(full)) = &receiver
            && !chained
        {
            let root = CodeRoot::Framework(format!("{full}.{method}"));
            self.emit(root, Vec::new(), CodeUse::Attribute, func.start());
        }
        if let Some(Ty::Framework(full)) = &receiver
            && is_config(full)
            && method == "get"
            && let Some(key) = call.arguments.args.first().and_then(literal)
        {
            self.emit(
                CodeRoot::Config,
                vec![key.to_string()],
                CodeUse::ConfigGet,
                expr.start(),
            );
        }
        if let Some(Ty::Records(root, path)) = &receiver {
            // `records.env(...)` calls the environment, not a method.
            if !NOT_FIELDS.contains(&method) {
                let mut called = path.clone();
                called.push(method.to_string());
                self.emit(root.clone(), called, CodeUse::Call, func.attr.start());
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
                    self.emit(
                        root.clone(),
                        field_path.clone(),
                        CodeUse::Values,
                        key.start(),
                    );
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

    fn keys(&mut self, keys: &[(String, TextSize)], root: &CodeRoot, path: &[String]) {
        for (key, at) in keys {
            let mut field_path = path.to_vec();
            field_path.push(key.clone());
            self.emit(root.clone(), field_path, CodeUse::Values, *at);
        }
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
                self.emit(root.clone(), field_path, CodeUse::Domain, parts[0].start());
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
                self.emit(
                    root.clone(),
                    field_path,
                    CodeUse::FieldString,
                    string.start(),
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
            other => walk_stmt(self, other),
        }
    }

    fn visit_expr(&mut self, expr: &'e Expr) {
        self.expr(expr, false);
    }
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

/// The elements of a list or tuple literal; nothing for anything else.
fn elements(expr: &Expr) -> Vec<&Expr> {
    match expr {
        Expr::List(list) => list.elts.iter().collect(),
        Expr::Tuple(tuple) => tuple.elts.iter().collect(),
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

fn literal(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::StringLiteral(literal) => Some(literal.value.to_str()),
        _ => None,
    }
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

    use pontix_core::{CodeRef, CodeRoot, CodeUse};

    use crate::python::parse_python;

    /// Each field or model reference as `root:path how line`, for easy
    /// comparison: method calls and framework names are left to
    /// [`show_all`].
    fn show(refs: &[CodeRef]) -> Vec<String> {
        let fields: Vec<CodeRef> = refs
            .iter()
            .filter(|r| r.how != CodeUse::Call && !matches!(r.root, CodeRoot::Framework(_)))
            .cloned()
            .collect();
        show_all(&fields)
    }

    fn show_all(refs: &[CodeRef]) -> Vec<String> {
        refs.iter()
            .map(|r| {
                let root = match &r.root {
                    CodeRoot::Own => "self".to_string(),
                    CodeRoot::Model(model) => model.to_string(),
                    CodeRoot::Xmlid(xmlid) => format!("ref({xmlid})"),
                    CodeRoot::Framework(name) => name.clone(),
                    CodeRoot::Config => "config".to_string(),
                };
                let how = match r.how {
                    CodeUse::Attribute => "attr",
                    CodeUse::Values => "vals",
                    CodeUse::Domain => "domain",
                    CodeUse::FieldString => "string",
                    CodeUse::Call => "call",
                    CodeUse::Import => "import",
                    CodeUse::ConfigItem => "item",
                    CodeUse::ConfigGet => "get",
                    CodeUse::ConfigSet => "set",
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
                "res.users:company_id attr 10",
                "ref(base.main_company):partner_id attr 11",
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
                "res.partner: attr 12",
                "res.partner:_where_calc call 12",
                "odoo.tools.misc.format_date: attr 13",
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
                "config:without_demo get 4",
                "config:root_path item 7",
                "config:language get 8",
                "config:my_own_key set 9",
            ]
        );
    }
}
