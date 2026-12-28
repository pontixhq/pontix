//! What the port of a module does to the data its old version stored: fields
//! and models the port no longer has or stores, fields of another type or
//! that point to another model, and selection keys it no longer accepts.
//! Odoo's upgrade scripts know nothing of these modules, so only a script of
//! the port itself can move the data.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use pontix_core::resolve::{model_kind, model_name};
use pontix_core::{
    Change, ChangeSet, Confidence, DiagnosticKind, FieldDef, FieldName, FieldType, Location,
    ModelBase, ModelKind, ModelName, ModuleName, OdooVersion, Rename, Storage, Written,
};
use pontix_index::registry::{ModelView, models};
use pontix_index::{Addons, InstallOptions, Installation, MAX_FILE_SIZE, Module, install_with};

use crate::{Evidence, Issue, PortLoss, Problem, Scan, Since, behind_gone, data, derived};

/// What the ports do to stored data, and what could not be told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ported {
    /// The issues, with every change between the modules and their ports.
    pub scan: Scan,
    /// What is worth knowing besides, by module.
    pub notes: Vec<(ModuleName, String)>,
}

/// Data a module stores that its port no longer keeps as it was.
struct Lost<'c> {
    module: ModuleName,
    model: &'c ModelName,
    field: Option<&'c FieldName>,
    at: Location,
    before: &'c Location,
    after: Option<&'c Location>,
    loss: PortLoss,
}

/// Compares the modules in `compared`, as `source` holds them, with their
/// ports, `ported`: the target's addons with the ports in place of the old
/// modules. `upgrading` names every module being upgraded, and `in_port`
/// those that have a port.
///
/// Data a migration script names is not an issue but a note: Pontix does
/// not check what the script does with it.
pub fn compare_port(
    source: &Addons,
    ported: &Addons,
    upgrading: &[ModuleName],
    in_port: &[ModuleName],
    compared: &[ModuleName],
) -> Ported {
    let options = InstallOptions {
        upgrading,
        ..InstallOptions::default()
    };
    let before = install_with(source, upgrading, &options);
    let requested: Vec<ModuleName> = upgrading
        .iter()
        .cloned()
        .chain(behind_gone(&before, ported))
        .collect();
    let after = install_with(ported, &requested, &options);
    let changes = pontix_diff::diff(&before, &after);
    let views = models(&before);
    let old_modules: Vec<&Module> = before
        .modules
        .iter()
        .copied()
        .filter(|module| compared.contains(&module.name))
        .collect();
    let lost: Vec<Lost<'_>> = changes
        .changes
        .iter()
        .flat_map(|change| match change {
            Change::SelectionKeysRemoved { .. } => {
                lost_keys(change, &views, &before, &old_modules, source.version)
            }
            _ => lost(change, &changes, &views, &old_modules, source.version),
        })
        .collect();

    let mut issues = Vec::new();
    let mut notes = Vec::new();
    for name in compared {
        let mut note = |text: String| notes.push((name.clone(), text));
        if !in_port.contains(name) {
            note("not in the --ported folders: its data is not compared".to_string());
            continue;
        }
        let named = |modules: &[&Module]| modules.iter().any(|module| module.name == *name);
        if !named(&before.modules) || !named(&after.modules) {
            note("not installable as it is or in its port: its data is not compared".to_string());
            continue;
        }
        let (Some(old), Some(new)) = (module(source, name), module(ported, name)) else {
            continue;
        };
        // Classes Pontix cannot read would look gone.
        if let Some(file) = unreadable(ported, new) {
            note(format!(
                "Pontix cannot read {file} of its port: its data is not compared"
            ));
            continue;
        }
        let scripts = scripts((old, source.version), (new, ported.version));
        let mut handled: Vec<String> = Vec::new();
        for lost in lost.iter().filter(|lost| lost.module == *name) {
            if kept_as_written(new, lost, ported.version) {
                continue;
            }
            let naming: Vec<&Script> = scripts
                .iter()
                .filter(|script| script.names(lost.model, lost.field))
                .collect();
            if naming.iter().any(|script| script.runs) {
                handled.push(match lost.field {
                    Some(field) => format!("{}.{field}", lost.model),
                    None => lost.model.to_string(),
                });
                continue;
            }
            let (renamed, elsewhere) = match (lost.field, &lost.loss) {
                (Some(field), PortLoss::ColumnDropped | PortLoss::LeftBehind) => {
                    let declaring = data::declaring(ported, lost.model, field);
                    (
                        data::renamed_field(&changes, lost.model, field),
                        declaring.into_keys().cloned().collect(),
                    )
                }
                (None, _) => (data::renamed_model(&changes, lost.model), Vec::new()),
                _ => (None, Vec::new()),
            };
            issues.push(Issue {
                module: name.clone(),
                at: lost.at.clone(),
                problem: Problem::PortLosesData {
                    model: lost.model.clone(),
                    field: lost.field.cloned(),
                    loss: lost.loss.clone(),
                    renamed,
                    elsewhere,
                    idle_script: naming.first().map(|script| script.path.clone()),
                },
                since: Since::Upgrade,
                evidence: Evidence {
                    before: Some(lost.before.clone()),
                    after: lost.after.cloned(),
                    rule: None,
                },
            });
        }
        if !handled.is_empty() {
            handled.sort();
            handled.dedup();
            note(format!(
                "{} changed in the port and named in its migration scripts: Pontix does not check what they do with the data",
                handled.join(", ")
            ));
        }
    }
    issues.sort_by(|a, b| {
        (&a.module, &a.at.file, a.at.line).cmp(&(&b.module, &b.at.file, b.at.line))
    });
    Ported {
        scan: Scan { issues, changes },
        notes,
    }
}

/// What `change` loses of the data `modules` store. Core's own data is the
/// business of Odoo's upgrade scripts; a field core adds to a model of the
/// module is not, as they do not know that model.
fn lost<'c>(
    change: &'c Change,
    changes: &ChangeSet,
    views: &'c BTreeMap<ModelName, ModelView<'_>>,
    modules: &[&Module],
    version: OdooVersion,
) -> Vec<Lost<'c>> {
    let holds = |storage: Storage| storage.holds_data() == Some(true);
    let (model, field, before, after, loss) = match change {
        Change::ModelRemoved {
            model,
            had_table: Some(true),
            before,
        } => (model, None, before, None, PortLoss::Model),
        Change::FieldRemoved {
            model,
            field,
            storage,
            before,
        } if holds(*storage) => {
            // Odoo drops the column of a field no module declares any more,
            // and nothing else (`ir.model.data`, `_process_end`).
            let loss = match storage {
                Storage::Column => PortLoss::ColumnDropped,
                _ => PortLoss::LeftBehind,
            };
            (model, Some(field), before, None, loss)
        }
        Change::FieldStorageChanged {
            model,
            field,
            from,
            to: Storage::NotStored,
            before,
            after,
        } if holds(*from) => (model, Some(field), before, Some(after), PortLoss::NotStored),
        Change::FieldTypeChanged {
            model,
            field,
            from,
            to,
            storage,
            before,
            after,
        } if holds(*storage) && !keeps_values(from, to) => {
            let loss = PortLoss::Retyped {
                from: from.clone(),
                to: to.clone(),
            };
            (model, Some(field), before, Some(after), loss)
        }
        // With another type as well, that is what the finding says.
        Change::FieldComodelChanged {
            model,
            field,
            from,
            to,
            before,
            after,
        } if !retyped(changes, model, field) => {
            let whole = views
                .get(model)
                .and_then(|view| Some((view, view.field(field)?)));
            let Some((view, whole)) = whole.filter(|(view, whole)| holds(view.storage(whole)))
            else {
                return Vec::new();
            };
            let many = view.storage(whole) == Storage::RelationTable;
            let loss = PortLoss::Repointed {
                from: from.clone(),
                to: to.clone(),
                many,
                // A model that only took another name keeps its ids, once
                // its table is renamed. A relation table is named after both
                // models, so it has to be renamed too.
                continued: !many && continues(changes, from, to),
            };
            (model, Some(field), before, Some(after), loss)
        }
        _ => return Vec::new(),
    };
    let Some(view) = views.get(model) else {
        return Vec::new();
    };
    // Rows of a transient model are cleaned up by Odoo anyway.
    if view.base == ModelBase::Transient {
        return Vec::new();
    }
    let holding = |at: &Location| {
        modules
            .iter()
            .find(|module| at.file.starts_with(&module.path))
    };
    // The module that defines the model, not one that only extends it.
    let owner = modules.iter().find(|module| {
        module.models.iter().any(|def| {
            model_kind(def, version) != ModelKind::Extension && *model_name(def, version) == *model
        })
    });
    let found = |module: &Module, field, at: &Location, before, after, loss| Lost {
        module: module.name.clone(),
        model,
        field,
        at: at.clone(),
        before,
        after,
        loss,
    };
    if let Some(field) = field {
        let Some(module) = holding(before).or(owner) else {
            return Vec::new();
        };
        let declared = declarations(module, model, field, version);
        let params: Vec<_> = declared
            .iter()
            .flat_map(|field| field.params.clone())
            .collect();
        if view
            .field(field)
            .is_some_and(|whole| derived(&whole.attrs, &params))
        {
            return Vec::new();
        }
        let at = match (holding(before), declared.last()) {
            (Some(_), _) => before,
            (None, Some(field)) => &field.location,
            (None, None) => &view.first,
        };
        return vec![found(module, Some(field), at, before, after, loss)];
    }
    // The model's own fields go with it; those other modules add to it are
    // theirs to save.
    let fields = view.fields.iter().filter_map(|(name, field)| {
        let module = holding(field.first)?;
        let mine = owner.is_some_and(|owner| owner.name == module.name);
        let declared = module.models.iter().find_map(|def| {
            (*model_name(def, version) == *model)
                .then(|| def.field(name.as_str()))
                .flatten()
        })?;
        let stored = holds(view.storage(field)) && !derived(&field.attrs, &declared.params);
        (stored && !mine).then(|| {
            let loss = PortLoss::LeftBehind;
            found(module, Some(name), field.first, field.first, None, loss)
        })
    });
    let own = owner.map(|module| found(module, None, before, before, None, loss));
    own.into_iter().chain(fields).collect()
}

/// Whether the port still declares the field as the old module did, so that
/// another module, core's for one, is what changes it.
fn kept_as_written(port: &Module, lost: &Lost<'_>, version: OdooVersion) -> bool {
    let Some(field) = lost.field else {
        return false;
    };
    let declared = declarations(port, lost.model, field, version);
    declared.iter().any(|def| match &lost.loss {
        PortLoss::Retyped { from, .. } => def.field_type == *from,
        PortLoss::Repointed { from, .. } => def.comodel.as_ref() == Some(from),
        PortLoss::Keys(keys) => keys.iter().all(|key| brings(def, key)),
        _ => false,
    })
}

/// Whether the declaration lists the selection key.
pub(crate) fn brings(def: &FieldDef, key: &String) -> bool {
    [&def.attrs.selection, &def.attrs.selection_add]
        .into_iter()
        .any(|written| matches!(written, Written::Value(keys) if keys.contains(key)))
}

fn retyped(changes: &ChangeSet, model: &ModelName, field: &FieldName) -> bool {
    changes.changes.iter().any(|change| {
        matches!(change, Change::FieldTypeChanged { model: m, field: f, .. } if m == model && f == field)
    })
}

/// Whether `to` is probably `from` under another name.
fn continues(changes: &ChangeSet, from: &ModelName, to: &ModelName) -> bool {
    changes.renames.iter().any(|rename| {
        matches!(rename, Rename::Model { from: old, to: new, merged: false, confidence, .. }
            if old == from && new == to && *confidence > Confidence::Low)
    })
}

/// The selection keys each of `modules` brought, to a field of its own or of
/// another module, that no module accepts any more. Those core had too are
/// core's.
fn lost_keys<'c>(
    change: &'c Change,
    views: &BTreeMap<ModelName, ModelView<'_>>,
    before: &Installation<'_>,
    modules: &[&Module],
    version: OdooVersion,
) -> Vec<Lost<'c>> {
    let Change::SelectionKeysRemoved {
        model,
        field,
        keys,
        storage,
        before: at,
        after,
    } = change
    else {
        return Vec::new();
    };
    let kept = views
        .get(model)
        .filter(|view| storage.holds_data() == Some(true) && view.base != ModelBase::Transient);
    let Some(whole) = kept.and_then(|view| view.field(field)) else {
        return Vec::new();
    };
    let brought = |module: &Module, key: &String| {
        declarations(module, model, field, version)
            .into_iter()
            .any(|def| brings(def, key))
    };
    let ours = |module: &Module| modules.iter().any(|ours| ours.name == module.name);
    modules
        .iter()
        .filter_map(|module| {
            let lost: Vec<String> = keys
                .iter()
                .filter(|key| {
                    brought(module, key)
                        && !before
                            .modules
                            .iter()
                            .any(|other| !ours(other) && brought(other, key))
                })
                .cloned()
                .collect();
            let declared = declarations(module, model, field, version);
            let params: Vec<_> = declared.iter().flat_map(|def| def.params.clone()).collect();
            if lost.is_empty() || derived(&whole.attrs, &params) {
                return None;
            }
            Some(Lost {
                module: module.name.clone(),
                model,
                field: Some(field),
                at: declared.last()?.location.clone(),
                before: at,
                after: Some(after),
                loss: PortLoss::Keys(lost),
            })
        })
        .collect()
}

/// Every declaration of the field in the module.
pub(crate) fn declarations<'a>(
    module: &'a Module,
    model: &ModelName,
    field: &FieldName,
    version: OdooVersion,
) -> Vec<&'a FieldDef> {
    module
        .models
        .iter()
        .filter(|def| *model_name(def, version) == *model)
        .filter_map(|def| def.field(field.as_str()))
        .collect()
}

fn module<'a>(addons: &'a Addons, name: &ModuleName) -> Option<&'a Module> {
    addons.modules.iter().find(|module| module.name == *name)
}

/// The first Python file of the module Pontix could not read, relative to
/// the folder the module is in.
fn unreadable(addons: &Addons, module: &Module) -> Option<String> {
    let found = addons.diagnostics.iter().find(|diagnostic| {
        matches!(
            diagnostic.kind,
            DiagnosticKind::SyntaxError
                | DiagnosticKind::UnreadableFile
                | DiagnosticKind::FileTooLarge
                | DiagnosticKind::OutsideRoot
                | DiagnosticKind::UnresolvedImport
        ) && diagnostic.location.file.starts_with(&module.path)
    })?;
    let folder = module.path.parent().unwrap_or(&module.path);
    let file = found.location.file.strip_prefix(folder).ok()?;
    Some(file.to_string_lossy().replace('\\', "/"))
}

/// Whether every value of `from` reads the same as `to`, once Odoo has cast
/// the column (`Field._convert_db_column`).
fn keeps_values(from: &FieldType, to: &FieldType) -> bool {
    use FieldType::{Char, Float, Integer, Monetary, Selection, Text};
    matches!(
        (from, to),
        (Char | Selection | Text, Char | Text) | (Integer | Float | Monetary, Float | Monetary)
    )
}

/// A migration script of the port.
struct Script {
    /// Its path in the module, such as `migrations/19.0.1.0.0/pre-x.py`.
    path: String,
    text: String,
    /// Whether Odoo runs it on this update.
    runs: bool,
}

impl Script {
    /// Whether it names the field, or the model or its table, as a word.
    fn names(&self, model: &ModelName, field: Option<&FieldName>) -> bool {
        let word = |name: &str, dots: bool| {
            self.text
                .split(|c: char| !(c.is_alphanumeric() || c == '_' || (dots && c == '.')))
                .any(|word| word == name)
        };
        match field {
            Some(field) => word(field.as_str(), false),
            None => word(model.as_str(), true) || word(&model.as_str().replace('.', "_"), false),
        }
    }
}

/// The Python files under the port's `migrations/` and `upgrades/`, and
/// which of them Odoo runs when `old` is updated to `new`
/// (`odoo/modules/migration.py`, `MigrationManager`): a `pre-`, `post-` or
/// `end-` file, in a folder for a version up to the port's own.
fn scripts(old: (&Module, OdooVersion), new: (&Module, OdooVersion)) -> Vec<Script> {
    let adapted = |(module, version): (&Module, OdooVersion)| {
        version
            .adapt_module_version(module.manifest.version.as_deref().unwrap_or("1.0"))
            .filter(|adapted| version.is_own_series(adapted))
    };
    let (installed, current) = (adapted(old), adapted(new));
    let (new, version) = new;
    let mut found = Vec::new();
    for dir in ["migrations", "upgrades"] {
        for folder in entries(&new.path.join(dir)) {
            let folder_runs = runs(&folder, version, installed.as_deref(), current.as_deref());
            for name in entries(&new.path.join(dir).join(&folder)) {
                let file = new.path.join(dir).join(&folder).join(&name);
                // Not through a link, as for every other file Pontix reads.
                let readable = name.ends_with(".py")
                    && fs::symlink_metadata(&file)
                        .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_FILE_SIZE);
                if !readable {
                    continue;
                }
                let Ok(bytes) = fs::read(&file) else {
                    continue;
                };
                let stage = ["pre-", "post-", "end-"];
                found.push(Script {
                    path: format!("{dir}/{folder}/{name}"),
                    text: String::from_utf8_lossy(&bytes).into_owned(),
                    runs: folder_runs && stage.iter().any(|stage| name.starts_with(stage)),
                });
            }
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

fn entries(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect()
}

/// Whether Odoo runs the scripts of a version folder on an update from
/// `installed` to `current`. A version it would not accept is `None`: Odoo
/// skips the module until it is right, so the scripts are taken to run.
fn runs(
    folder: &str,
    version: OdooVersion,
    installed: Option<&str>,
    current: Option<&str>,
) -> bool {
    if folder == "0.0.0" {
        return true;
    }
    let Some(full) = version
        .adapt_module_version(folder)
        .filter(|full| version.is_own_series(full))
    else {
        return false;
    };
    let (Some(installed), Some(current)) = (installed, current) else {
        return true;
    };
    let (installed, full_parts, current) = (parts(installed), parts(&full), parts(current));
    if full == folder {
        full_parts <= current
    } else {
        // Without the series in its name, only the module's own part counts.
        installed[2..] < full_parts[2..] && full_parts[2..] <= current[2..]
    }
}

/// A version's numbers, without the zeros at its end that do not count.
fn parts(version: &str) -> Vec<u32> {
    let mut parts: Vec<u32> = version
        .split('.')
        .map(|part| part.trim().parse().unwrap_or(0))
        .collect();
    while parts.len() > 2 && parts.last() == Some(&0) {
        parts.pop();
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripts_run_up_to_the_version_of_the_module() {
        let run = |folder: &str| {
            let (installed, current) = (Some("18.0.1.2.0"), Some("19.0.2.0.0"));
            runs(folder, OdooVersion::V19, installed, current)
        };
        for folder in [
            "0.0.0",
            "19.0.1.0.0",
            "19.0.2.0",
            "19.0.2.0.0",
            "1.3.0",
            "2.0",
        ] {
            assert!(run(folder), "{folder}");
        }
        // Another series, above the module's version, already run before the
        // upgrade, or no version at all.
        for folder in ["18.0.1.1.0", "19.0.2.0.1", "2.1.0", "1.2.0", "1.0", "tests"] {
            assert!(!run(folder), "{folder}");
        }
        // A manifest version Odoo refuses: it runs once that is fixed.
        assert!(runs(
            "19.0.9.0.0",
            OdooVersion::V19,
            Some("18.0.1.0.0"),
            None
        ));
    }

    #[test]
    fn a_script_names_a_model_by_its_name_or_table() {
        let script = |text: &str| Script {
            path: String::new(),
            text: text.to_string(),
            runs: true,
        };
        let model = ModelName::new("my.log");
        assert!(script("ALTER TABLE my_log RENAME TO x").names(&model, None));
        assert!(script("env['my.log']").names(&model, None));
        assert!(!script("env['my.log.line'], my_log_line").names(&model, None));
        let field = FieldName::new("x_code");
        assert!(script("SELECT p.x_code FROM p").names(&model, Some(&field)));
        assert!(!script("x_code_id, my.log").names(&model, Some(&field)));
    }
}
