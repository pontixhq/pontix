//! Core data types for Pontix.
//!
//! This crate will hold the shared vocabulary of the project: symbols extracted
//! from Odoo code (models, fields, methods, views, XML ids), the changes between
//! two Odoo versions, and the findings reported to users (PTX codes).
#![forbid(unsafe_code)]

pub mod arch;
pub mod change;
pub mod code;
pub mod data;
pub mod diagnostic;
pub mod field_type;
pub mod finding;
pub mod js;
pub mod manifest;
pub mod resolve;
pub mod storage;
pub mod symbol;
pub mod version;

pub use arch::Element;
pub use change::{Change, ChangeSet, Confidence, Evidence, Rename};
pub use code::{CodeRef, CodeRoot, CodeUse, ConfigKind, Records, Returned};
pub use data::{
    ArchField, DataFile, KeyValue, Precision, Record, RefKind, Report, ServerCode, View, XmlRef,
};
pub use diagnostic::{Diagnostic, DiagnosticKind};
pub use field_type::FieldType;
pub use finding::{Basis, Category, CoreBasis, Finding, PtxCode, Severity, Suggestion};
pub use js::{Imported, JsClass, JsExports, JsFile, JsImport, JsPatch, OwlTemplate};
pub use manifest::{AssetDirective, AssetEntry, AutoInstall, Manifest, ModuleName};
pub use resolve::ModelKind;
pub use storage::Storage;
pub use symbol::{
    ApiDecorator, Delegation, FieldAttrs, FieldDef, FieldName, FieldPaths, Inherit, Location,
    MethodDef, ModelBase, ModelDef, ModelName, Written,
};
pub use version::OdooVersion;

/// Version of the Pontix core crate.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::VERSION;

    #[test]
    fn version_is_set() {
        assert!(!VERSION.is_empty());
    }
}
