//! Finds what custom Odoo modules rely on in core, and what of it the upgrade
//! breaks or changes.
//!
//! The modules being upgraded are installed on both versions, still as
//! written for the source version. What they declare is checked against
//! each version as a whole: the models they inherit and point fields at,
//! the field paths of `related=` and `@api` decorators, the core fields they
//! redeclare, the core methods they override, and their dependencies. A
//! reference that works in the source version and fails in the target one
//! is broken by the upgrade; one that already fails in the source version is
//! reported as broken before it, so the upgrade is never blamed for it.
//!
//! Every issue carries where the custom module refers to core and where core
//! declared it in each version. Pontix reads code only: an issue is a risk
//! with its evidence, and no issue never means safe.
#![forbid(unsafe_code)]

mod check;
mod data;
mod findings;
mod manifest;
mod path;
mod port;

pub use findings::{NOT_COVERED, Report, report};
pub use port::{Ported, compare_port};

use std::collections::{BTreeMap, BTreeSet};

use pontix_core::resolve::{model_kind, model_name};
use pontix_core::{
    ChangeSet, CodeUse, Confidence, ConfigKind, DiagnosticKind, FieldAttrs, FieldName, FieldType,
    Location, ModelKind, ModelName, ModuleName, RefKind, Rename, Storage,
};
use pontix_index::{Addons, InstallOptions, Installation, install_with};

/// What the scan found, and the core changes it was checked against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scan {
    /// Issues in the modules being upgraded, by module, then file and line.
    pub issues: Vec<Issue>,
    /// What changed in the core modules the upgraded modules install.
    pub changes: ChangeSet,
}

/// One place where a module being upgraded relies on something the upgrade
/// breaks or changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// The module being upgraded.
    pub module: ModuleName,
    /// Where it refers to what changed.
    pub at: Location,
    /// What is wrong.
    pub problem: Problem,
    /// Whether the upgrade causes it.
    pub since: Since,
    /// Where core declared what is referred to, in each version.
    pub evidence: Evidence,
}

/// Whether the upgrade causes an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Since {
    /// It works in the source version and fails in the target one.
    Upgrade,
    /// It already fails in the source version.
    Before,
}

/// Where core declared what an issue is about. `after` is `None` when the
/// target version no longer has it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Evidence {
    /// In the source version.
    pub before: Option<Location>,
    /// In the target version.
    pub after: Option<Location>,
    /// The Odoo rule that differs between the versions, when the issue comes
    /// from a rule rather than from something core declares.
    pub rule: Option<&'static str>,
}

/// A rename Pontix suspects, with how sure it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renamed<T> {
    /// What it was probably renamed to.
    pub to: T,
    /// How strongly the evidence points to it.
    pub confidence: Confidence,
}

/// How a module uses a model.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ModelUse {
    /// `_inherit`, extending it or inheriting from it.
    Inherit,
    /// `_inherits`, delegating to it.
    Delegate,
    /// The comodel of one of its fields.
    Comodel(FieldName),
    /// The model of a record, `<function>` or `<delete>` in a data file.
    Record,
    /// `env["model"]` in the module's Python code.
    Code,
    /// `env["model"]` in the module's tests.
    Test,
    /// An ORM call naming it in the module's web client code:
    /// `orm.call("res.partner", ...)`.
    WebClient,
}

/// Where a field path is written.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PathUse {
    /// `related=` of the field.
    Related(FieldName),
    /// `domain=` of the field.
    Domain(FieldName),
    /// `@api.depends` of the method.
    Depends(String),
    /// `@api.onchange` of the method.
    Onchange(String),
    /// `@api.constrains` of the method.
    Constrains(String),
    /// A `<field>` of the view with this external id.
    View(String),
    /// An expression of the view with this external id, in this
    /// attribute, such as `invisible`.
    ViewExpression(String, String),
    /// A QWeb expression the template with this external id renders, in
    /// this directive, such as `t-field`.
    Qweb(String, String),
    /// A value the record with this external id sets in a data file.
    RecordValue(String),
    /// The module's Python code.
    Code(CodeUse),
    /// The module's tests.
    Test(CodeUse),
}

/// What is wrong with a reference to core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// A module listed in `depends` cannot be installed in the target
    /// version.
    DependencyGone {
        /// The dependency.
        dependency: ModuleName,
        /// The module it was probably renamed or merged into.
        renamed: Option<Renamed<ModuleName>>,
        /// Why it cannot: the modules it needs, directly or through other
        /// dependencies, that no folder of the target holds. Empty when the
        /// dependency itself is missing.
        missing: Vec<ModuleName>,
    },
    /// A model the module uses does not exist.
    ModelGone {
        /// The model.
        model: ModelName,
        /// How the module uses it.
        how: ModelUse,
        /// The model it was probably renamed or merged into.
        renamed: Option<Renamed<ModelName>>,
        /// The modules of the target that define it, none of which this one
        /// installs.
        elsewhere: Vec<ModuleName>,
    },
    /// A field path goes through a field that does not exist.
    FieldGone {
        /// The model the missing field was looked up on.
        model: ModelName,
        /// The missing field.
        field: FieldName,
        /// The whole path, as written.
        path: String,
        /// Where the path is written.
        how: PathUse,
        /// Where the field probably went: model and field.
        renamed: Option<Renamed<(ModelName, FieldName)>>,
    },
    /// A field is declared with a parameter its field class no longer
    /// knows, such as `auto_join` on a `Many2one` in 19.0.
    FieldParameterGone {
        /// The model.
        model: ModelName,
        /// The field.
        field: FieldName,
        /// Its type, as written after `fields.`.
        field_type: String,
        /// The parameter.
        parameter: String,
    },
    /// A core field the module declares again is gone from core: the module's
    /// declaration now makes a field of its own, without core's behavior.
    RedeclaredFieldGone {
        /// The model.
        model: ModelName,
        /// The field.
        field: FieldName,
    },
    /// A core field the module declares again has another type in core.
    RedeclaredFieldType {
        /// The model.
        model: ModelName,
        /// The field.
        field: FieldName,
        /// Core's type in the source version.
        from: FieldType,
        /// Core's type in the target version.
        to: FieldType,
    },
    /// A field the module adds to a model of another module now exists there
    /// without it.
    FieldNameTaken {
        /// The model.
        model: ModelName,
        /// The field.
        field: FieldName,
        /// The module that declares it in the target.
        by: ModuleName,
        /// Whether the upgraded module installs that one.
        installed: bool,
        /// What two declarations of one field come to.
        clash: FieldClash,
    },
    /// A core method the module overrides is gone from core.
    OverriddenMethodGone {
        /// The model.
        model: ModelName,
        /// The method.
        method: String,
        /// Whether the override calls `super()`, which now fails.
        calls_super: bool,
    },
    /// A core method the module overrides takes other parameters.
    OverriddenMethodParams {
        /// The model.
        model: ModelName,
        /// The method.
        method: String,
        /// Core's parameters in the source version.
        from: Vec<String>,
        /// Core's parameters in the target version.
        to: Vec<String>,
        /// What the override passes to `super()` by keyword that core no
        /// longer takes: the call raises a `TypeError`.
        passed_gone: Vec<String>,
        /// What core passes it by keyword that the override does not take:
        /// core's own calls raise a `TypeError`.
        called_missing: Vec<String>,
        /// For an override that breaks, whether core's logic changed too:
        /// `Some(calls_super)`, said here instead of in its own `P403`.
        body_changed: Option<bool>,
    },
    /// A core method the module overrides does something else: the logic it
    /// extends changed, or, without `super()`, the core code it replaces
    /// changed and the override may be an outdated copy.
    OverriddenMethodBody {
        /// The model.
        model: ModelName,
        /// The method.
        method: String,
        /// Whether the override calls `super()`.
        calls_super: bool,
        /// The parameters before and after, when core only renamed them.
        renamed_params: Option<(Vec<String>, Vec<String>)>,
    },
    /// A record the module refers to by external id does not exist.
    RecordGone {
        /// The external id, as `module.xmlid`.
        xmlid: String,
        /// How the module refers to it.
        how: RefKind,
    },
    /// An inheriting view's XPath, or its locator (`<field name="...">`,
    /// `<button name="...">`), finds nothing in the architecture of the
    /// view it inherits, as the target version makes it.
    ViewTargetGone {
        /// The inherited view, as `module.xmlid`.
        view: String,
        /// The XPath, or the locator without its `position`.
        spec: String,
        /// Whether it is an `<xpath>`.
        xpath: bool,
    },
    /// A view or template uses a QWeb directive (`t-esc`) whose
    /// `_compile_directive_*` method the source's `ir.qweb` has and the
    /// target's does not: Odoo logs it as unknown and renders nothing.
    QwebDirectiveGone {
        /// The directive without `t-`: `esc`.
        directive: String,
    },
    /// A view of a type Odoo checks against a RelaxNG schema carries an
    /// attribute the target's schema no longer allows on that element:
    /// Odoo refuses the view. One issue per element, for all its attributes.
    ViewAttributeGone {
        /// The view type: `search`, `list`, ...
        view_type: String,
        /// The element's tag.
        element: String,
        /// The attributes no longer allowed, in the order they are written.
        attributes: Vec<String>,
    },
    /// A binary field the module writes as base64 bytes, or decodes from
    /// base64 after reading it, where the target keeps binary values raw.
    BinaryAsBase64 {
        /// The field's model.
        model: ModelName,
        /// The field.
        field: String,
        /// Written rather than read and decoded.
        write: bool,
    },
    /// An OWL template of the module uses a directive the target's OWL
    /// removed: the template does not compile.
    OwlDirectiveGone {
        /// The directive: `t-raw`.
        directive: String,
    },
    /// An OWL component class of the module declares static `props` or
    /// `defaultProps`, which the target's `Component` refuses.
    OwlStaticProps {
        /// The class, as the module names it.
        class: String,
        /// `props`, `defaultProps` or both, in that order.
        members: Vec<String>,
    },
    /// A web client module the module imports is gone: the module's code
    /// does not load.
    JsModuleGone {
        /// The import, as written: `@web/views/list/list_renderer`.
        specifier: String,
        /// Whether only the module's JavaScript tests import it.
        in_tests: bool,
    },
    /// A name the module imports is no longer exported by its web client
    /// module: it is `undefined` where the module uses it.
    JsExportGone {
        /// The module imported from.
        specifier: String,
        /// The name.
        name: String,
        /// Whether only the module's JavaScript tests import it.
        in_tests: bool,
    },
    /// An OWL template the module inherits is gone: the web client fails to
    /// build its templates.
    TemplateGone {
        /// The template's `t-name`.
        template: String,
    },
    /// An XPath or locator of an inheriting OWL template finds nothing in
    /// the template it inherits: the web client fails to build it.
    TemplateTargetGone {
        /// The template inherited.
        template: String,
        /// The XPath, or the locator without its `position`.
        spec: String,
        /// Whether it is an `<xpath>`.
        xpath: bool,
    },
    /// A member a `patch()` overrides is gone from the class it patches:
    /// the patch adds it, and nothing calls it any more.
    PatchedMemberGone {
        /// The class patched, as imported.
        class: String,
        /// The member.
        member: String,
        /// Whether the patch is on the class's prototype rather than the
        /// class itself.
        prototype: bool,
    },
    /// A test uses a record only demo data creates, and the target makes
    /// databases without demo data unless told otherwise.
    DemoRecord {
        /// The external id, as `module.xmlid`.
        xmlid: String,
    },
    /// A data file Odoo loads without demo data too refers to a record
    /// only demo data creates, and the target makes databases without demo
    /// data unless told otherwise: installing there fails.
    DemoRecordInData {
        /// The external id, as `module.xmlid`.
        xmlid: String,
    },
    /// The method a field searches with compares its operator with forms
    /// the target's ORM no longer passes (`'='`, `'!='`, `'<>'`), with none
    /// it does (`'in'`, `'not in'`), and never returns `NotImplemented`,
    /// which would make the ORM retry with the old form: a search on the
    /// field takes the method's other branch or fails.
    SearchOperator {
        /// The model.
        model: ModelName,
        /// The field.
        field: FieldName,
        /// The method.
        method: String,
    },
    /// A `create` under `@api.model` uses its argument as one dictionary,
    /// where the target's `@api.model` passes `create` a list of them, as
    /// `@api.model_create_multi` does.
    SingleCreate {
        /// The model.
        model: ModelName,
        /// The argument, as the method names it.
        param: String,
    },
    /// A `create` under `@api.model` reads a value of what
    /// `super().create()` returns, as if that were always one record.
    SingleCreated {
        /// The model.
        model: ModelName,
        /// What it reads, such as `partner_id.name`.
        path: String,
    },
    /// A manifest `assets` entry places or removes relative to a core file
    /// the source has and the target does not: Odoo stops building the
    /// bundle ("not found in bundle").
    AssetTargetGone {
        /// The bundle.
        bundle: String,
        /// `before`, `after`, `replace` or `remove`.
        directive: &'static str,
        /// The core file.
        path: String,
    },
    /// A manifest `assets` entry adds a core file the source has and the
    /// target does not: it is missing from the bundle.
    AssetFileGone {
        /// The bundle.
        bundle: String,
        /// The core file.
        path: String,
    },
    /// A manifest `assets` key, or an `include`, names a bundle the source
    /// declares and the target does not: nothing loads what it adds.
    AssetBundleGone {
        /// The bundle.
        bundle: String,
        /// Named by an `include` rather than as a key.
        included: bool,
    },
    /// The manifest version is of another series than the target: Odoo
    /// treats the module as not installable, with only a log warning.
    ManifestVersion {
        /// The version as written.
        written: String,
    },
    /// A `migrations/` folder is for a version below the target series:
    /// Odoo runs its scripts only where the installed version is older.
    StaleMigration {
        /// The versions of every such folder with the same `may_run`.
        versions: Vec<String>,
        /// Whether they are of the series upgraded from, so that a database
        /// of that series may still be older. Those of an earlier series
        /// never run on the way from there.
        may_run: bool,
    },
    /// The module writes a key the target no longer accepts to a selection
    /// field, or compares the field with it.
    SelectionValueGone {
        /// The field's model.
        model: ModelName,
        /// The selection field.
        field: FieldName,
        /// The key.
        value: String,
        /// How the module uses it.
        how: KeyUse,
        /// The keys the target accepts.
        accepted: Vec<String>,
    },
    /// The module's manifest is `__openerp__.py`, which the target version
    /// no longer reads: the module disappears.
    ManifestFileIgnored,
    /// The manifest is not one literal expression: Odoo ignores the module.
    ManifestUnreadable,
    /// An import inside the module points to nothing: the module fails to
    /// load.
    ImportBroken {
        /// The import as written.
        import: String,
    },
    /// An import of another addon's Python code that worked in the source
    /// version finds nothing in the target.
    ImportGone {
        /// The dotted module imported, such as `odoo.addons.sale.models`.
        import: String,
        /// The addon imported from.
        addon: ModuleName,
        /// The dotted path inside it, empty for the addon itself.
        path: String,
        /// Whether the whole addon is missing from the target.
        addon_gone: bool,
        /// Whether a test file has it.
        in_tests: bool,
    },
    /// A name the module imports from another addon's file is no longer
    /// there, though the file is.
    ImportedNameGone {
        /// The dotted module imported from, such as
        /// `odoo.addons.sale.models.sale_order`.
        import: String,
        /// The name.
        name: String,
        /// Whether a test file has it.
        in_tests: bool,
    },
    /// Core drops a column or table that held data: a field removed or no
    /// longer stored, or a model removed. Applies to every database where the
    /// core module is installed.
    DataGone {
        /// The model.
        model: ModelName,
        /// The field; `None` for the model's whole table.
        field: Option<FieldName>,
        /// Where the values lived.
        storage: Storage,
        /// What it was probably renamed to: model and field.
        renamed: Option<Renamed<(ModelName, Option<FieldName>)>>,
        /// The modules of the target that have it still, none of which the
        /// upgrade installs.
        elsewhere: Vec<ModuleName>,
    },
    /// Core no longer accepts selection keys that stored rows may hold.
    SelectionKeysGone {
        /// The model.
        model: ModelName,
        /// The field.
        field: FieldName,
        /// The keys removed.
        keys: Vec<String>,
    },
    /// A stored core field changes type: its values must be converted.
    StoredTypeChanged {
        /// The model.
        model: ModelName,
        /// The field.
        field: FieldName,
        /// Type in the source version.
        from: FieldType,
        /// Type in the target version.
        to: FieldType,
    },
    /// The port of the module no longer keeps data its old version stored,
    /// and no migration script Odoo runs names it.
    PortLosesData {
        /// The model.
        model: ModelName,
        /// The field; `None` for the model's whole table.
        field: Option<FieldName>,
        /// What happens to the data.
        loss: PortLoss,
        /// What it was probably renamed to: model and field.
        renamed: Option<Renamed<(ModelName, Option<FieldName>)>>,
        /// The modules of the target that have it, none of which the port
        /// installs.
        elsewhere: Vec<ModuleName>,
        /// A script of the port that names it, and that Odoo does not run.
        idle_script: Option<String>,
    },
    /// A model the module defines also exists in core now.
    ModelNameTaken {
        /// The model.
        model: ModelName,
    },
    /// Odoo's naming rules give the class another model name in the target
    /// version.
    ModelNameChanges {
        /// The Python class.
        class: String,
        /// Its model name in the source version.
        from: ModelName,
        /// Its model name in the target version.
        to: ModelName,
    },
    /// The module finds a decimal precision by a name the target no longer
    /// declares.
    PrecisionGone {
        /// The name, such as `Product Unit of Measure`.
        name: String,
        /// The record with the same id in the target, and its name there.
        renamed: Option<(String, String)>,
    },
    /// A stored `Many2one` or `Many2many` of the module points at a core
    /// model that is gone, so the database holds ids of its records.
    IdsOfGoneModel {
        /// The model of the field.
        model: ModelName,
        /// The field.
        field: FieldName,
        /// The model it points at.
        comodel: ModelName,
        /// The new model that probably continues it, whose table may keep
        /// the ids. A model it was merged into does not: its records have
        /// ids of their own.
        renamed: Option<Renamed<ModelName>>,
    },
    /// The class sets `_sql_constraints`, which the target no longer reads.
    SqlConstraintsIgnored {
        /// The Python class.
        class: String,
    },
    /// A framework name or model method the module uses is gone.
    ApiGone {
        /// The name, such as `odoo.tools.ormcache_context` or
        /// `BaseModel._where_calc`.
        api: String,
        /// How the module uses it.
        how: ApiUse,
    },
    /// A framework name or model method the module uses is deprecated in
    /// the target version.
    ApiDeprecated {
        /// The name, as in [`Problem::ApiGone`].
        api: String,
        /// How the module uses it.
        how: ApiUse,
    },
    /// A key of the server configuration, `odoo.tools.config`, that the
    /// module reads and the source version declares, and the target no
    /// longer does.
    ConfigKeyGone {
        /// The key, such as `without_demo`.
        key: String,
        /// How the module reads it.
        how: ConfigRead,
        /// Whether it is read in the module's tests.
        in_tests: bool,
    },
    /// A key of the server configuration the module reads holds another
    /// kind of value in the target.
    ConfigKeyKind {
        /// The key and its kind in each version.
        change: ConfigKindChange,
        /// Whether it is read in the module's tests.
        in_tests: bool,
    },
}

/// What a module's field and one of the same name in the target come to.
/// Odoo merges the arguments of two declarations of one type, and keeps only
/// the later one of two types (`odoo/orm/fields.py`, `_get_attrs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldClash {
    /// They differ in type, or in the model they point to: Odoo keeps the
    /// one that loads last.
    Differs {
        /// The module's, such as `Many2one to my.model`.
        own: String,
        /// The other.
        other: String,
        /// Whether both keep values of different kinds in one column, which
        /// Odoo converts as soon as the other module loads.
        column: bool,
    },
    /// Together they make a field that is computed and no longer stored.
    NotStored,
    /// They are alike: the target may now do what the module adds.
    Alike,
}

/// What becomes of data a module stored once its port is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortLoss {
    /// The field is gone, and Odoo drops its column.
    ColumnDropped,
    /// The field is gone. Its values stay, in a relation table, attachments
    /// or the table of a model that is gone too, and nothing reads them.
    LeftBehind,
    /// The field is there, but no longer stored.
    NotStored,
    /// The model is gone. Odoo leaves its table, and nothing reads it.
    Model,
    /// The field has a type the old values may not fit.
    Retyped {
        /// Type in the old version.
        from: FieldType,
        /// Type in the port.
        to: FieldType,
    },
    /// The relation points to another model, where the old ids stand for
    /// other records.
    Repointed {
        /// Model in the old version.
        from: ModelName,
        /// Model in the port.
        to: ModelName,
        /// Whether it is a `Many2many`, whose ids are in a relation table.
        many: bool,
        /// Whether the new model is probably the old one, renamed.
        continued: bool,
    },
    /// The selection no longer accepts these keys, which the module brought.
    Keys(Vec<String>),
}

/// A key of the server configuration the module reads holds another kind
/// of value in the target, such as `db_name`: text in 18.0, a list since
/// 19.0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigKindChange {
    /// The key.
    pub key: String,
    /// What it held in the version upgraded from.
    pub from: ConfigKind,
    /// What it holds in the target.
    pub to: ConfigKind,
}

/// How a module reads a configuration key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigRead {
    /// `config["key"]`: a `KeyError` when the key is not there.
    Item,
    /// `config.get("key", default)`: the default when the key is not there.
    Get,
}

/// How a module uses the key of a selection field.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum KeyUse {
    /// A data record sets it: the record's external id, empty when it has
    /// none.
    Record(String),
    /// An expression of a view compares the field with it alone: the view's
    /// external id and the attribute.
    View(String, String),
    /// Python code writes it.
    Set,
    /// Python code compares the field with it alone.
    Compared,
    /// Either, in the module's tests.
    Test(Box<KeyUse>),
}

/// How a module uses a framework name or a method of a model.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ApiUse {
    /// Imports it.
    Import,
    /// Reaches it as an attribute of a module it imports.
    Attribute,
    /// Calls it on records of the model.
    Call(ModelName),
    /// Reads it on records of the model without calling it: `self._cr`.
    Read(ModelName),
    /// Calls it on the model through the ORM in the web client:
    /// `orm.call(model, method)`.
    OrmCall(ModelName),
    /// A `type="object"` button of a view calls it on the model.
    Button(ModelName),
    /// A model class defines it, as an attribute or a method.
    Define(ModelName),
    /// Decorates a function with it.
    Decorator,
    /// Any of these, in the module's tests.
    Test(Box<ApiUse>),
}

/// Checks `upgrading`, found in both `source` and `target`, for what the
/// upgrade from `source` to `target` breaks. Both sets of addons hold core
/// and the modules being upgraded; `company_countries` decides
/// country-specific `auto_install` modules, as in [`pontix_index::install`].
pub fn scan(
    source: &Addons,
    target: &Addons,
    upgrading: &[ModuleName],
    company_countries: &[String],
) -> Scan {
    scan_with(
        source,
        target,
        upgrading,
        &ScanOptions {
            company_countries,
            ..ScanOptions::default()
        },
    )
}

/// What a scan needs beyond the addons and the modules being upgraded.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScanOptions<'o> {
    /// Country codes of the companies, as in [`InstallOptions`].
    pub company_countries: &'o [String],
    /// Third-party modules the upgraded ones depend on, such as OCA ones,
    /// found in both sets of addons in their own version. They count as
    /// core, but a field one of them still declares must not hide what core
    /// itself renamed or dropped.
    pub third_party: &'o [ModuleName],
}

/// [`scan`], with third-party dependencies.
pub fn scan_with(
    source: &Addons,
    target: &Addons,
    upgrading: &[ModuleName],
    scan_options: &ScanOptions<'_>,
) -> Scan {
    let company_countries = scan_options.company_countries;
    let options = InstallOptions {
        company_countries,
        upgrading,
        ..InstallOptions::default()
    };
    let full_source = install_with(source, upgrading, &options);
    // Modules installed through a dependency the target no longer has stay
    // installed through the upgrade: what they define is still there.
    let requested: Vec<ModuleName> = upgrading
        .iter()
        .cloned()
        .chain(behind_gone(&full_source, target))
        .collect();
    let full_target = install_with(target, &requested, &options);
    // Core is everything the upgraded modules install, without them.
    let core: Vec<ModuleName> = full_source
        .modules
        .iter()
        .map(|module| module.name.clone())
        .filter(|name| !upgrading.contains(name))
        .collect();
    // A third-party `auto_install` module can be one being upgraded: core
    // never installs those, nor what needs them.
    let core_options = InstallOptions {
        company_countries,
        left_out: upgrading,
        ..InstallOptions::default()
    };
    let core_source = install_with(source, &core, &core_options);
    let core_target = install_with(target, &core, &core_options);
    let mut changes = pontix_diff::diff(&core_source, &core_target);
    if !scan_options.third_party.is_empty() {
        // Core alone, without the third-party modules and what needs them:
        // its renames and removals come first.
        let left_out: Vec<ModuleName> = upgrading
            .iter()
            .chain(scan_options.third_party)
            .cloned()
            .collect();
        let core_options = InstallOptions {
            left_out: &left_out,
            ..core_options
        };
        let own: Vec<ModuleName> = core
            .iter()
            .filter(|name| !left_out.contains(name))
            .cloned()
            .collect();
        let alone = pontix_diff::diff(
            &install_with(source, &own, &core_options),
            &install_with(target, &own, &core_options),
        );
        changes = merged(alone, changes);
    }
    let found = replacements(&full_source, source, target, &changes.renames);
    changes.renames.extend(found);

    // Each module is checked against what it installs itself, not against
    // everything the modules being upgraded install together.
    let in_target: BTreeSet<&ModuleName> = full_target
        .modules
        .iter()
        .map(|module| &module.name)
        .collect();
    let scopes = upgrading
        .iter()
        .map(|module| {
            let (before, complete) = installs(source, module, &options);
            // Pontix cannot tell what a module whose dependencies are missing
            // already relies on: every module counts then.
            let before = complete.then_some(before);
            let after = before.as_ref().map(|before| {
                // A dependency that is gone is reported on the manifest; what
                // the module reached through it and is still there counts,
                // or everything behind it would be reported again.
                let (mut after, _) = installs(target, module, &options);
                after.extend(
                    before
                        .iter()
                        .filter(|name| in_target.contains(name))
                        .cloned(),
                );
                after
            });
            (module.clone(), (before, after))
        })
        .collect();
    let mut issues = check::check(&check::Versions {
        addons: target,
        source: check::Side::new(&full_source, &core_source, &source.framework),
        target: check::Side::new(&full_target, &core_target, &target.framework),
        upgrading,
        changes: &changes,
        scopes: &scopes,
    });
    issues.extend(manifest::check(source, target, upgrading));
    issues.extend(data::check(&changes, &core_source, target, upgrading));
    issues.sort_by(|a, b| {
        (&a.module, &a.at.file, a.at.line).cmp(&(&b.module, &b.at.file, b.at.line))
    });
    Scan { issues, changes }
}

/// Whether a field's values are worked out again rather than kept: related
/// or computed, unless users can write it. `params` are those the module
/// declares it with.
fn derived(attrs: &FieldAttrs, params: &[(String, Location)]) -> bool {
    let written = |name: &str| params.iter().any(|(param, _)| param == name);
    attrs.related.is_given()
        || (attrs.compute.is_given() && !written("readonly") && !written("inverse"))
}

/// The modules of `addons` that define `model`, each with where, by name.
fn defining<'a>(addons: &'a Addons, model: &ModelName) -> BTreeMap<&'a ModuleName, &'a Location> {
    let mut found = BTreeMap::new();
    for module in &addons.modules {
        for def in &module.models {
            if model_kind(def, addons.version) != ModelKind::Extension
                && *model_name(def, addons.version) == *model
            {
                found.entry(&module.name).or_insert(&def.location);
            }
        }
    }
    found
}

/// Modules gone from the target that one of its folders likely continues
/// under another name, such as `project_timesheet_time_control` and
/// `hr_timesheet_time_control` in 19.0: nothing installs the new one, so the
/// core diff never sees it. The candidate defining most of the same models
/// and fields wins, and only with two of them at least: a wrong name is worse
/// than none, so one shared field, or a tie, names nothing.
fn replacements(
    installed: &Installation<'_>,
    source: &Addons,
    target: &Addons,
    known: &[Rename],
) -> Vec<Rename> {
    // `sale.order` for a model the module names, `sale.order.note` with its
    // type and comodel for a field it declares on any model.
    let defines = |module: &pontix_index::Module| -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        for model in &module.models {
            let owners = model.name.iter().chain(model.parents());
            if let Some(name) = &model.name {
                keys.insert(name.to_string());
            }
            for owner in owners {
                for field in &model.fields {
                    let comodel = field.comodel.as_ref().map(ModelName::as_str);
                    keys.insert(format!(
                        "{owner}.{} {:?} {}",
                        field.name,
                        field.field_type,
                        comodel.unwrap_or_default()
                    ));
                }
            }
        }
        keys
    };
    let in_target: BTreeSet<&ModuleName> =
        target.modules.iter().map(|module| &module.name).collect();
    // Read once, and only when a module is gone.
    let mut candidates: Option<Vec<(&ModuleName, BTreeSet<String>)>> = None;
    let mut found = Vec::new();
    for gone in &installed.modules {
        if in_target.contains(&gone.name)
            || known
                .iter()
                .any(|rename| matches!(rename, Rename::Module { from, .. } if *from == gone.name))
        {
            continue;
        }
        let keys = defines(gone);
        if keys.is_empty() {
            continue;
        }
        let candidates = candidates.get_or_insert_with(|| {
            target
                .modules
                .iter()
                .map(|candidate| (&candidate.name, defines(candidate)))
                .collect()
        });
        let mut scores: Vec<(u32, &ModuleName)> = candidates
            .iter()
            .map(|(name, theirs)| {
                let shared = theirs.intersection(&keys).count();
                (u32::try_from(shared).unwrap_or(u32::MAX), *name)
            })
            .filter(|(shared, _)| *shared > 0)
            .collect();
        scores.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let Some(&(best, to)) = scores.first() else {
            continue;
        };
        if best < 2 || scores.get(1).is_some_and(|(next, _)| *next == best) {
            continue;
        }
        found.push(Rename::Module {
            from: gone.name.clone(),
            to: to.clone(),
            merged: source.modules.iter().any(|module| &module.name == to),
            confidence: Confidence::High,
            evidence: vec![pontix_core::Evidence::SameDefinitions(best)],
        });
    }
    found
}

/// The modules of the target that `source` installed only through
/// dependencies the target lacks, such as `account_payment_mode` behind
/// `account_payment_partner`, merged into it in 19.0.
fn behind_gone(source: &Installation<'_>, target: &Addons) -> Vec<ModuleName> {
    let in_target: BTreeSet<&ModuleName> = target.modules.iter().map(|m| &m.name).collect();
    let installed: BTreeMap<&ModuleName, _> =
        source.modules.iter().map(|m| (&m.name, *m)).collect();
    let mut gone: Vec<&ModuleName> = installed
        .keys()
        .copied()
        .filter(|name| !in_target.contains(name))
        .collect();
    let mut seen: BTreeSet<&ModuleName> = gone.iter().copied().collect();
    let mut behind = Vec::new();
    while let Some(name) = gone.pop() {
        for dependency in &installed[name].manifest.depends {
            if !seen.insert(dependency) {
                continue;
            }
            if in_target.contains(dependency) {
                behind.push(dependency.clone());
            } else if installed.contains_key(dependency) {
                gone.push(dependency);
            }
        }
    }
    behind
}

/// The modules `module` installs on its own, and whether all of its
/// dependencies could be installed.
fn installs(
    addons: &Addons,
    module: &ModuleName,
    options: &InstallOptions<'_>,
) -> (BTreeSet<ModuleName>, bool) {
    let installation = install_with(addons, std::slice::from_ref(module), options);
    let incomplete = !installation.unknown.is_empty()
        || installation.diagnostics.iter().any(|diagnostic| {
            matches!(
                diagnostic.kind,
                DiagnosticKind::MissingDependency | DiagnosticKind::DependencyNotInstallable
            )
        });
    let modules = installation
        .modules
        .iter()
        .map(|installed| installed.name.clone())
        .collect();
    (modules, !incomplete)
}

/// The changes of core alone, then those the third-party modules add.
fn merged(alone: ChangeSet, all: ChangeSet) -> ChangeSet {
    let mut changes = alone;
    for change in all.changes {
        if !changes.changes.contains(&change) {
            changes.changes.push(change);
        }
    }
    for rename in all.renames {
        if !changes.renames.contains(&rename) {
            changes.renames.push(rename);
        }
    }
    changes
}

#[cfg(test)]
mod tests;
