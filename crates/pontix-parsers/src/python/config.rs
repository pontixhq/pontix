//! The keys of the server configuration, `odoo.tools.config`, as
//! `odoo/tools/config.py` declares them.
//!
//! Odoo builds the configuration from its command-line options and a few
//! options only the configuration file sets, so a key is declared by any
//! of: the `dest=` of an option, the long name of an option without one
//! (`--log-handler` gives `log_handler`, as `optparse` does), a key of a
//! dict literal assigned to the options, or a literal key stored in them.
//! A key a configuration file adds on its own is never declared: Pontix
//! only reports keys one version declares and the other does not.
//!
//! Each key also gets the kind of value it holds, when the file makes it
//! certain: from the option's `type=` (`comma` and the other list types
//! give a list, no type gives text) and from every value Odoo stores for it
//! (`",".join(...)` is text, `dict.fromkeys(...)` a dict). A stored value
//! Pontix cannot tell leaves the kind unknown, unless an option's list type
//! already converts it.

use std::collections::HashMap;

use pontix_core::{ConfigKind, Location};
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{BoolOp, Expr, ExprCall, ExprContext, Operator, Stmt};
use ruff_text_size::{Ranged, TextSize};

use crate::source::SourceFile;

/// The attributes of `configmanager` that hold its options, in 18.0
/// (`options`) and since 19.0 (the maps behind its `ChainMap`).
const OPTION_MAPS: [&str; 6] = [
    "options",
    "_default_options",
    "_file_options",
    "_env_options",
    "_cli_options",
    "_runtime_options",
];

/// The option types since 19.0 that turn a value into a list.
const LIST_TYPES: [&str; 4] = [
    "comma",
    "addons_path",
    "upgrade_path",
    "pre_upgrade_scripts",
];

/// A key of the server configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigKey {
    /// The key, such as `db_name`.
    pub name: String,
    /// What it holds, when certain.
    pub kind: Option<ConfigKind>,
    /// Where the file first declares it.
    pub location: Location,
}

/// Each key the file declares, with where it first does, in source order.
pub(super) fn config_keys(source: &SourceFile<'_>, body: &[Stmt]) -> Vec<ConfigKey> {
    let constants = body
        .iter()
        .filter_map(|stmt| match stmt {
            Stmt::Assign(assign) => match assign.targets.as_slice() {
                [Expr::Name(name)] => Some((name.id.as_str(), &*assign.value)),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let mut keys = Keys {
        source,
        constants,
        found: Vec::new(),
    };
    keys.visit_body(body);
    keys.found
        .into_iter()
        .map(|found| ConfigKey {
            kind: found.kind(),
            name: found.name,
            location: found.location,
        })
        .collect()
}

/// What the file says about one key.
struct Found {
    name: String,
    location: Location,
    /// The kind the first option for it gives.
    option: Option<ConfigKind>,
    /// Whether that option's type converts the value to a list.
    converted: bool,
    /// Each value stored for it.
    stored: Vec<Value>,
}

impl Found {
    fn kind(&self) -> Option<ConfigKind> {
        let mut known = None;
        let mut unknown = false;
        for value in &self.stored {
            match value {
                Value::Unset => {}
                Value::Unknown => unknown = true,
                Value::Kind(kind) => match known {
                    None => known = Some(*kind),
                    Some(seen) if seen != *kind => return None,
                    Some(_) => {}
                },
            }
        }
        match (known, unknown) {
            (Some(kind), false) => Some(kind),
            (None, false) => self.option,
            // A list type converts what Odoo stores: trusted unless a
            // stored value says otherwise.
            (known, true)
                if self.converted && known.is_none_or(|kind| Some(kind) == self.option) =>
            {
                self.option
            }
            _ => None,
        }
    }
}

/// A value stored for a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    Kind(ConfigKind),
    /// `False` or `None`: the key has no value yet.
    Unset,
    Unknown,
}

struct Keys<'a, 's> {
    source: &'a SourceFile<'s>,
    /// Module-level names and their values, such as
    /// `DEFAULT_SERVER_WIDE_MODULES = ['base', 'web']`.
    constants: HashMap<&'a str, &'a Expr>,
    found: Vec<Found>,
}

impl Keys<'_, '_> {
    fn entry(&mut self, key: &str, at: TextSize) -> Option<&mut Found> {
        if key.is_empty() {
            return None;
        }
        let index = match self.found.iter().position(|found| found.name == key) {
            Some(index) => index,
            None => {
                self.found.push(Found {
                    name: key.to_string(),
                    location: self.source.location(at),
                    option: None,
                    converted: false,
                    stored: Vec::new(),
                });
                self.found.len() - 1
            }
        };
        self.found.get_mut(index)
    }

    fn option(&mut self, call: &ExprCall) {
        let key = if let Some(dest) = call.arguments.find_keyword("dest") {
            literal(&dest.value).map(|key| (key.to_string(), dest.start()))
        } else {
            let Expr::Attribute(func) = &*call.func else {
                return;
            };
            if func.attr.as_str() != "add_option" {
                return;
            }
            call.arguments.args.iter().find_map(|arg| {
                literal(arg)?
                    .strip_prefix("--")
                    .map(|name| (name.replace('-', "_"), arg.start()))
            })
        };
        let Some((key, at)) = key else {
            return;
        };
        let keyword = |name: &str| {
            call.arguments
                .find_keyword(name)
                .and_then(|keyword| literal(&keyword.value))
        };
        let (option_type, action) = (keyword("type"), keyword("action"));
        let converted = option_type.is_some_and(|ty| LIST_TYPES.contains(&ty));
        let kind = match (option_type, action) {
            _ if converted => Some(ConfigKind::List),
            (Some("int" | "float"), _) => Some(ConfigKind::Number),
            (Some("bool"), _) | (_, Some("store_true" | "store_false")) => Some(ConfigKind::Bool),
            (_, Some("append" | "append_const")) => Some(ConfigKind::List),
            (None | Some("string" | "path" | "choice"), _) => Some(ConfigKind::Text),
            _ => None,
        };
        if let Some(found) = self.entry(&key, at)
            && found.option.is_none()
            && !found.converted
        {
            found.option = kind;
            found.converted = converted;
        }
    }

    fn store(&mut self, key: &str, at: TextSize, value: &Expr) {
        let value = self.value(value, 0);
        if let Some(found) = self.entry(key, at) {
            found.stored.push(value);
        }
    }

    /// What a value is, as far as its own form says.
    fn value(&self, expr: &Expr, depth: usize) -> Value {
        if depth > 8 {
            return Value::Unknown;
        }
        let kind = |kind| Value::Kind(kind);
        match expr {
            Expr::NoneLiteral(_) => Value::Unset,
            Expr::BooleanLiteral(literal) if !literal.value => Value::Unset,
            Expr::BooleanLiteral(_) => kind(ConfigKind::Bool),
            Expr::NumberLiteral(_) => kind(ConfigKind::Number),
            Expr::StringLiteral(_) | Expr::FString(_) => kind(ConfigKind::Text),
            Expr::List(_) | Expr::ListComp(_) => kind(ConfigKind::List),
            Expr::Dict(_) | Expr::DictComp(_) => kind(ConfigKind::Dict),
            Expr::Call(call) => match &*call.func {
                Expr::Attribute(func) => match (func.attr.as_str(), &*func.value) {
                    ("join", Expr::StringLiteral(_)) => kind(ConfigKind::Text),
                    ("split", _) => kind(ConfigKind::List),
                    ("fromkeys", Expr::Name(name)) if name.id.as_str() == "dict" => {
                        kind(ConfigKind::Dict)
                    }
                    _ => Value::Unknown,
                },
                Expr::Name(name) => match name.id.as_str() {
                    "dict" => kind(ConfigKind::Dict),
                    "list" | "sorted" => kind(ConfigKind::List),
                    "str" => kind(ConfigKind::Text),
                    _ => Value::Unknown,
                },
                _ => Value::Unknown,
            },
            // `[mod] + modules`, `"a" + b`: a list or a text part decides.
            Expr::BinOp(binop) if binop.op == Operator::Add => {
                let parts = [
                    self.value(&binop.left, depth + 1),
                    self.value(&binop.right, depth + 1),
                ];
                [ConfigKind::List, ConfigKind::Text]
                    .into_iter()
                    .find(|wanted| parts.contains(&Value::Kind(*wanted)))
                    .map_or(Value::Unknown, Value::Kind)
            }
            Expr::If(if_exp) => {
                let body = self.value(&if_exp.body, depth + 1);
                match (body, self.value(&if_exp.orelse, depth + 1)) {
                    (Value::Kind(a), Value::Kind(b)) if a == b => body,
                    _ => Value::Unknown,
                }
            }
            // `opt.init and dict.fromkeys(...) or {}`: the parts Pontix can
            // tell must agree; the condition parts tell nothing.
            Expr::BoolOp(boolop) if matches!(boolop.op, BoolOp::And | BoolOp::Or) => {
                let mut found = None;
                for value in &boolop.values {
                    if let Value::Kind(kind) = self.value(value, depth + 1) {
                        match found {
                            None => found = Some(kind),
                            Some(seen) if seen != kind => return Value::Unknown,
                            Some(_) => {}
                        }
                    }
                }
                found.map_or(Value::Unknown, Value::Kind)
            }
            Expr::Name(name) => self
                .constants
                .get(name.id.as_str())
                .map_or(Value::Unknown, |value| self.value(value, depth + 1)),
            _ => Value::Unknown,
        }
    }
}

impl<'e> Visitor<'e> for Keys<'_, '_> {
    fn visit_stmt(&mut self, stmt: &'e Stmt) {
        if let Stmt::Assign(assign) = stmt {
            for target in &assign.targets {
                if is_option_map(target)
                    && let Expr::Dict(dict) = &*assign.value
                {
                    for item in &dict.items {
                        if let Some(key) = item.key.as_ref().and_then(literal) {
                            self.store(key, item.start(), &item.value);
                        }
                    }
                }
                if let Expr::Subscript(subscript) = target
                    && is_option_map(&subscript.value)
                    && let Some(key) = literal(&subscript.slice)
                {
                    self.store(key, target.start(), &assign.value);
                }
            }
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'e Expr) {
        match expr {
            Expr::Call(call) => self.option(call),
            // Stored some other way too, such as a loop target: declared.
            // An assignment's value was read by `visit_stmt`.
            Expr::Subscript(subscript)
                if subscript.ctx == ExprContext::Store && is_option_map(&subscript.value) =>
            {
                if let Some(key) = literal(&subscript.slice) {
                    self.entry(key, expr.start());
                }
            }
            _ => {}
        }
        walk_expr(self, expr);
    }
}

/// `self.options` and the other maps of [`OPTION_MAPS`].
fn is_option_map(expr: &Expr) -> bool {
    matches!(expr, Expr::Attribute(attribute) if OPTION_MAPS.contains(&attribute.attr.as_str()))
}

fn literal(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::StringLiteral(literal) => Some(literal.value.to_str()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::python::framework::parse_framework;

    fn keys(lines: &[&str]) -> Vec<String> {
        let file = parse_framework(
            Path::new("odoo/tools/config.py"),
            &lines.join("\n"),
            "odoo.tools.config",
            false,
        );
        file.config_keys.into_iter().map(|key| key.name).collect()
    }

    #[test]
    fn options_file_only_options_and_stored_keys_are_declared() {
        let found = keys(&[
            "class configmanager:",
            "    def __init__(self):",
            "        self.options = {'admin_passwd': 'admin', 'root_path': None}",
            "        self._default_options = {}",
            "    def _build_cli(self):",
            "        group.add_option('-d', '--database', dest='db_name', my_default=False)",
            "        group.add_option('--log-handler', action='append', default=[])",
            "        group.add_option(PosixOnlyOption('--workers', dest='workers'))",
            "        parser.add_option(FileOnlyOption(dest='csv_internal_sep'))",
            "        group.add_option('--without-demo', dest='with_demo')",
            "    def _parse_config(self):",
            "        self.options['demo'] = {}",
            "        self._default_options['data_dir'] = '/var/lib/odoo'",
            "        self.options['db_name'] = 'again'",
            "        value = self.options['read_only']",
            "        other['not_options'] = 1",
        ]);
        assert_eq!(
            found,
            [
                "admin_passwd",
                "root_path",
                "db_name",
                "log_handler",
                "workers",
                "csv_internal_sep",
                "with_demo",
                "demo",
                "data_dir",
            ]
        );
    }

    #[test]
    fn other_framework_files_declare_no_keys() {
        let file = parse_framework(
            Path::new("odoo/tools/misc.py"),
            "parser.add_option('--x', dest='x')",
            "odoo.tools.misc",
            false,
        );
        assert!(file.config_keys.is_empty());
    }

    fn kinds(lines: &[&str]) -> Vec<(String, Option<pontix_core::ConfigKind>)> {
        let file = parse_framework(
            Path::new("odoo/tools/config.py"),
            &lines.join("\n"),
            "odoo.tools.config",
            false,
        );
        file.config_keys
            .into_iter()
            .map(|key| (key.name, key.kind))
            .collect()
    }

    #[test]
    fn each_key_holds_what_its_option_and_every_stored_value_say() {
        use pontix_core::ConfigKind::{Bool, Dict, List, Number, Text};

        let found = kinds(&[
            "DEFAULT_SERVER_WIDE_MODULES = ['base', 'web']",
            "class configmanager:",
            "    def _build_cli(self):",
            "        group.add_option('-d', '--database', dest='db_name', type='comma')",
            "        group.add_option('--addons-path', dest='addons_path', type='addons_path')",
            "        group.add_option('--load', dest='server_wide_modules')",
            "        group.add_option('-i', '--init', dest='init')",
            "        group.add_option('--workers', dest='workers', type='int')",
            "        group.add_option('--test-enable', dest='test_enable', action='store_true')",
            "        group.add_option('--logfile', dest='logfile')",
            "        group.add_option('--dev', dest='dev_mode', type='string')",
            "        group.add_option('--pidfile', dest='pidfile')",
            "    def _parse_config(self, opt):",
            "        self._cli_options['addons_path'] = addons_path",
            "        self.options['server_wide_modules'] = ','.join(modules)",
            "        self.options['init'] = opt.init and dict.fromkeys(opt.init.split(','), 1) or {}",
            "        self.options['logfile'] = False",
            "        self.options['dev_mode'] = dev_split + (['qweb'] if 'all' in dev_split else [])",
            "        self.options['pidfile'] = some_path(opt)",
            "        self._runtime_options['load'] = DEFAULT_SERVER_WIDE_MODULES",
        ]);
        assert_eq!(
            found,
            [
                ("db_name".to_string(), Some(List)),
                // Stored from a local name, but its list type converts it.
                ("addons_path".to_string(), Some(List)),
                ("server_wide_modules".to_string(), Some(Text)),
                ("init".to_string(), Some(Dict)),
                ("workers".to_string(), Some(Number)),
                ("test_enable".to_string(), Some(Bool)),
                // `False` only marks it unset.
                ("logfile".to_string(), Some(Text)),
                ("dev_mode".to_string(), Some(List)),
                // A stored value Pontix cannot tell.
                ("pidfile".to_string(), None),
                ("load".to_string(), Some(List)),
            ]
        );
    }
}
