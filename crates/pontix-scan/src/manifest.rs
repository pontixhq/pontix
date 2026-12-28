//! What the modules being upgraded need from their own manifest and files to
//! load at all in the target version.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::num::NonZeroU32;
use std::path::Path;

use pontix_core::{AssetDirective, DiagnosticKind, Location, ModuleName, OdooVersion};
use pontix_index::{AddonImport, Addons, Bound};

use crate::{Evidence, Issue, Problem, Since};

/// Odoo treats a module whose version is of another series as not
/// installable, with only a log warning.
const VERSION_RULE: &str = "odoo/modules/module.py, adapt_version and the installable check";

/// The manifest file names Odoo reads.
const MANIFEST_RULE: &str = "odoo/modules/module.py, MANIFEST_NAMES";

/// Odoo runs a module's migration scripts only for versions above the one
/// installed, up to the one being installed.
const MIGRATION_RULE: &str =
    "odoo/modules/migration.py, MigrationManager.migrate_module, compare()";

/// An import that finds nothing raises when the file runs.
const IMPORT_RULE: &str = "Python import system: ImportError";

/// Odoo raises when a `before`, `after`, `replace` or `remove` entry names
/// a file the bundle does not have, and skips files that are not there.
const ASSET_RULE: &str = "odoo/addons/base/models/ir_asset.py, AssetPaths.index and remove";

/// The extensions Odoo treats as assets (`odoo/tools/constants.py`): a
/// `before`, `after` or `replace` whose target has another one is skipped.
const ASSET_EXTENSIONS: &[&str] = &["js", "css", "scss", "sass", "less", "xml"];

/// Odoo reads a manifest with `ast.literal_eval`.
const LITERAL_RULE: &str = "odoo/modules/module.py, load_manifest (ast.literal_eval)";

pub(crate) fn check(source: &Addons, target: &Addons, upgrading: &[ModuleName]) -> Vec<Issue> {
    let mut issues = assets(source, target, upgrading);
    for module in &source.modules {
        if !upgrading.contains(&module.name) {
            continue;
        }
        let at = Location::new(&module.manifest_path, NonZeroU32::MIN);
        let in_target = target.modules.iter().any(|found| found.name == module.name);
        let manifest_file = module
            .manifest_path
            .file_name()
            .and_then(|name| name.to_str());
        if !in_target && manifest_file == Some("__openerp__.py") {
            issues.push(issue(
                &module.name,
                &at,
                Problem::ManifestFileIgnored,
                MANIFEST_RULE,
            ));
            continue;
        }
        let (current, earlier): (Vec<String>, Vec<String>) =
            stale_migrations(&module.path, target.version)
                .into_iter()
                .partition(|version| {
                    source
                        .version
                        .adapt_module_version(version)
                        .is_some_and(|adapted| source.version.is_own_series(&adapted))
                });
        for (versions, may_run) in [(current, true), (earlier, false)] {
            for version in &versions {
                let folder = module.path.join("migrations").join(version);
                let problem = Problem::StaleMigration {
                    versions: versions.clone(),
                    may_run,
                };
                let at = Location::new(folder, NonZeroU32::MIN);
                issues.push(issue(&module.name, &at, problem, MIGRATION_RULE));
            }
        }
        let written = module.manifest.version.as_deref().unwrap_or("1.0");
        let fits = target
            .version
            .adapt_module_version(written)
            .is_some_and(|adapted| target.version.is_own_series(&adapted));
        if !fits {
            let problem = Problem::ManifestVersion {
                written: written.to_string(),
            };
            let at = Location::new(
                &module.manifest_path,
                module.manifest.version_line.unwrap_or(NonZeroU32::MIN),
            );
            issues.push(issue(&module.name, &at, problem, VERSION_RULE));
        }
    }
    let mut bound_names: HashMap<(bool, &ModuleName, &Vec<String>), Option<Bound>> = HashMap::new();
    for module in &source.modules {
        if !upgrading.contains(&module.name) {
            continue;
        }
        for import in &module.addon_imports {
            if resolves(source, import) != Some(true) {
                continue;
            }
            let after = resolves(target, import);
            let dotted = std::iter::once(format!("odoo.addons.{}", import.addon))
                .chain(import.path.iter().cloned())
                .collect::<Vec<_>>()
                .join(".");
            if after == Some(true) {
                // The path is still there: each name it gave must be too.
                if import.names.is_empty() {
                    continue;
                }
                // Many modules import from the same files: each is read once.
                let mut bound = |addons: &Addons, target: bool| {
                    bound_names
                        .entry((target, &import.addon, &import.path))
                        .or_insert_with(|| addons.bound(&import.addon, &import.path))
                        .clone()
                };
                let (Some(before), Some(after)) = (bound(source, false), bound(target, true))
                else {
                    continue;
                };
                for name in &import.names {
                    if before.has(name) == Some(true) && after.has(name) == Some(false) {
                        let problem = Problem::ImportedNameGone {
                            import: dotted.clone(),
                            name: name.clone(),
                            in_tests: import.in_tests,
                        };
                        issues.push(issue(&module.name, &import.location, problem, IMPORT_RULE));
                    }
                }
                continue;
            }
            let problem = Problem::ImportGone {
                import: dotted,
                addon: import.addon.clone(),
                path: import.path.join("."),
                addon_gone: after.is_none(),
                in_tests: import.in_tests,
            };
            issues.push(issue(&module.name, &import.location, problem, IMPORT_RULE));
        }
    }
    for diagnostic in &source.diagnostics {
        let problem = match diagnostic.kind {
            DiagnosticKind::UnrecognizedManifest => Problem::ManifestUnreadable,
            DiagnosticKind::UnresolvedImport => Problem::ImportBroken {
                import: diagnostic.snippet.clone(),
            },
            _ => continue,
        };
        // The module directory: the manifest's, or an ancestor of the file.
        let Some(module) = upgrading.iter().find(|name| {
            diagnostic
                .location
                .file
                .ancestors()
                .any(|dir| dir.file_name().is_some_and(|dir| dir == name.as_str()))
        }) else {
            continue;
        };
        let rule = match problem {
            Problem::ManifestUnreadable => LITERAL_RULE,
            _ => IMPORT_RULE,
        };
        // Broken in the source version as much as in the target one.
        let mut found = issue(module, &diagnostic.location, problem, rule);
        found.since = Since::Before;
        issues.push(found);
    }
    issues
}

/// Whether `import` finds its path in `addons`, the way Python's path finder
/// walks packages and modules; `None` when the addon is not there.
fn resolves(addons: &Addons, import: &AddonImport) -> Option<bool> {
    let module = addons
        .modules
        .iter()
        .find(|found| found.name == import.addon)?;
    let mut dir = module.path.clone();
    for (index, part) in import.path.iter().enumerate() {
        let package = dir.join(part);
        if package.is_dir() {
            dir = package;
        } else {
            // A `.py` file holds no further module.
            return Some(index + 1 == import.path.len() && package.with_extension("py").is_file());
        }
    }
    Some(true)
}

/// Folders under `migrations/` whose version is not of the target series.
/// `0.0.0` runs on every update and is never stale. Only folder names are
/// read, sorted.
fn stale_migrations(module: &Path, version: OdooVersion) -> Vec<String> {
    let Ok(entries) = fs::read_dir(module.join("migrations")) else {
        return Vec::new();
    };
    let mut stale: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| name != "0.0.0")
        .filter(|name| {
            !version
                .adapt_module_version(name)
                .is_some_and(|adapted| version.is_own_series(&adapted))
        })
        .collect();
    stale.sort();
    stale
}

/// What the modules being upgraded do in their manifest's `assets` with core
/// files and bundles the target no longer has. Only what is sure counts: a
/// file of a module that both versions have, other than those being
/// upgraded, that the source has and the target does not; a bundle some
/// such module declares in the source and none in the target. A module gone
/// as a whole is `PTX-M001`'s.
// shortcut: globs are skipped, and a target file is only looked for in its
// module, not in the bundle: one that moved to another bundle still raises
// in Odoo. Expand globs if clients write such targets.
fn assets<'a>(source: &'a Addons, target: &'a Addons, upgrading: &[ModuleName]) -> Vec<Issue> {
    let others = |addons: &'a Addons| -> Vec<&'a pontix_index::Module> {
        let modules = addons.modules.iter();
        modules
            .filter(|module| !upgrading.contains(&module.name))
            .collect()
    };
    let (before, after) = (others(source), others(target));
    let bundles = |modules: &[&pontix_index::Module]| -> HashSet<String> {
        let declared = modules
            .iter()
            .flat_map(|module| &module.manifest.asset_bundles);
        declared.cloned().collect()
    };
    let (had, has) = (bundles(&before), bundles(&after));
    let bundle_gone = |bundle: &str| had.contains(bundle) && !has.contains(bundle);
    // Whether the file is there, for a path into a module of `modules`.
    let file = |modules: &[&pontix_index::Module], path: &str| -> Option<bool> {
        let path = path.trim_start_matches('/');
        if path.contains(['*', '?', '[']) {
            return None;
        }
        let addon = path.split('/').next()?;
        let module = modules
            .iter()
            .find(|module| module.name.as_str() == addon)?;
        Some(module.path.parent()?.join(path).is_file())
    };
    let file_gone =
        |path: &str| file(&before, path) == Some(true) && file(&after, path) == Some(false);
    let mut issues = Vec::new();
    for module in &source.modules {
        if !upgrading.contains(&module.name) {
            continue;
        }
        let at = |line| Location::new(&module.manifest_path, line);
        let mut keys = HashSet::new();
        for entry in &module.manifest.assets {
            let bundle = entry.bundle.clone();
            if bundle_gone(&entry.bundle) && keys.insert(entry.bundle.as_str()) {
                let problem = Problem::AssetBundleGone {
                    bundle: bundle.clone(),
                    included: false,
                };
                issues.push(issue(
                    &module.name,
                    &at(entry.bundle_line),
                    problem,
                    ASSET_RULE,
                ));
            }
            let path = entry.path.clone();
            let problem = match (entry.directive, &entry.target) {
                (AssetDirective::Include, _) if bundle_gone(&entry.path) => {
                    Problem::AssetBundleGone {
                        bundle: path,
                        included: true,
                    }
                }
                (AssetDirective::Append | AssetDirective::Prepend, _) if file_gone(&path) => {
                    Problem::AssetFileGone { bundle, path }
                }
                (AssetDirective::Remove, _) if file_gone(&path) => Problem::AssetTargetGone {
                    bundle,
                    directive: "remove",
                    path,
                },
                (
                    directive @ (AssetDirective::Before
                    | AssetDirective::After
                    | AssetDirective::Replace),
                    Some(placed),
                ) if file_gone(placed) && asset_extension(placed) => Problem::AssetTargetGone {
                    bundle,
                    directive: match directive {
                        AssetDirective::Before => "before",
                        AssetDirective::After => "after",
                        _ => "replace",
                    },
                    path: placed.clone(),
                },
                _ => continue,
            };
            issues.push(issue(&module.name, &at(entry.line), problem, ASSET_RULE));
        }
    }
    issues
}

/// Whether Odoo treats the path as an asset by its extension.
fn asset_extension(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    extension.is_some_and(|extension| ASSET_EXTENSIONS.contains(&extension))
}

fn issue(module: &ModuleName, at: &Location, problem: Problem, rule: &'static str) -> Issue {
    Issue {
        module: module.clone(),
        at: at.clone(),
        problem,
        since: Since::Upgrade,
        evidence: Evidence {
            rule: Some(rule),
            ..Evidence::default()
        },
    }
}
