//! What Odoo data files declare, exactly as written: records with their
//! external ids, view architectures, and references to other records by
//! external id (`ref=`, `ref('...')`, `groups=`, `env.ref('...')`).

use crate::arch::Element;
use crate::symbol::{FieldName, Location, ModelName};

/// What one XML data file listed in a manifest declares. For modules whose
/// code is not read, only what other modules can use is kept: `models`,
/// `refs`, `keys` and the fields of records and views are empty.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DataFile {
    /// `<record>`, `<template>` and `<menuitem>` elements, in file order.
    pub records: Vec<Record>,
    /// Models named by `<function model=...>` and `<delete model=...>`.
    pub models: Vec<(ModelName, Location)>,
    /// References to records by external id, in file order.
    pub refs: Vec<XmlRef>,
    /// External ids that `ir.model.data._update_xmlids` gives records made
    /// elsewhere, such as `stock.stock_location_stock`, as written.
    pub xmlids: Vec<(String, Location)>,
    /// QWeb reports (`ir.actions.report` records): which template renders
    /// records of which model.
    pub reports: Vec<Report>,
    /// Decimal precisions (`decimal.precision` records) and their names.
    pub precisions: Vec<Precision>,
    /// The Python of server actions, scheduled actions and automations
    /// (`ir.actions.server`, `ir.cron`, `base.automation` records).
    pub server_code: Vec<ServerCode>,
    /// Field values that may be the key of a selection.
    pub keys: Vec<KeyValue>,
}

/// A value a record gives a field as plain text or a quoted `eval`, short
/// and without spaces as selection keys are: `<field
/// name="target">inline</field>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyValue {
    /// The record's external id as written, `None` when it has none.
    pub id: Option<String>,
    /// The record's model.
    pub model: ModelName,
    /// The field it sets.
    pub field: FieldName,
    /// The value.
    pub value: String,
    /// Where it is written.
    pub location: Location,
}

/// The `code` of a record that runs Python, such as a server action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCode {
    /// Its `model_id` as written: `model_sale_order` for one of this module,
    /// `sale.model_sale_order` for one of another. `None` when not given.
    pub model: Option<String>,
    /// The code as written, the indentation of the XML included.
    pub code: String,
    /// Where the code starts: the line its first line is on.
    pub location: Location,
}

/// A decimal precision a data file declares, such as `Product Price`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Precision {
    /// The record's external id as written, `None` when it has none.
    pub id: Option<String>,
    /// `<field name="name">`: what code finds it by.
    pub name: String,
    /// Where the record is.
    pub location: Location,
}

/// A QWeb report: `docs` in its template are records of `model`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The record's external id as written, `None` when it has none.
    pub id: Option<String>,
    /// `<field name="model">`.
    pub model: ModelName,
    /// `<field name="report_name">`: the template, as `module.xmlid`.
    pub template: String,
    /// Where the record is.
    pub location: Location,
}

/// A record the file creates or updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    /// The external id as written: `xmlid` for one of this module, or
    /// `module.xmlid` for one of another module. `None` when the element
    /// has no id.
    pub id: Option<String>,
    /// The model of the record: `ir.ui.view` for a `<template>`,
    /// `ir.ui.menu` for a `<menuitem>`.
    pub model: ModelName,
    /// The `<field name=...>` elements that set its values.
    pub fields: Vec<(FieldName, Location)>,
    /// The view it declares, for an `ir.ui.view` record or a `<template>`.
    /// Boxed: most records are not views, and would hold room for one.
    pub view: Option<Box<View>>,
    /// Where the element is.
    pub location: Location,
}

/// A view: its model, the view it inherits, and the fields its architecture
/// shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct View {
    /// `<field name="model">`. An inherited view often leaves it out and
    /// takes the model of the view it inherits.
    pub model: Option<ModelName>,
    /// The external id of the view it inherits, as written.
    pub inherit_id: Option<String>,
    /// The `<field>` elements of its architecture. A QWeb `<template>` has
    /// none: its fields are expressions, which Pontix does not read.
    pub fields: Vec<ArchField>,
    /// The architecture, as Odoo stores it: the root element of `<field
    /// name="arch">` (several are wrapped in `<data>`), or for a
    /// `<template>` its content in `<t t-name>`, or its specs in `<data>`
    /// when it inherits.
    pub arch: Option<Element>,
    /// `mode` is `primary`: an inheriting view that makes a view of its own
    /// rather than extending the one it inherits.
    pub primary: bool,
    /// `priority`, as written; Odoo's default is 16.
    pub priority: Option<i64>,
}

/// A `<field name=...>` element in a view architecture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchField {
    /// The field.
    pub name: FieldName,
    /// The x2many fields whose embedded views hold it, outermost first:
    /// `product_id` inside `<field name="order_line"><list>` is a field of
    /// the comodel of `order_line`. Empty for a field of the view's model.
    pub within: Vec<FieldName>,
    /// Whether it only locates a place in the inherited view
    /// (`<field name="partner_id" position="after">`).
    pub locator: bool,
    /// The attribute whose expression names it, such as `invisible` or
    /// `domain`: Odoo checks those names against the model too. `None` for
    /// a `<field>` element.
    pub attribute: Option<String>,
    /// The one plain string that expression compares it with, in an entry
    /// of its own: `state != 'done'`.
    pub compared: Option<String>,
    /// Where the element is.
    pub location: Location,
}

/// How a data file or Python code refers to a record by external id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    /// `<field ref="...">`.
    Ref,
    /// `ref('...')` in an `eval`.
    Eval,
    /// The `groups` attribute of a `<menuitem>` or `<template>`: Odoo
    /// looks each group up when it loads the file.
    Groups,
    /// A `groups` attribute inside a view: Odoo only logs a warning for a
    /// group it does not know, and hides the element from every user.
    ViewGroups,
    /// A `<menuitem>`'s `action`, or `%(...)d` in an attribute, as a
    /// button's `name`.
    Action,
    /// A `<menuitem>`'s `parent`.
    Parent,
    /// The view an `ir.ui.view` or `<template>` inherits.
    InheritId,
    /// `env.ref('...')` in Python.
    Python,
    /// `env.ref('...')` in the module's tests.
    Test,
    /// `_get_report_from_name('...')` in Python, or a report method called
    /// on a receiver not known to be a report: the external id holds the
    /// report's `report_name`, and nothing else is looked up.
    ReportName,
    /// `_get_report_from_name('...')` in the module's tests.
    TestReportName,
    /// A report rendered by reference in Python, as `_render_qweb_pdf('...')`:
    /// its `report_name`, else its external id.
    ReportRef,
    /// A report rendered by reference in the module's tests.
    TestReportRef,
}

impl RefKind {
    /// Whether the module's tests refer to the record.
    pub fn in_tests(self) -> bool {
        matches!(
            self,
            Self::Test | Self::TestReportName | Self::TestReportRef
        )
    }
}

/// A reference to a record by external id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlRef {
    /// The external id as written, with or without its module.
    pub xmlid: String,
    /// How it is referred to.
    pub kind: RefKind,
    /// Where.
    pub location: Location,
}
