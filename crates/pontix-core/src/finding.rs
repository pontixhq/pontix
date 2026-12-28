//! Findings: what Pontix reports to the user, each with a stable PTX code, a
//! severity, and evidence. A finding cannot exist without its [`Basis`],
//! which can only be built from where core declares what changed, from the
//! Odoo rule that changed, or from core having it in neither version.

use std::fmt;

use crate::change::Confidence;
use crate::manifest::ModuleName;
use crate::symbol::Location;

/// A PTX code. Released codes are never renumbered or reused: people keep
/// them in CI configuration and notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PtxCode {
    /// A module in `depends` is gone or renamed.
    M001,
    /// The manifest version is of another series: Odoo skips the module
    /// without an error.
    M002,
    /// A `migrations/` folder holds scripts for versions below the target
    /// series: they run only on databases older than that, or never.
    M003,
    /// A class with an `_inherit` list and no `_name` gets another model
    /// name.
    M004,
    /// The manifest is not one literal expression: Odoo ignores the module.
    M005,
    /// The module only has `__openerp__.py`, which the target no longer
    /// reads.
    M006,
    /// An import inside the module points to nothing: the module fails to
    /// load.
    M007,
    /// A model the module uses is gone.
    M101,
    /// A model the module uses is probably merged or renamed.
    M102,
    /// A model the module defines now also exists in core.
    M103,
    /// A model class sets `_sql_constraints`, which the target no longer
    /// reads: Odoo logs a warning and sets up none of those constraints.
    M104,
    /// A field the module refers to is gone. A low-confidence rename hint
    /// may be attached.
    F201,
    /// A field the module refers to is probably renamed: a rename of high
    /// or medium confidence.
    F202,
    /// A core field the module declares again has another type.
    F203,
    /// A core field the module declares again is gone from core.
    F205,
    /// A field is declared with a parameter its field class no longer
    /// knows: Odoo ignores it, with a warning in the log.
    F206,
    /// A field the module adds to a model now exists there without it.
    F207,
    /// A data record sets a selection field to a key the target no longer
    /// accepts: Odoo raises when it loads the file.
    F208,
    /// A core method the module overrides with `super()` is gone.
    P401,
    /// A core method the module overrides takes other parameters.
    P402,
    /// A core method the module overrides does something else.
    P403,
    /// A core method the module overrides without `super()` is gone.
    P404,
    /// A framework name or model method the module uses is gone.
    A101,
    /// A framework name or model method the module uses is deprecated.
    A102,
    /// A field's search method waits for operators the target's ORM no
    /// longer passes it.
    A103,
    /// A key of the server configuration the module reads is no longer
    /// declared by the target: `config["key"]` raises `KeyError`, and
    /// `config.get("key")` gives its default.
    A104,
    /// A key of the server configuration the module reads holds another
    /// kind of value in the target, such as text becoming a list.
    A105,
    /// A binary field written the bytes `base64.b64encode()` returns, or
    /// read and decoded from base64, where the target keeps binary values
    /// raw: writing raises `TypeError`, decoding gives wrong data.
    A106,
    /// A `create` under `@api.model` uses its argument as one dictionary,
    /// where the target passes it a list of them.
    A107,
    /// A web client module the module imports is gone.
    J101,
    /// A name the module imports from a web client module is no longer
    /// exported by it.
    J102,
    /// An OWL template the module inherits is gone.
    J201,
    /// An XPath or locator of an inheriting OWL template finds nothing in
    /// the template it inherits.
    J202,
    /// An OWL template uses a directive the target's OWL removed and Odoo's
    /// `upgrade_code` does not rewrite: the template does not compile.
    J203,
    /// A member a `patch()` of the module overrides is gone from the class
    /// it patches: the patch adds it, and the web client never calls it.
    J301,
    /// A manifest `assets` entry places or removes relative to a core file
    /// the target no longer has: Odoo stops building the bundle.
    J401,
    /// A manifest `assets` entry adds a core file the target no longer has,
    /// or adds to or includes a core bundle the target no longer declares:
    /// what it adds is never loaded.
    J402,
    /// An OWL component class declares static `props` or `defaultProps`,
    /// which the target's `Component` refuses: creating it throws.
    J302,
    /// A record the module refers to by external id is gone.
    R601,
    /// A data file Odoo loads without demo data too refers to a record only
    /// demo data creates, and the target makes databases without demo data
    /// by default.
    R602,
    /// An inheriting view's XPath finds nothing in the view it inherits.
    X301,
    /// A view carries an attribute the target's view schema no longer
    /// allows on that element: Odoo refuses the view.
    X305,
    /// A view or template uses a QWeb directive the target's `ir.qweb` no
    /// longer compiles: Odoo logs it as unknown and renders nothing for it.
    X306,
    /// A test relies on a record only demo data creates, and the target
    /// makes databases without demo data by default.
    T802,
    /// A stored column or table goes away. Odoo's upgrade scripts, which
    /// Pontix does not read, may move its data first; with a likely
    /// successor found, it is only worth knowing.
    D901,
    /// A selection field no longer accepts keys rows may hold.
    D902,
    /// A stored field changes type: its data must be converted.
    D903,
    /// The module rounds with a decimal precision the target no longer
    /// declares: Odoo silently uses 2 digits.
    D904,
    /// A stored relation of the module points at a core model that is gone:
    /// the ids it holds stand for nothing, or for other records, in any
    /// other model. With a likely new name for the model, whose table keeps
    /// its ids, it is only worth knowing.
    D905,
}

impl PtxCode {
    /// The code as written, such as `PTX-F201`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::M001 => "PTX-M001",
            Self::M002 => "PTX-M002",
            Self::M003 => "PTX-M003",
            Self::M004 => "PTX-M004",
            Self::M005 => "PTX-M005",
            Self::M006 => "PTX-M006",
            Self::M007 => "PTX-M007",
            Self::M101 => "PTX-M101",
            Self::M102 => "PTX-M102",
            Self::M103 => "PTX-M103",
            Self::M104 => "PTX-M104",
            Self::F201 => "PTX-F201",
            Self::F202 => "PTX-F202",
            Self::F203 => "PTX-F203",
            Self::F205 => "PTX-F205",
            Self::F206 => "PTX-F206",
            Self::F207 => "PTX-F207",
            Self::F208 => "PTX-F208",
            Self::P401 => "PTX-P401",
            Self::P402 => "PTX-P402",
            Self::P403 => "PTX-P403",
            Self::P404 => "PTX-P404",
            Self::A101 => "PTX-A101",
            Self::A102 => "PTX-A102",
            Self::A103 => "PTX-A103",
            Self::A104 => "PTX-A104",
            Self::A105 => "PTX-A105",
            Self::A106 => "PTX-A106",
            Self::A107 => "PTX-A107",
            Self::J101 => "PTX-J101",
            Self::J102 => "PTX-J102",
            Self::J201 => "PTX-J201",
            Self::J202 => "PTX-J202",
            Self::J301 => "PTX-J301",
            Self::J203 => "PTX-J203",
            Self::J302 => "PTX-J302",
            Self::J401 => "PTX-J401",
            Self::J402 => "PTX-J402",
            Self::R601 => "PTX-R601",
            Self::R602 => "PTX-R602",
            Self::X301 => "PTX-X301",
            Self::X305 => "PTX-X305",
            Self::X306 => "PTX-X306",
            Self::T802 => "PTX-T802",
            Self::D901 => "PTX-D901",
            Self::D902 => "PTX-D902",
            Self::D903 => "PTX-D903",
            Self::D904 => "PTX-D904",
            Self::D905 => "PTX-D905",
        }
    }

    /// The severity the code has when the upgrade causes it.
    pub fn severity(self) -> Severity {
        match self {
            Self::M003 => Severity::Info,
            Self::F205
            | Self::F206
            | Self::F207
            | Self::P402
            | Self::P403
            | Self::P404
            | Self::A102
            | Self::A103
            | Self::A105
            | Self::J301
            | Self::J402
            | Self::T802
            | Self::R602
            | Self::M104
            | Self::D901
            | Self::D902
            | Self::D903
            | Self::D904
            | Self::D905 => Severity::Warning,
            _ => Severity::Error,
        }
    }

    /// What kind of harm it is about.
    pub fn category(self) -> Category {
        match self {
            Self::D901 => Category::DataLoss,
            Self::M104 | Self::D902 | Self::D903 | Self::D904 | Self::D905 => Category::DataRisk,
            Self::F205
            | Self::F206
            | Self::F207
            | Self::P402
            | Self::P403
            | Self::P404
            | Self::A103
            | Self::A105
            | Self::J301
            | Self::J402
            | Self::X306 => Category::Behavior,
            Self::M003 => Category::Housekeeping,
            _ => Category::CodeBreak,
        }
    }
}

impl fmt::Display for PtxCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How much a finding matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    /// Breaks the module or loses data.
    Error,
    /// Changes what the module does, or risks data.
    Warning,
    /// Worth knowing; not caused by the upgrade, or harmless.
    Info,
}

impl Severity {
    /// `error`, `warning` or `info`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
        }
    }
}

/// What kind of harm a finding is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// Code or data files that fail to load or run.
    CodeBreak,
    /// Data the upgrade removes.
    DataLoss,
    /// Data that needs converting or checking.
    DataRisk,
    /// Code that runs but may do something else.
    Behavior,
    /// Code or files left behind that no longer do anything.
    Housekeeping,
}

impl Category {
    /// A stable name, such as `code_break`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CodeBreak => "code_break",
            Self::DataLoss => "data_loss",
            Self::DataRisk => "data_risk",
            Self::Behavior => "behavior",
            Self::Housekeeping => "housekeeping",
        }
    }
}

/// Why Pontix reports a finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Basis {
    /// Where core declares what changed.
    Core(CoreBasis),
    /// An Odoo rule that differs between the versions, cited from Odoo's
    /// source.
    Rule(&'static str),
    /// Core has what is referred to in neither version: the reference was
    /// broken before the upgrade.
    NotInCore,
}

/// Where core declares what changed: in the source version, the target
/// version, or both. Never neither.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreBasis {
    before: Option<Location>,
    after: Option<Location>,
}

impl CoreBasis {
    /// `None` when neither location is known: that is no evidence.
    pub fn new(before: Option<Location>, after: Option<Location>) -> Option<Self> {
        (before.is_some() || after.is_some()).then_some(Self { before, after })
    }

    /// In the source version.
    pub fn before(&self) -> Option<&Location> {
        self.before.as_ref()
    }

    /// In the target version; `None` when it is gone.
    pub fn after(&self) -> Option<&Location> {
        self.after.as_ref()
    }
}

/// What the module should probably refer to instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// The likely new name, such as `sale.order.line.tax_ids`.
    pub rename_to: String,
    /// How strongly the evidence points to it.
    pub confidence: Confidence,
}

/// One thing the upgrade breaks or changes for a module, with every place
/// it shows up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The PTX code.
    pub code: PtxCode,
    /// How much it matters.
    pub severity: Severity,
    /// What kind of harm.
    pub category: Category,
    /// The module affected: a module being upgraded, or the core module
    /// whose data changes.
    pub module: ModuleName,
    /// What it is about, such as `sale.order.line.tax_id`.
    pub subject: String,
    /// One sentence for people.
    pub message: String,
    /// Every place it shows up, in file and line order.
    pub locations: Vec<Location>,
    /// Why it is reported.
    pub basis: Basis,
    /// What to use instead, when Pontix suspects a rename.
    pub suggestion: Option<Suggestion>,
}
