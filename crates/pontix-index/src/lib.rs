//! Finds Odoo modules in addons paths, reads what Odoo would load from them,
//! and works out which modules an installation holds and in what order.
//!
//! Only files Odoo actually imports are read: the chain of imports starting
//! at each module's `__init__.py`. A Python file that nothing imports never
//! runs in Odoo, so its models are not indexed either.
//!
//! Inputs are untrusted. Files are parsed, never executed; paths that leave
//! the addons path through a symbolic link are not followed; files over
//! [`MAX_FILE_SIZE`] are not read.
#![forbid(unsafe_code)]

pub mod assets;
mod bases;
mod effective;
mod files;
mod framework;
mod install;
mod load;
pub mod registry;
mod scan;
mod test_bases;
pub mod views;

pub use assets::{Assets, Resolved, TemplateLookup};
pub use files::MAX_FILE_SIZE;
pub use framework::{Api, Framework, Lookup, framework};
pub use install::{InstallOptions, Installation, ModelRef, install, install_with};
pub use scan::{AddonImport, Addons, Bound, Module, ScanOptions, scan, scan_with};
pub use views::{Located, SCHEMA_VIEW_TYPES, Views, locate, specs, view_schemas};
