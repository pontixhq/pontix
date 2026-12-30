//! Symbols extracted from Odoo source code, exactly as written: models,
//! fields and methods. Version-specific Odoo rules live in [`crate::resolve`].

use crate::code::{CodeRef, Records};
use crate::field_type::FieldType;
use std::fmt;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A position in a source file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Location {
    /// Path of the file, relative to the addons folder it was read from.
    /// Shared: a file has thousands of locations.
    pub file: Arc<Path>,
    /// Line number, starting at 1.
    pub line: NonZeroU32,
}

impl Location {
    /// Creates a location from a file path and a line number.
    pub fn new(file: impl Into<PathBuf>, line: NonZeroU32) -> Self {
        Self {
            file: Arc::from(file.into()),
            line,
        }
    }
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file.display(), self.line)
    }
}

/// Technical name of an Odoo model, for example `sale.order.line`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModelName(String);

impl ModelName {
    /// Creates a model name.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// Returns the name as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModelName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Name of a field on a model, for example `product_uom_id`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FieldName(String);

impl FieldName {
    /// Creates a field name.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// Returns the name as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for FieldName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A value as the source writes it: not given, a literal Pontix reads, or
/// something it cannot know without running the code, such as
/// `store=STORE_FIELDS` or `selection="_selection_target_model"`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Written<T> {
    /// Not given, so Odoo's default applies.
    #[default]
    Absent,
    /// Given as a literal.
    Value(T),
    /// Given, but not as a literal Pontix can read.
    Unreadable,
}

impl<T> Written<T> {
    /// Whether the source gives the value at all, readable or not.
    pub fn is_given(&self) -> bool {
        !matches!(self, Self::Absent)
    }
}

/// The field arguments that decide whether and how the field's values are
/// stored, and how it is searched, as one declaration writes them. A redefinition only writes the
/// arguments it changes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FieldAttrs {
    /// `store=`.
    pub store: Written<bool>,
    /// `compute=`, as the method name when written as a string or a name.
    pub compute: Written<String>,
    /// `related=`, the dotted path.
    pub related: Written<String>,
    /// `attachment=`, for `Binary` and `Image` fields.
    pub attachment: Written<bool>,
    /// The keys of `selection=` (or the first positional argument of a
    /// `Selection` field) when written as a list of pairs.
    pub selection: Written<Vec<String>>,
    /// The keys `selection_add=` adds, in order.
    pub selection_add: Written<Vec<String>>,
    /// `search=`, the method that implements searching on the field.
    pub search: Written<String>,
}

/// The class from `odoo.models` a model class derives from, which decides
/// whether the model gets a table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ModelBase {
    /// `models.Model`: a table.
    Model,
    /// `models.TransientModel`: a table whose rows Odoo cleans up.
    Transient,
    /// `models.AbstractModel` or `models.BaseModel`: no table of its own.
    Abstract,
    /// A base defined in another file, which Pontix does not follow.
    #[default]
    Unknown,
}

/// A field declared on a model, for example `partner_id = fields.Many2one("res.partner")`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDef {
    /// Field name.
    pub name: FieldName,
    /// Field type as written after `fields.`, for example `Many2one`.
    pub field_type: FieldType,
    /// Target model of a relational field (`Many2one`, `One2many`, `Many2many`).
    /// `None` when the declaration does not name one, for example a
    /// redefinition `fields.Many2one(ondelete="cascade")` that keeps the
    /// comodel of the field it overrides.
    pub comodel: Option<ModelName>,
    /// The arguments that decide how it is stored.
    pub attrs: FieldAttrs,
    /// The keyword arguments it is declared with, by name, each where it
    /// is written: Odoo ignores, with a warning, those its field class does
    /// not know.
    pub params: Vec<(String, Location)>,
    /// Where the field is declared.
    pub location: Location,
}

/// An `odoo.api` decorator that names field paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApiDecorator {
    /// `@api.depends(...)`: the fields a computed value depends on.
    Depends,
    /// `@api.onchange(...)`: the fields whose change in a form runs it.
    Onchange,
    /// `@api.constrains(...)`: the fields whose change runs the check.
    Constrains,
}

/// The field paths one `@api` decorator names, such as
/// `@api.depends("order_id.partner_id", "amount")`. Only string literals
/// are kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldPaths {
    /// Which decorator.
    pub decorator: ApiDecorator,
    /// The dotted paths, in order.
    pub paths: Vec<String>,
    /// Where the decorator is.
    pub location: Location,
}

/// A method defined on a model class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodDef {
    /// Method name.
    pub name: String,
    /// Parameter names in declaration order, without the receiver (`self` or
    /// `cls`); `*args` and `**kwargs` keep their stars.
    pub params: Vec<String>,
    /// True when the method body calls `super()`.
    pub calls_super: bool,
    /// Names it passes by keyword where it calls itself on `super()`:
    /// `super().write(vals=vals)` in `write` gives `vals`.
    pub super_keywords: Vec<String>,
    /// The methods it calls by name with keywords, and those keywords:
    /// `moves._action_confirm(create_proc=False)` gives
    /// `("_action_confirm", "create_proc")`.
    pub keyword_calls: Vec<(String, String)>,
    /// Field paths its `@api.depends`, `@api.onchange` and `@api.constrains`
    /// decorators name.
    pub field_paths: Vec<FieldPaths>,
    /// The fields and models its body uses, where their model is certain.
    pub code_refs: Vec<CodeRef>,
    /// The string literals its first parameter is compared with (`==`,
    /// `!=`, `in`, `not in`), with where: what a search method expects as
    /// its `operator`.
    pub first_param_compared: Vec<(String, Location)>,
    /// Whether its body returns `NotImplemented` or raises
    /// `NotImplementedError` or a `UserError` (`ValidationError`,
    /// `AccessError`, `MissingError`): how a search method tells the ORM it
    /// does not handle an operator, so that the ORM tries another form.
    pub signals_unsupported: bool,
    /// For a `create` under `@api.model`: where its body first uses its
    /// argument as one dictionary (`vals.get(...)`, `vals["name"]`), which
    /// fails on the list later versions pass it. Also where it hands it to a
    /// method of the same class that does.
    pub single_vals: Option<Location>,
    /// For a `create` under `@api.model`: what it reads of the records
    /// `super().create(vals)` gives it, as attribute paths
    /// (`record.partner_id.name`), with where. Later versions may give it
    /// several records at once.
    pub created_reads: Vec<(Vec<String>, Location)>,
    /// The records every `return` of the method gives, when they are of one
    /// kind and certain; [`CodeRoot::Own`] stands for the records the method
    /// is called on. `return`, `return None` and `return False` do not
    /// count; any other value Pontix cannot type makes it unknown.
    ///
    /// [`CodeRoot::Own`]: crate::CodeRoot::Own
    pub returns: Option<Records>,
    /// The keys of the values dict it returns: a dict literal, or a name it
    /// fills. Keys it only gets elsewhere, such as from `super()`, are not
    /// among them.
    pub values: Vec<String>,
    /// What the method does, as a fingerprint of its decorators, parameter
    /// names and defaults, and body. Formatting, comments, the docstring and
    /// type annotations do not count. Two definitions with the same
    /// fingerprint run the same code of their own. Only comparable within
    /// one run of Pontix: it is never stored.
    pub fingerprint: u64,
    /// Where the method is defined.
    pub location: Location,
}

/// How `_inherit` is written in a class body. The string form and the list
/// form are kept apart because Odoo 19 treats them differently when `_name`
/// is missing (see [`crate::resolve::model_name`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Inherit {
    /// No `_inherit` attribute.
    #[default]
    Absent,
    /// `_inherit = "sale.order"`.
    Single(ModelName),
    /// `_inherit = ["mail.thread", "mail.activity.mixin"]`, even with one item.
    List(Vec<ModelName>),
}

impl Inherit {
    /// Parent model names in declaration order.
    pub fn parents(&self) -> &[ModelName] {
        match self {
            Self::Absent => &[],
            Self::Single(parent) => std::slice::from_ref(parent),
            Self::List(parents) => parents,
        }
    }
}

/// One `_inherits` entry: the parent model and the `Many2one` field that links
/// to it, for example `{"res.partner": "partner_id"}` on `res.users`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delegation {
    /// The model whose fields are delegated.
    pub parent: ModelName,
    /// The `Many2one` field pointing to the parent record.
    pub field: FieldName,
}

/// A model class as written in Python.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelDef {
    /// Python class name.
    pub class_name: String,
    /// Value of `_name`, when the class sets it.
    pub name: Option<ModelName>,
    /// Value of `_inherit`, as written.
    pub inherit: Inherit,
    /// Entries of `_inherits` (delegation inheritance), in declaration order.
    pub inherits: Vec<Delegation>,
    /// The `odoo.models` class it derives from.
    pub base: ModelBase,
    /// Value of `_auto`, which turns the table off (`False`) for a model
    /// that would otherwise have one, such as an SQL view report.
    pub auto: Written<bool>,
    /// Whether the class sets `_table_query`, as an attribute or a property:
    /// the model reads its rows from a query and has no table.
    pub table_query: bool,
    /// Where the class sets `_sql_constraints`, which Odoo 19 no longer
    /// reads.
    pub sql_constraints: Option<Location>,
    /// Private attributes the class body sets (`_order = ...`,
    /// `_table_query = ...`), each where it is first set.
    pub attributes: Vec<(String, Location)>,
    /// Fields declared in the class body, in declaration order.
    pub fields: Vec<FieldDef>,
    /// Methods defined in the class body, in declaration order.
    pub methods: Vec<MethodDef>,
    /// Where the class is defined.
    pub location: Location,
}

impl ModelDef {
    /// Parent models listed in `_inherit`, in declaration order.
    pub fn parents(&self) -> &[ModelName] {
        self.inherit.parents()
    }

    /// Finds a field declared in this class by name. When the class body
    /// declares the same name more than once, the last declaration wins, as in Python.
    pub fn field(&self, name: &str) -> Option<&FieldDef> {
        self.fields
            .iter()
            .rev()
            .find(|field| field.name.as_str() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(number: u32) -> NonZeroU32 {
        NonZeroU32::new(number).expect("test line numbers start at 1")
    }

    fn char_field(name: &str, at_line: u32) -> FieldDef {
        FieldDef {
            name: FieldName::new(name),
            field_type: FieldType::Char,
            comodel: None,
            attrs: FieldAttrs::default(),
            params: Vec::new(),
            location: Location::new("models/test.py", line(at_line)),
        }
    }

    #[test]
    fn location_displays_as_file_and_line() {
        let location = Location::new("models/sale_order.py", line(42));
        assert_eq!(location.to_string(), "models/sale_order.py:42");
    }

    #[test]
    fn parents_of_every_inherit_form() {
        assert!(Inherit::Absent.parents().is_empty());
        let single = Inherit::Single(ModelName::new("sale.order"));
        assert_eq!(single.parents(), &[ModelName::new("sale.order")]);
        let list = Inherit::List(vec![
            ModelName::new("mail.thread"),
            ModelName::new("mail.activity.mixin"),
        ]);
        assert_eq!(list.parents().len(), 2);
    }

    #[test]
    fn field_lookup_returns_last_declaration() {
        let class = ModelDef {
            class_name: "SaleOrderLine".to_string(),
            name: None,
            inherit: Inherit::Single(ModelName::new("sale.order.line")),
            inherits: vec![],
            base: ModelBase::Model,
            auto: Written::Absent,
            table_query: false,
            sql_constraints: None,
            attributes: Vec::new(),
            fields: vec![
                char_field("customer_ref", 8),
                char_field("customer_ref", 12),
            ],
            methods: vec![],
            location: Location::new("models/test.py", line(5)),
        };
        let found_at = class
            .field("customer_ref")
            .map(|field| field.location.line.get());
        assert_eq!(found_at, Some(12));
        assert!(class.field("tax_id").is_none());
    }
}
