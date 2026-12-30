//! The names of a method that hold values it is given: the first parameter
//! of `create` and `write`, and what `super()` returns to an override, such
//! as `vals = super()._get_stock_move_values(...)`.

use std::collections::{HashMap, HashSet};

use pontix_core::CodeRoot;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_parameter, walk_stmt};
use ruff_python_ast::{BoolOp, CmpOp, Expr, Parameter, Stmt, StmtFunctionDef};

use super::code::literal;
use super::method::params;

/// The values a method is given.
#[derive(Default)]
pub(super) struct Given {
    /// The names that only ever hold them, with whose values they are.
    pub(super) names: HashMap<String, CodeRoot>,
    /// The keys it tests or reads with a default before it relies on them:
    /// `"name" in vals`, `vals.get("name")`.
    pub(super) tested: HashSet<String>,
}

/// Where a name gets its value.
enum Bound<'a> {
    /// Another name's values, one of them, or a copy.
    From(&'a str),
    /// `super()` of the same method.
    Super,
    /// Anything else.
    Other,
}

pub(super) fn given(def: &StmtFunctionDef) -> Given {
    let method = def.name.as_str();
    let mut bindings = Bindings {
        method,
        bound: Vec::new(),
        tested: Vec::new(),
    };
    bindings.visit_body(&def.body);
    let mut names = HashMap::new();
    if matches!(method, "create" | "write") {
        // What `super()` returns to these is records, or a boolean.
        names.extend(
            params(def)
                .into_iter()
                .next()
                .map(|name| (name, CodeRoot::Own)),
        );
    } else {
        for (name, bound) in &bindings.bound {
            if matches!(bound, Bound::Super) {
                names.insert(name.clone(), CodeRoot::Prepared(method.to_string()));
            }
        }
    }
    // A name takes the values of one that holds them, then of that one.
    loop {
        let before = names.len();
        for (name, bound) in &bindings.bound {
            if let Bound::From(from) = bound
                && let Some(root) = names.get(*from).cloned()
            {
                names.entry(name.clone()).or_insert(root);
            }
        }
        if names.len() == before {
            break;
        }
    }
    // One other value and what the name holds is no longer certain.
    loop {
        let doubtful: Vec<String> = bindings
            .bound
            .iter()
            .filter(|(name, bound)| {
                names.contains_key(name)
                    && match bound {
                        Bound::From(from) => !names.contains_key(*from),
                        Bound::Super => matches!(method, "create" | "write"),
                        Bound::Other => true,
                    }
            })
            .map(|(name, _)| name.clone())
            .collect();
        if doubtful.is_empty() {
            break;
        }
        names.retain(|name, _| !doubtful.contains(name));
    }
    let tested = bindings
        .tested
        .into_iter()
        .filter(|(name, _)| names.contains_key(*name))
        .map(|(_, key)| key.to_string())
        .collect();
    Given { names, tested }
}

/// Every binding of a name in a method, nested functions included, and the
/// keys tested on each name.
struct Bindings<'a> {
    method: &'a str,
    bound: Vec<(String, Bound<'a>)>,
    tested: Vec<(&'a str, &'a str)>,
}

impl<'a> Bindings<'a> {
    fn bind(&mut self, target: &'a Expr, bound: Bound<'a>) {
        match target {
            Expr::Name(name) => self.bound.push((name.id.as_str().to_string(), bound)),
            Expr::Tuple(tuple) => self.bind_other(&tuple.elts),
            Expr::List(list) => self.bind_other(&list.elts),
            Expr::Starred(starred) => self.bind(&starred.value, Bound::Other),
            // `vals["x"] = 1` changes what the name holds, not the name.
            _ => {}
        }
    }

    fn bind_other(&mut self, targets: &'a [Expr]) {
        for target in targets {
            self.bind(target, Bound::Other);
        }
    }

    /// What a name assigned `value` holds.
    fn value(&self, value: &'a Expr) -> Bound<'a> {
        match value {
            Expr::Name(name) => Bound::From(name.id.as_str()),
            // `vals or {}`
            Expr::BoolOp(or) if or.op == BoolOp::Or => self.value(&or.values[0]),
            Expr::Call(call) => match &*call.func {
                // `dict(vals)`, `list(vals_list)`
                Expr::Name(name) if matches!(name.id.as_str(), "dict" | "list") => {
                    match call.arguments.args.first() {
                        Some(first) => self.value(first),
                        None => Bound::Other,
                    }
                }
                Expr::Attribute(func) => match &*func.value {
                    // `vals.copy()`
                    Expr::Name(name) if func.attr.as_str() == "copy" => {
                        Bound::From(name.id.as_str())
                    }
                    Expr::Call(receiver)
                        if func.attr.as_str() == self.method
                            && matches!(&*receiver.func, Expr::Name(name) if name.id.as_str() == "super") =>
                    {
                        Bound::Super
                    }
                    _ => Bound::Other,
                },
                _ => Bound::Other,
            },
            _ => Bound::Other,
        }
    }

    /// `for target in iter`: one of what `iter` holds.
    fn bind_loop(&mut self, target: &'a Expr, iter: &'a Expr) {
        if let (Expr::Tuple(targets), Expr::Call(call)) = (target, iter)
            && let Expr::Name(func) = &*call.func
        {
            let arguments = &call.arguments.args;
            match (func.id.as_str(), &*targets.elts) {
                ("enumerate", [index, item]) => {
                    self.bind(index, Bound::Other);
                    let bound = arguments.first().map(|first| self.value(first));
                    return self.bind(item, bound.unwrap_or(Bound::Other));
                }
                ("zip", items) if items.len() == arguments.len() => {
                    for (item, argument) in items.iter().zip(arguments) {
                        let bound = self.value(argument);
                        self.bind(item, bound);
                    }
                    return;
                }
                _ => {}
            }
        }
        let bound = self.value(iter);
        self.bind(target, bound);
    }
}

impl<'a> Visitor<'a> for Bindings<'a> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::Assign(assign) => {
                for target in &assign.targets {
                    let bound = self.value(&assign.value);
                    self.bind(target, bound);
                }
            }
            Stmt::AnnAssign(assign) => {
                if let Some(value) = &assign.value {
                    let bound = self.value(value);
                    self.bind(&assign.target, bound);
                }
            }
            Stmt::AugAssign(assign) => self.bind(&assign.target, Bound::Other),
            Stmt::For(for_stmt) => self.bind_loop(&for_stmt.target, &for_stmt.iter),
            Stmt::With(with) => {
                for target in with
                    .items
                    .iter()
                    .filter_map(|item| item.optional_vars.as_deref())
                {
                    self.bind(target, Bound::Other);
                }
            }
            _ => {}
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::Named(named) => {
                let bound = self.value(&named.value);
                self.bind(&named.target, bound);
            }
            Expr::Compare(compare) => {
                for (index, op) in compare.ops.iter().enumerate() {
                    if let (CmpOp::In | CmpOp::NotIn, Some(key), Expr::Name(name)) = (
                        op,
                        literal(&compare.operands[index]),
                        &compare.operands[index + 1],
                    ) {
                        self.tested.push((name.id.as_str(), key));
                    }
                }
            }
            Expr::Call(call) => {
                if let Expr::Attribute(func) = &*call.func
                    && func.attr.as_str() == "get"
                    && let Expr::Name(name) = &*func.value
                    && let Some(key) = call.arguments.args.first().and_then(literal)
                {
                    self.tested.push((name.id.as_str(), key));
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }

    fn visit_comprehension(&mut self, comprehension: &'a ruff_python_ast::Comprehension) {
        self.bind_loop(&comprehension.target, &comprehension.iter);
        ruff_python_ast::visitor::walk_comprehension(self, comprehension);
    }

    /// A parameter of a nested function or lambda.
    fn visit_parameter(&mut self, parameter: &'a Parameter) {
        self.bound
            .push((parameter.name.as_str().to_string(), Bound::Other));
        walk_parameter(self, parameter);
    }
}
