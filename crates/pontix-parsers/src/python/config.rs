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

use pontix_core::Location;
use ruff_python_ast::visitor::{Visitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, ExprCall, ExprContext, Stmt};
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

/// Each key the file declares, with where it first does, in source order.
pub(super) fn config_keys(source: &SourceFile<'_>, body: &[Stmt]) -> Vec<(String, Location)> {
    let mut keys = Keys {
        source,
        found: Vec::new(),
    };
    keys.visit_body(body);
    keys.found
}

struct Keys<'a, 's> {
    source: &'a SourceFile<'s>,
    found: Vec<(String, Location)>,
}

impl Keys<'_, '_> {
    fn add(&mut self, key: &str, at: TextSize) {
        if !key.is_empty() && !self.found.iter().any(|(known, _)| known == key) {
            self.found.push((key.to_string(), self.source.location(at)));
        }
    }

    fn option(&mut self, call: &ExprCall) {
        if let Some(dest) = call.arguments.find_keyword("dest") {
            if let Some(key) = literal(&dest.value) {
                self.add(key, dest.start());
            }
            return;
        }
        let Expr::Attribute(func) = &*call.func else {
            return;
        };
        if func.attr.as_str() != "add_option" {
            return;
        }
        let long = call.arguments.args.iter().find_map(|arg| {
            literal(arg)?
                .strip_prefix("--")
                .map(|name| (name, arg.start()))
        });
        if let Some((name, at)) = long {
            self.add(&name.replace('-', "_"), at);
        }
    }
}

impl<'e> Visitor<'e> for Keys<'_, '_> {
    fn visit_stmt(&mut self, stmt: &'e Stmt) {
        if let Stmt::Assign(assign) = stmt
            && assign.targets.iter().any(is_option_map)
            && let Expr::Dict(dict) = &*assign.value
        {
            for item in &dict.items {
                if let Some(key) = item.key.as_ref().and_then(literal) {
                    self.add(key, item.start());
                }
            }
        }
        walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'e Expr) {
        match expr {
            Expr::Call(call) => self.option(call),
            Expr::Subscript(subscript)
                if subscript.ctx == ExprContext::Store && is_option_map(&subscript.value) =>
            {
                if let Some(key) = literal(&subscript.slice) {
                    self.add(key, expr.start());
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
        file.config_keys.into_iter().map(|(key, _)| key).collect()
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
}
