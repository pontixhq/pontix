//! Module manifests (`__manifest__.py`), as written.
//!
//! Odoo's defaults and rules (for example an empty `depends` meaning `base`)
//! are not applied here: they depend on the target version, so the indexer
//! applies them.

use std::fmt;
use std::num::NonZeroU32;

/// Technical name of an Odoo module: its directory name, for example
/// `sale_stock`. Not the human-readable `name` in the manifest.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModuleName(String);

impl ModuleName {
    /// Wraps a module's technical name.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The name as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ModuleName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// `auto_install` as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AutoInstall {
    /// `False`, or not written: installed only on request.
    #[default]
    No,
    /// `True`: installed once every module in `depends` is installed.
    WithAllDepends,
    /// A list: installed once these modules (a subset of `depends`) are installed.
    When(Vec<ModuleName>),
}

/// The manifest keys Pontix reads, exactly as written.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest {
    /// `name`: the human-readable title.
    pub name: Option<String>,
    /// `version`, for example `19.0.1.0.0` or the short form `1.0`.
    pub version: Option<String>,
    /// The line `version` is written on.
    pub version_line: Option<NonZeroU32>,
    /// `depends`, in declaration order.
    pub depends: Vec<ModuleName>,
    /// `data`: data files relative to the module directory, in load order.
    pub data: Vec<String>,
    /// `demo`: demo data files, loaded after `data` when demo data is on.
    pub demo: Vec<String>,
    /// `installable`; `None` when not written.
    pub installable: Option<bool>,
    /// `auto_install`.
    pub auto_install: AutoInstall,
    /// `external_dependencies["python"]`: Python requirements, as written.
    pub external_python: Vec<String>,
    /// `countries`: country codes, as written. An `auto_install` module with
    /// countries is only installed for a company in one of them.
    pub countries: Vec<String>,
    /// `assets`, bundle by bundle, in order. Entries Odoo would not read
    /// the same way are left out.
    pub assets: Vec<AssetEntry>,
    /// The bundles `assets` lists, empty ones included.
    pub asset_bundles: Vec<String>,
}

/// One entry of a manifest's `assets`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetEntry {
    /// The bundle it is listed under: `web.assets_backend`.
    pub bundle: String,
    /// The line the bundle key is written on.
    pub bundle_line: NonZeroU32,
    /// What it does to the bundle.
    pub directive: AssetDirective,
    /// The file path or glob it adds, prepends or removes, or the bundle it
    /// includes.
    pub path: String,
    /// For `before`, `after` and `replace`: the path it places relative to.
    pub target: Option<String>,
    /// The line the entry is written on.
    pub line: NonZeroU32,
}

/// The directives of `ir.asset` (`odoo/addons/base/models/ir_asset.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetDirective {
    /// A plain path: appended.
    Append,
    /// `('prepend', path)`.
    Prepend,
    /// `('include', bundle)`.
    Include,
    /// `('remove', path)`.
    Remove,
    /// `('before', target, path)`.
    Before,
    /// `('after', target, path)`.
    After,
    /// `('replace', target, path)`.
    Replace,
}
