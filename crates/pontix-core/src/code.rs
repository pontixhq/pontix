//! What Python code does with records: the fields it reads and writes and
//! the models it opens, wherever the model is certain.
//!
//! Python is not typed, so a reference is only kept when its model follows
//! from the code itself: `self` in a model's method, `env["model"]` with a
//! literal name, or `env.ref("module.xmlid")`, and fields reached from them.
//! Everything else is left out, never guessed.
//!
//! Framework names are kept the same way: only through an import of an
//! `odoo` module that the file itself makes.

use crate::symbol::{FieldName, Location, ModelName};

/// Where a reference starts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CodeRoot {
    /// `self` in a method of the model class the reference is in.
    Own,
    /// `env["model"]`, with the model name written as a literal.
    Model(ModelName),
    /// The comodel of the field, from the `domain=` of its definition.
    Comodel(Box<(ModelName, FieldName)>),
    /// `env.ref("module.xmlid")`: the record with that external id.
    Xmlid(String),
    /// The values the method of this name prepares, in an override of it
    /// that gets them from `super()`: `_get_stock_move_values`. The model
    /// they are for is the one that has a field for each of their keys.
    Prepared(String),
    /// A name of the Odoo framework, written in full, such as
    /// `odoo.tools.ormcache_context`. Its path is always empty.
    Framework(String),
    /// `odoo.tools.config`, the server configuration. The path holds the
    /// one key, written as a literal.
    Config,
    /// What a method returns, called on records: `product._select_seller()`.
    /// Its model is known once the method is found on the records' model,
    /// and every definition of it returns records of one model.
    Returned(Box<Returned>),
    /// What a function of the Odoo framework returns, called by its full
    /// name: `new_test_user(env, ...)` is `odoo.tests.new_test_user`. Its
    /// model is known once the framework tells what the function returns.
    Called(String),
}

/// What a key of the server configuration holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigKind {
    /// A string, such as `"db1"` or `"base,web"`.
    Text,
    /// A list, such as `["db1"]`.
    List,
    /// A dict, such as the modules to install.
    Dict,
    /// An integer or a float.
    Number,
    /// `True` or `False`.
    Bool,
}

impl ConfigKind {
    /// How a person names it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::List => "a list",
            Self::Dict => "a dict",
            Self::Number => "a number",
            Self::Bool => "a boolean",
        }
    }
}

/// Records reached from a root through fields.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Records {
    /// Where they start.
    pub root: CodeRoot,
    /// The fields followed from the root.
    pub path: Vec<String>,
}

/// A method called on records, for what it returns.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Returned {
    /// The records the method is called on.
    pub records: Records,
    /// The method.
    pub method: String,
}

/// How the code uses the last field of a reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CodeUse {
    /// Reads or assigns an attribute, as in `order.partner_id.name`.
    Attribute,
    /// A key of the values passed to `create`, `write`, `new`, `update`,
    /// `copy` or `Command.create`.
    Values,
    /// A key read from values the method is given, in a way that allows for
    /// its absence: `vals.get("name")`, `"name" in vals`.
    ValuesRead,
    /// A key taken from values the method is given that it never tests for:
    /// `vals["name"]`, a `KeyError` when it is not there.
    ValuesItem,
    /// Writes a plain string to a field, as a value of `create`/`write` or
    /// by assignment. The path ends with that string: `["state", "done"]`.
    KeySet,
    /// Compares a field with one plain string only, in code or in a domain:
    /// `order.state == "done"`. The path ends with that string.
    KeyCompared,
    /// The field path of a domain condition, as in
    /// `search([("partner_id.name", "=", x)])`.
    Domain,
    /// A field path passed as a string, as in `mapped("line_ids.price")`.
    FieldString,
    /// Calls the last name of the path as a method of the records, as in
    /// `self.read_group(...)`.
    Call,
    /// Imports a framework name: `from odoo.tools import ormcache_context`.
    Import,
    /// Reads a configuration key as an item, `config["key"]`: a `KeyError`
    /// when the key is not there.
    ConfigItem,
    /// Reads a configuration key with `config.get("key", default)`: the
    /// default when the key is not there.
    ConfigGet,
    /// Sets a configuration key, `config["key"] = value`.
    ConfigSet,
    /// [`CodeUse::ConfigItem`] whose value is only tested:
    /// `"x" in config["key"]`, `if config["key"]:`.
    ConfigItemTested,
    /// [`CodeUse::ConfigGet`] whose value is only tested.
    ConfigGetTested,
    /// A method the web client calls through the ORM service:
    /// `orm.call("res.partner", "method")`. With an empty path, the model
    /// any ORM call names.
    OrmCall,
    /// A field the web client reads through the ORM service:
    /// `orm.searchRead(model, domain, ["name"])`.
    OrmRead,
    /// A field the web client writes through the ORM service:
    /// `orm.write(model, ids, { name })`.
    OrmValues,
    /// A field in a domain the web client sends through the ORM service.
    OrmDomain,
    /// A field written the bytes `base64.b64encode()` returns, as a value
    /// of `create`/`write` or by assignment. Also reported as
    /// [`CodeUse::Values`] or [`CodeUse::Attribute`].
    Base64Bytes,
    /// A field read and passed to `base64.b64decode()`.
    Base64Decoded,
    /// `@http.route(type='json')`: the root is `odoo.http.route`.
    JsonRoute,
}

/// A chain of fields Python code goes through, from a root whose model is
/// certain.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CodeRef {
    /// Where the chain starts.
    pub root: CodeRoot,
    /// The field names, in order. Empty when the code only opens the model,
    /// as in `env["res.partner"].search([])`.
    pub path: Vec<String>,
    /// How the last field is used.
    pub how: CodeUse,
    /// Where it is written.
    pub location: Location,
    /// The first field of `path` written here. The ones before come from a
    /// name bound earlier (`line = picking.move_ids` before `line.name`) and
    /// are reported where it is bound.
    pub written_from: usize,
}
