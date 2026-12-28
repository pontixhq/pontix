//! Method definitions in a model class body.

use std::hash::{Hash, Hasher};

use pontix_core::ApiDecorator;
use ruff_python_ast::comparable::{ComparableExpr, ComparableStmt};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{BoolOp, CmpOp, Expr, Stmt, StmtClassDef, StmtFunctionDef};
use ruff_text_size::{Ranged, TextSize};

/// Parameter names in declaration order, without the receiver (`self` or
/// `cls`). `*args` and `**kwargs` keep their stars. A `@staticmethod` has no
/// receiver, so all of its parameters are kept.
pub(super) fn params(def: &StmtFunctionDef) -> Vec<String> {
    let parameters = &def.parameters;
    let receiver = usize::from(!is_staticmethod(def));
    let positional = parameters
        .posonlyargs
        .iter()
        .chain(&parameters.args)
        .skip(receiver)
        .map(|parameter| parameter.parameter.name.as_str().to_string());
    let vararg = parameters
        .vararg
        .iter()
        .map(|parameter| format!("*{}", parameter.name.as_str()));
    let keyword_only = parameters
        .kwonlyargs
        .iter()
        .map(|parameter| parameter.parameter.name.as_str().to_string());
    let kwarg = parameters
        .kwarg
        .iter()
        .map(|parameter| format!("**{}", parameter.name.as_str()));
    positional
        .chain(vararg)
        .chain(keyword_only)
        .chain(kwarg)
        .collect()
}

/// The string literals the first parameter after the receiver is compared
/// with, with where each comparison is: `operator == '='`,
/// `operator not in ('in', 'not in')`. Only `==`, `!=`, `in` and `not in`
/// count, against a literal or a tuple, list or set of literals. A substring
/// test, `'not' in operator`, counts as a comparison with the forms `'in'`
/// and `'not in'` it tells apart.
pub(super) fn first_param_compared(def: &StmtFunctionDef) -> Vec<(String, TextSize)> {
    let Some(name) = params(def)
        .into_iter()
        .next()
        .filter(|name| !name.starts_with('*'))
    else {
        return Vec::new();
    };
    let mut finder = Compared {
        name,
        found: Vec::new(),
    };
    for stmt in &def.body {
        finder.visit_stmt(stmt);
    }
    finder.found
}

struct Compared {
    name: String,
    found: Vec<(String, TextSize)>,
}

impl Compared {
    fn is_param(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Name(name) if name.id.as_str() == self.name)
    }
}

impl<'a> Visitor<'a> for Compared {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        // A nested function has parameters of its own.
        if !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Compare(compare) = expr {
            for (index, op) in compare.ops.iter().enumerate() {
                let (left, right) = (&compare.operands[index], &compare.operands[index + 1]);
                if matches!(op, CmpOp::In | CmpOp::NotIn)
                    && self.is_param(right)
                    && let Expr::StringLiteral(part) = left
                {
                    let part = part.value.to_str();
                    for form in ["in", "not in"] {
                        if form.contains(part) {
                            self.found.push((form.to_string(), compare.range.start()));
                        }
                    }
                    continue;
                }
                let other = match op {
                    CmpOp::Eq | CmpOp::NotEq if self.is_param(left) => right,
                    CmpOp::Eq | CmpOp::NotEq if self.is_param(right) => left,
                    CmpOp::In | CmpOp::NotIn if self.is_param(left) => right,
                    _ => continue,
                };
                let items: &[Expr] = match other {
                    Expr::Tuple(tuple) => &tuple.elts,
                    Expr::List(list) => &list.elts,
                    Expr::Set(set) => &set.elts,
                    single => std::slice::from_ref(single),
                };
                for item in items {
                    if let Expr::StringLiteral(literal) = item {
                        self.found
                            .push((literal.value.to_str().to_string(), compare.range.start()));
                    }
                }
            }
        }
        walk_expr(self, expr);
    }
}

/// Whether the body returns `NotImplemented` or raises `NotImplementedError`
/// or a `UserError` or one of its subclasses in `odoo.exceptions`, outside
/// nested functions.
pub(super) fn signals_unsupported(def: &StmtFunctionDef) -> bool {
    let mut finder = Unsupported { found: false };
    for stmt in &def.body {
        finder.visit_stmt(stmt);
    }
    finder.found
}

/// Exceptions the ORM catches when a search method gives up on an operator.
const SOFT_EXCEPTIONS: [&str; 5] = [
    "NotImplementedError",
    "UserError",
    "ValidationError",
    "AccessError",
    "MissingError",
];

struct Unsupported {
    found: bool,
}

impl<'a> Visitor<'a> for Unsupported {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => return,
            Stmt::Return(ret) => {
                if matches!(ret.value.as_deref(), Some(Expr::Name(name)) if name.id.as_str() == "NotImplemented")
                {
                    self.found = true;
                }
            }
            Stmt::Raise(raise) => {
                let raised = match raise.exc.as_deref() {
                    Some(Expr::Call(call)) => &*call.func,
                    Some(other) => other,
                    None => return walk_stmt(self, stmt),
                };
                let name = match raised {
                    Expr::Name(name) => Some(name.id.as_str()),
                    Expr::Attribute(attribute) => Some(attribute.attr.as_str()),
                    _ => None,
                };
                if name.is_some_and(|name| SOFT_EXCEPTIONS.contains(&name)) {
                    self.found = true;
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }
}

/// The field paths of each `@api.depends`, `@api.onchange` and
/// `@api.constrains` decorator, with where the decorator starts. Arguments
/// that are not string literals, such as `*FIELDS` or a lambda, are left out.
pub(super) fn field_paths(def: &StmtFunctionDef) -> Vec<(ApiDecorator, Vec<String>, TextSize)> {
    def.decorator_list
        .iter()
        .filter_map(|decorator| {
            let Expr::Call(call) = &decorator.expression else {
                return None;
            };
            let kind = match api_name(&call.func)? {
                "depends" => ApiDecorator::Depends,
                "onchange" => ApiDecorator::Onchange,
                "constrains" => ApiDecorator::Constrains,
                _ => return None,
            };
            let paths = call
                .arguments
                .args
                .iter()
                .filter_map(|argument| match argument {
                    Expr::StringLiteral(literal) => Some(literal.value.to_str().to_string()),
                    _ => None,
                })
                .collect();
            Some((kind, paths, decorator.start()))
        })
        .collect()
}

/// The name a decorator takes from `odoo.api`: `model` for `@api.model` and
/// `@odoo.api.model`.
fn api_name(expr: &Expr) -> Option<&str> {
    let Expr::Attribute(attribute) = expr else {
        return None;
    };
    let from_api = match &*attribute.value {
        Expr::Name(module) => module.id.as_str() == "api",
        Expr::Attribute(module) => module.attr.as_str() == "api",
        _ => false,
    };
    from_api.then_some(attribute.attr.as_str())
}

/// What a `create` under `@api.model` does as if it made one record.
#[derive(Default)]
pub(super) struct SingleCreate {
    /// Where it first uses its argument as one dictionary, or hands it to a
    /// method of its class that does.
    pub(super) vals: Option<TextSize>,
    /// The attribute paths it reads of what `super().create(vals)` returns.
    pub(super) reads: Vec<(Vec<String>, TextSize)>,
}

/// Reads what a `create` under `@api.model` of `class` does as if it made
/// one record. Nothing when it only hands its argument on, which works with
/// a list too, or tests how many it got.
pub(super) fn single_create(def: &StmtFunctionDef, class: &StmtClassDef) -> SingleCreate {
    if def.name.as_str() != "create"
        || !def
            .decorator_list
            .iter()
            .any(|decorator| api_name(&decorator.expression) == Some("model"))
    {
        return SingleCreate::default();
    }
    let Some(name) = params(def).into_iter().next() else {
        return SingleCreate::default();
    };
    let mut finder = SingleVals::new(name, Some(class));
    finder.visit_body(&def.body);
    if finder.tested {
        return SingleCreate::default();
    }
    SingleCreate {
        vals: finder.found,
        reads: finder.reads,
    }
}

/// Methods a dictionary has and a list does not.
const DICT_METHODS: [&str; 7] = [
    "get",
    "items",
    "keys",
    "popitem",
    "setdefault",
    "update",
    "values",
];

struct SingleVals<'c> {
    name: String,
    /// The class whose methods the argument is followed into, one step far.
    class: Option<&'c StmtClassDef>,
    /// The name was given another value: later uses say nothing.
    rebound: bool,
    /// The method tests the argument's type, or how many there are: it may
    /// handle both.
    tested: bool,
    found: Option<TextSize>,
    /// The name that holds what `super().create(vals)` returned.
    created: Option<String>,
    reads: Vec<(Vec<String>, TextSize)>,
}

impl<'c> SingleVals<'c> {
    fn new(name: String, class: Option<&'c StmtClassDef>) -> Self {
        Self {
            name,
            class,
            rebound: false,
            tested: false,
            found: None,
            created: None,
            reads: Vec::new(),
        }
    }

    fn is_created(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Name(name) if self.created.as_deref() == Some(name.id.as_str()))
    }

    /// `super().create(vals)`
    fn creates(&self, value: &Expr) -> bool {
        let Expr::Call(call) = value else {
            return false;
        };
        let Expr::Attribute(create) = &*call.func else {
            return false;
        };
        create.attr.as_str() == "create"
            && matches!(&*create.value, Expr::Call(receiver)
                if matches!(&*receiver.func, Expr::Name(name) if name.id.as_str() == "super"))
            && call
                .arguments
                .args
                .first()
                .is_some_and(|arg| self.is_param(arg))
            && !self.rebound
    }

    /// `self._check(vals)`, where the class's `_check` uses that argument as
    /// one dictionary.
    fn hands_to_dict_user(&self, expr: &Expr) -> bool {
        let (Some(class), Expr::Call(call)) = (self.class, expr) else {
            return false;
        };
        let Expr::Attribute(called) = &*call.func else {
            return false;
        };
        if !matches!(&*called.value, Expr::Name(name) if name.id.as_str() == "self") {
            return false;
        }
        let Some(def) = class.body.iter().rev().find_map(|stmt| match stmt {
            Stmt::FunctionDef(def) if def.name.as_str() == called.attr.as_str() => Some(def),
            _ => None,
        }) else {
            return false;
        };
        let arguments = &call.arguments;
        let name = match arguments.args.iter().position(|arg| self.is_param(arg)) {
            Some(index) => params(def).into_iter().nth(index),
            None => (arguments.keywords.iter())
                .find(|keyword| self.is_param(&keyword.value))
                .and_then(|keyword| Some(keyword.arg.as_ref()?.as_str().to_string())),
        };
        let Some(name) = name else {
            return false;
        };
        let mut finder = SingleVals::new(name, None);
        finder.visit_body(&def.body);
        finder.found.is_some() && !finder.tested
    }

    /// The names from what was created to the end of an attribute path:
    /// `record.partner_id.name` gives `["partner_id", "name"]`.
    fn path_of_created(&self, expr: &Expr) -> Option<Vec<String>> {
        let mut path = Vec::new();
        let mut expr = expr;
        while let Expr::Attribute(attribute) = expr {
            path.push(attribute.attr.as_str().to_string());
            expr = &attribute.value;
        }
        path.reverse();
        (!path.is_empty() && self.is_created(expr)).then_some(path)
    }
    fn is_param(&self, expr: &Expr) -> bool {
        matches!(expr, Expr::Name(name) if name.id.as_str() == self.name)
    }

    /// `vals.copy()` or `vals or {}`: still what was passed.
    fn keeps_param(&self, value: &Expr) -> bool {
        match value {
            Expr::Call(call) => matches!(
                &*call.func,
                Expr::Attribute(attribute)
                    if attribute.attr.as_str() == "copy" && self.is_param(&attribute.value)
            ),
            Expr::BoolOp(or) => or.op == BoolOp::Or && self.is_param(&or.values[0]),
            _ => false,
        }
    }

    fn uses_as_dict(&self, expr: &Expr) -> bool {
        match expr {
            Expr::Subscript(subscript) => {
                self.is_param(&subscript.value) && subscript.slice.is_string_literal_expr()
            }
            Expr::Compare(compare) => compare.ops.iter().enumerate().any(|(index, op)| {
                matches!(op, CmpOp::In | CmpOp::NotIn)
                    && self.is_param(&compare.operands[index + 1])
            }),
            // `{**vals}`
            Expr::Dict(dict) => dict
                .items
                .iter()
                .any(|item| item.key.is_none() && self.is_param(&item.value)),
            Expr::Call(call) => {
                let arguments = &call.arguments;
                // `f(**vals)`
                arguments
                    .keywords
                    .iter()
                    .any(|keyword| keyword.arg.is_none() && self.is_param(&keyword.value))
                    || match &*call.func {
                        Expr::Name(name) => {
                            name.id.as_str() == "dict"
                                && arguments.args.first().is_some_and(|arg| self.is_param(arg))
                        }
                        Expr::Attribute(attribute) => {
                            let method = attribute.attr.as_str();
                            self.is_param(&attribute.value)
                                && (DICT_METHODS.contains(&method)
                                    || method == "pop"
                                        && arguments
                                            .args
                                            .first()
                                            .is_some_and(Expr::is_string_literal_expr))
                        }
                        _ => false,
                    }
            }
            _ => false,
        }
    }
}

impl<'a> Visitor<'a> for SingleVals<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            // A nested function runs later, with parameters of its own.
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => {}
            Stmt::Assign(assign)
                if self.keeps_param(&assign.value)
                    && assign.targets.iter().all(|target| self.is_param(target)) => {}
            Stmt::Assign(assign) if self.creates(&assign.value) => {
                walk_stmt(self, stmt);
                if let [Expr::Name(name)] = &assign.targets[..] {
                    self.created = Some(name.id.as_str().to_string());
                }
            }
            _ => walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Lambda(_) => return,
            Expr::Name(name) if !name.ctx.is_load() => {
                self.rebound |= self.is_param(expr);
                if self.is_created(expr) {
                    self.created = None;
                }
            }
            Expr::Call(call)
                if matches!(&*call.func, Expr::Name(name) if matches!(name.id.as_str(), "isinstance" | "type"))
                    && (call.arguments.args.first()).is_some_and(|arg| self.is_param(arg))
                    || matches!(&*call.func, Expr::Name(name) if name.id.as_str() == "len")
                        && (call.arguments.args.first())
                            .is_some_and(|arg| self.is_created(arg)) =>
            {
                self.tested = true;
            }
            Expr::Attribute(attribute) => {
                // Writing to several records at once works.
                let read = if attribute.ctx.is_load() {
                    expr
                } else {
                    &attribute.value
                };
                if let Some(path) = self.path_of_created(read) {
                    self.reads.push((path, expr.start()));
                    return;
                }
            }
            _ if self.found.is_none()
                && !self.rebound
                && (self.uses_as_dict(expr) || self.hands_to_dict_user(expr)) =>
            {
                self.found = Some(expr.start());
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

/// True when the method body calls `super()` or `super(Class, self)`.
/// Functions and classes nested in the body are not counted: their `super()`
/// belongs to them, not to the method.
pub(super) fn calls_super(def: &StmtFunctionDef) -> bool {
    let mut finder = SuperFinder { found: false };
    finder.visit_body(&def.body);
    finder.found
}

/// The names `def` passes by keyword where it calls itself on `super()`,
/// in order of appearance. Nested functions and classes are skipped.
pub(super) fn super_keywords(def: &StmtFunctionDef) -> Vec<String> {
    let mut finder = SuperKeywords {
        method: def.name.as_str(),
        found: Vec::new(),
    };
    finder.visit_body(&def.body);
    finder.found
}

/// The methods `def` calls through an attribute with keywords, each with a
/// keyword, in order of appearance: `x._confirm(merge=False)` gives
/// `("_confirm", "merge")`.
pub(super) fn keyword_calls(def: &StmtFunctionDef) -> Vec<(String, String)> {
    let mut finder = KeywordCalls { found: Vec::new() };
    finder.visit_body(&def.body);
    finder.found
}

/// A fingerprint of what the method does: its decorators, parameter names
/// with their default values, and body. Positions, formatting and comments
/// are not in the syntax tree; the docstring and type annotations are
/// skipped because they do not change behavior.
pub(super) fn fingerprint(def: &StmtFunctionDef) -> u64 {
    let mut hasher = Fnv1a::default();
    def.is_async.hash(&mut hasher);
    for decorator in &def.decorator_list {
        ComparableExpr::from(decorator).hash(&mut hasher);
    }
    let parameters = &def.parameters;
    for parameter in parameters
        .posonlyargs
        .iter()
        .chain(&parameters.args)
        .chain(&parameters.kwonlyargs)
    {
        parameter.parameter.name.as_str().hash(&mut hasher);
        parameter
            .default()
            .map(ComparableExpr::from)
            .hash(&mut hasher);
    }
    // Where each kind of parameter ends, so `a, *b` and `a, b` differ.
    parameters.posonlyargs.len().hash(&mut hasher);
    parameters.args.len().hash(&mut hasher);
    parameters
        .vararg
        .as_ref()
        .map(|parameter| parameter.name.as_str())
        .hash(&mut hasher);
    parameters
        .kwarg
        .as_ref()
        .map(|parameter| parameter.name.as_str())
        .hash(&mut hasher);
    let body = match def.body.split_first() {
        Some((Stmt::Expr(first), rest)) if matches!(*first.value, Expr::StringLiteral(_)) => rest,
        _ => &def.body[..],
    };
    for stmt in body {
        ComparableStmt::from(stmt).hash(&mut hasher);
    }
    hasher.finish()
}

/// FNV-1a, 64 bits: a small hash with a fixed algorithm, unlike the
/// standard library's default hasher, which may change between releases.
struct Fnv1a(u64);

impl Default for Fnv1a {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl Hasher for Fnv1a {
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 ^= u64::from(*byte);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

pub(super) fn is_staticmethod(def: &StmtFunctionDef) -> bool {
    def.decorator_list
        .iter()
        .any(|decorator| match &decorator.expression {
            Expr::Name(name) => name.id.as_str() == "staticmethod",
            _ => false,
        })
}

struct SuperFinder {
    found: bool,
}

impl<'a> Visitor<'a> for SuperFinder {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if self.found || matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            return;
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if self.found {
            return;
        }
        if let Expr::Call(call) = expr
            && matches!(&*call.func, Expr::Name(name) if name.id.as_str() == "super")
        {
            self.found = true;
            return;
        }
        walk_expr(self, expr);
    }
}

struct KeywordCalls {
    found: Vec<(String, String)>,
}

impl<'a> Visitor<'a> for KeywordCalls {
    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr
            && let Expr::Attribute(attribute) = &*call.func
        {
            for keyword in &call.arguments.keywords {
                if let Some(arg) = &keyword.arg {
                    let found = (attribute.attr.to_string(), arg.to_string());
                    if !self.found.contains(&found) {
                        self.found.push(found);
                    }
                }
            }
        }
        walk_expr(self, expr);
    }
}

struct SuperKeywords<'m> {
    method: &'m str,
    found: Vec<String>,
}

impl<'a> Visitor<'a> for SuperKeywords<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        if !matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            walk_stmt(self, stmt);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        if let Expr::Call(call) = expr
            && let Expr::Attribute(attribute) = &*call.func
            && attribute.attr.as_str() == self.method
            && matches!(
                &*attribute.value,
                Expr::Call(inner) if matches!(&*inner.func, Expr::Name(name) if name.id.as_str() == "super")
            )
        {
            for keyword in &call.arguments.keywords {
                if let Some(arg) = &keyword.arg
                    && !self.found.iter().any(|found| found == arg.as_str())
                {
                    self.found.push(arg.as_str().to_string());
                }
            }
        }
        walk_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruff_python_parser::parse_module;

    fn class(body: &[&str]) -> StmtClassDef {
        let source = format!("class Order:\n    pass\n{}", body.join("\n"));
        let parsed = parse_module(&source).expect("test source must be valid Python");
        match parsed.into_syntax().body.into_iter().next() {
            Some(Stmt::ClassDef(class)) => class,
            other => panic!("expected a class, got {other:?}"),
        }
    }

    fn method(lines: &[&str]) -> StmtFunctionDef {
        let parsed = parse_module(&lines.join("\n")).expect("test source must be valid Python");
        match parsed.into_syntax().body.into_iter().next() {
            Some(Stmt::FunctionDef(def)) => def,
            other => panic!("expected a function, got {other:?}"),
        }
    }

    #[test]
    fn methods_called_with_keywords_are_read() {
        let def = method(&[
            "def _split(self):",
            "    moves._action_confirm(merge=False, create_proc=False)",
            "    self.write({'a': 1})",
            "    other._action_confirm(merge=True)",
        ]);
        assert_eq!(
            keyword_calls(&def),
            [
                ("_action_confirm".to_string(), "merge".to_string()),
                ("_action_confirm".to_string(), "create_proc".to_string()),
            ]
        );
    }

    #[test]
    fn keywords_passed_to_super_of_the_same_method_are_read() {
        let def = method(&[
            "def _get_info(self, combination=False, parent_combination=False):",
            "    res = super()._get_info(combination=combination, parent_combination=parent_combination)",
            "    other = super()._other(skipped=True)",
            "    def nested(self):",
            "        return super()._get_info(nested=1)",
            "    return super(Product, self)._get_info(combination=combination)",
        ]);
        assert_eq!(super_keywords(&def), ["combination", "parent_combination"]);
    }

    #[test]
    fn telling_the_orm_an_operator_is_unsupported_is_seen() {
        let unsupported = |body: &str| {
            signals_unsupported(&method(&["def _search_x(self, operator, value):", body]))
        };
        assert!(unsupported("    return NotImplemented"));
        assert!(unsupported("    raise NotImplementedError('only =')"));
        assert!(unsupported("    raise exceptions.UserError(_('no'))"));
        assert!(unsupported(
            "    if operator != '=':\n        raise ValidationError('x')"
        ));
        assert!(!unsupported(
            "    raise ValueError('Unsupported search operator')"
        ));
        assert!(!unsupported(
            "    def inner():\n        return NotImplemented\n    return []"
        ));
    }

    #[test]
    fn a_create_that_uses_its_argument_as_one_dictionary_is_seen() {
        let line = |decorator: &str, body: &[&str]| {
            let mut lines = vec![decorator, "def create(self, vals):"];
            lines.extend(body);
            let source = lines.join("\n");
            let at = single_create(&method(&lines), &class(&[])).vals?;
            Some(source[..at.to_usize()].lines().count() - 2)
        };
        for body in [
            "    vals['name'] = 'x'",
            "    vals.setdefault('name', 'x')",
            "    vals.pop('name')",
            "    if 'name' not in vals: pass",
            "    return any(name in vals for name in NAMES)",
            "    self._check(**vals)",
            "    vals = dict(vals, name='x')",
            "    vals = {**vals, 'name': 'x'}",
            "    return [value for value in vals.values()]",
        ] {
            assert_eq!(line("@api.model", &[body]), Some(1), "{body}");
        }
        // A copy, or a default for an empty argument, is still the argument.
        assert_eq!(
            line(
                "@odoo.api.model",
                &[
                    "    vals = vals.copy()",
                    "    vals = vals or {}",
                    "    return vals.get('x')",
                ]
            ),
            Some(3)
        );
        for body in [
            // Only handed on: a list works too.
            &["    return super().create(vals)"][..],
            &["    for values in vals:", "        values['name'] = 'x'"],
            &["    return vals[0], vals.pop(), len(vals)"],
            // Handles both, or is something else by then.
            &[
                "    if isinstance(vals, dict):",
                "        vals = [vals]",
                "    vals['name']",
            ],
            &["    vals = self._prepare(vals)", "    vals['name']"],
            &["    for vals in vals:", "        vals['name']"],
            &["    return [vals['name'] for vals in vals]"],
            &["    def later(vals):", "        return vals['name']"],
        ] {
            assert_eq!(line("@api.model", body), None, "{body:?}");
        }
        // Under another decorator, or none, both versions pass the same.
        for decorator in ["@api.model_create_multi", "@other.model", "# none"] {
            assert_eq!(line(decorator, &["    vals['name']"]), None);
        }
        let other = method(&["@api.model", "def make(self, vals):", "    vals['name']"]);
        assert_eq!(single_create(&other, &class(&[])).vals, None);
    }

    #[test]
    fn a_create_that_hands_its_argument_to_a_method_that_needs_one_dictionary_is_seen() {
        let seen = |call: &str, helper: &[&str]| {
            let create = method(&["@api.model", "def create(self, vals):", call]);
            single_create(&create, &class(helper)).vals.is_some()
        };
        let check = [
            "    def _check(self, kind, vals):",
            "        if 'name' in vals: pass",
        ];
        assert!(seen("    self._check('new', vals)", &check));
        assert!(seen("    self._check('new', vals=vals)", &check));
        assert!(seen("    vals = self._check('new', vals)", &check));
        // Another argument, another object's method, or one that takes both.
        assert!(!seen("    self._check(vals, {})", &check));
        assert!(!seen("    self.env['x']._check('new', vals)", &check));
        assert!(!seen("    self._other('new', vals)", &check));
        assert!(!seen(
            "    self._check(vals)",
            &[
                "    def _check(self, vals):",
                "        if isinstance(vals, dict): vals = [vals]",
                "        return vals['name']",
            ]
        ));
    }

    #[test]
    fn what_a_create_reads_of_the_records_it_made_is_listed() {
        let reads = |body: &[&str]| {
            let mut lines = vec!["@api.model", "def create(self, vals):"];
            lines.extend(body);
            let reads = single_create(&method(&lines), &class(&[])).reads;
            let paths: Vec<String> = reads.iter().map(|(path, _)| path.join(".")).collect();
            paths.join(" ")
        };
        let made = "    res = super().create(vals)";
        assert_eq!(
            reads(&[
                "    res = super(Order, self).create(vals)",
                "    if res.state == 'new': res.partner_id.count = res.partner_id.id",
                "    res.name = 'x'",
            ]),
            "state partner_id.id partner_id"
        );
        // One record each, or by then something else.
        for body in [
            &[made, "    for rec in res:", "        rec.name"][..],
            &[made, "    for res in res:", "        res.name"],
            &[made, "    if len(res) == 1: res.name"],
            &[made, "    res[0].name"],
            &[made, "    res = self.browse(1)", "    res.name"],
            &["    res = super().create({'name': 'x'})", "    res.name"],
            &["    res = self.env['x'].create(vals)", "    res.name"],
            &[
                "    for vals in vals:",
                "        res = super().create(vals)",
                "        res.name",
            ],
        ] {
            assert_eq!(reads(body), "", "{body:?}");
        }
    }

    #[test]
    fn first_parameter_comparisons_are_read() {
        let def = method(&[
            "def _search_x(self, operator, value):",
            "    if operator == '=' and value:",
            "        return []",
            "    if '!=' == operator or operator in ('<>', 'not in'):",
            "        return []",
            "    if operator not in ['in']:",
            "        return NotImplemented",
            "    if value == 'ignored' or other == '=':",
            "        return []",
            "    if 'not' in operator or 'like' in operator:",
            "        return []",
            "    def nested(operator):",
            "        return operator == 'like'",
        ]);
        let found: Vec<String> = first_param_compared(&def)
            .into_iter()
            .map(|(literal, _)| literal)
            .collect();
        assert_eq!(found, ["=", "!=", "<>", "not in", "in", "not in"]);
        assert!(first_param_compared(&method(&["def f(self):", "    return 1"])).is_empty());
    }

    #[test]
    fn reads_field_paths_from_api_decorators() {
        let def = method(&[
            "@api.depends('order_id.partner_id', 'amount', *EXTRA)",
            "@api.onchange('partner_id')",
            "@odoo.api.constrains('date_start', 'date_end')",
            "@api.depends_context('company')",
            "@other.depends('ignored')",
            "def _compute(self): pass",
        ]);
        let found: Vec<(ApiDecorator, Vec<String>)> = field_paths(&def)
            .into_iter()
            .map(|(kind, paths, _)| (kind, paths))
            .collect();
        let strings = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        assert_eq!(
            found,
            [
                (
                    ApiDecorator::Depends,
                    strings(&["order_id.partner_id", "amount"])
                ),
                (ApiDecorator::Onchange, strings(&["partner_id"])),
                (
                    ApiDecorator::Constrains,
                    strings(&["date_start", "date_end"])
                ),
            ]
        );
    }

    #[test]
    fn params_skip_the_receiver_and_keep_stars() {
        let def = method(&["def write(self, vals, /, *args, check=True, **kwargs): pass"]);
        assert_eq!(params(&def), ["vals", "*args", "check", "**kwargs"]);
    }

    #[test]
    fn classmethod_skips_cls_and_staticmethod_keeps_everything() {
        let class_method = method(&["@classmethod", "def _build(cls, env): pass"]);
        assert_eq!(params(&class_method), ["env"]);
        let static_method = method(&["@staticmethod", "def _clean(value, strict): pass"]);
        assert_eq!(params(&static_method), ["value", "strict"]);
    }

    #[test]
    fn finds_both_forms_of_super() {
        let bare = method(&[
            "def create(self, vals_list):",
            "    return super().create(vals_list)",
        ]);
        assert!(calls_super(&bare));
        let explicit = method(&[
            "def write(self, vals):",
            "    res = super(SaleOrder, self).write(vals)",
            "    return res",
        ]);
        assert!(calls_super(&explicit));
    }

    #[test]
    fn finds_super_inside_control_flow() {
        let def = method(&[
            "def unlink(self):",
            "    for record in self:",
            "        if record.state == 'draft':",
            "            return super().unlink()",
        ]);
        assert!(calls_super(&def));
    }

    #[test]
    fn ignores_super_in_nested_functions_and_missing_super() {
        let nested = method(&[
            "def _compute(self):",
            "    def helper():",
            "        return super().thing()",
            "    return helper",
        ]);
        assert!(!calls_super(&nested));
        let plain = method(&[
            "def name_get(self):",
            "    return [(r.id, r.name) for r in self]",
        ]);
        assert!(!calls_super(&plain));
    }

    fn fingerprint_of(lines: &[&str]) -> u64 {
        fingerprint(&method(lines))
    }

    #[test]
    fn fingerprint_ignores_what_does_not_change_behavior() {
        let plain = fingerprint_of(&[
            "@api.depends('order_line')",
            "def _compute_total(self):",
            "    for order in self:",
            "        order.total = sum(order.order_line.mapped('price'))",
        ]);
        let reformatted = fingerprint_of(&[
            "@api.depends(\"order_line\")",
            "def _compute_total(self) -> None:",
            "    \"\"\"Sum the lines.\"\"\"",
            "    # one pass over the orders",
            "    for order in self:",
            "        order.total = sum(",
            "            order.order_line.mapped(\"price\")",
            "        )",
        ]);
        assert_eq!(plain, reformatted);
    }

    #[test]
    fn fingerprint_changes_with_body_decorators_and_defaults() {
        let base = fingerprint_of(&[
            "@api.model",
            "def run(self, check=True):",
            "    return check",
        ]);
        for changed in [
            fingerprint_of(&[
                "@api.model",
                "def run(self, check=True):",
                "    return not check",
            ]),
            fingerprint_of(&["def run(self, check=True):", "    return check"]),
            fingerprint_of(&[
                "@api.model",
                "def run(self, check=False):",
                "    return check",
            ]),
            fingerprint_of(&["@api.model", "def run(self, *check):", "    return check"]),
        ] {
            assert_ne!(base, changed);
        }
    }
}
