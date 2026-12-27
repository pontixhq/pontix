//! What the core changes do to data already in a database: columns and
//! tables dropped, selection keys removed, stored types changed. These apply
//! wherever the core module is installed, custom code or not.

use std::collections::BTreeMap;

use pontix_core::resolve::model_name;
use pontix_core::storage::storage;
use pontix_core::{
    Change, ChangeSet, Confidence, FieldName, Location, ModelBase, ModelName, ModuleName, Rename,
};
use pontix_index::registry::{self, ModelView};
use pontix_index::{Addons, Installation};

use crate::{Evidence, Issue, Problem, Renamed, Since, defining};

/// `target` holds every module of the target's folders, installed or not.
pub(crate) fn check(
    changes: &ChangeSet,
    core: &Installation<'_>,
    target: &Addons,
    upgrading: &[ModuleName],
) -> Vec<Issue> {
    let models = registry::models(core);
    // A copy of a module being upgraded proves nothing about core.
    let names = |found: BTreeMap<&ModuleName, &Location>| -> Vec<ModuleName> {
        found
            .into_keys()
            .filter(|name| !upgrading.contains(name))
            .cloned()
            .collect()
    };
    let mut issues = Vec::new();
    for change in &changes.changes {
        let (model, before, after, problem) = match change {
            Change::FieldRemoved {
                model,
                field,
                storage,
                before,
            } if storage.holds_data() == Some(true) => {
                let renamed = renamed_field(changes, model, field);
                let problem = Problem::DataGone {
                    model: model.clone(),
                    field: Some(field.clone()),
                    storage: *storage,
                    // Under its new name it is still in core.
                    elsewhere: if renamed.is_some() {
                        Vec::new()
                    } else {
                        names(declaring(target, model, field))
                    },
                    renamed,
                };
                (model, before, None, problem)
            }
            Change::FieldStorageChanged {
                model,
                field,
                from,
                to,
                before,
                after,
            } if from.holds_data() == Some(true) && to.holds_data() == Some(false) => {
                let problem = Problem::DataGone {
                    model: model.clone(),
                    field: Some(field.clone()),
                    storage: *from,
                    renamed: None,
                    elsewhere: Vec::new(),
                };
                (model, before, Some(after), problem)
            }
            Change::ModelRemoved {
                model,
                had_table: Some(true),
                before,
            } => {
                let renamed = renamed_model(changes, model);
                // One that moved to another module kept its name.
                let elsewhere = names(defining(target, model));
                let problem = Problem::DataGone {
                    model: model.clone(),
                    field: None,
                    storage: pontix_core::Storage::Column,
                    renamed: renamed.filter(|_| elsewhere.is_empty()),
                    elsewhere,
                };
                (model, before, None, problem)
            }
            Change::SelectionKeysRemoved {
                model,
                field,
                keys,
                storage,
                before,
                after,
            } if storage.holds_data() == Some(true) => {
                let problem = Problem::SelectionKeysGone {
                    model: model.clone(),
                    field: field.clone(),
                    keys: keys.clone(),
                };
                (model, before, Some(after), problem)
            }
            Change::FieldTypeChanged {
                model,
                field,
                from,
                to,
                storage,
                before,
                after,
            } if storage.holds_data() == Some(true) => {
                let problem = Problem::StoredTypeChanged {
                    model: model.clone(),
                    field: field.clone(),
                    from: from.clone(),
                    to: to.clone(),
                };
                (model, before, Some(after), problem)
            }
            _ => continue,
        };
        // Rows of a transient model are cleaned up by Odoo anyway.
        if transient(&models, model) {
            continue;
        }
        let Some(module) = owner(core, before) else {
            continue;
        };
        issues.push(Issue {
            module,
            at: before.clone(),
            problem,
            since: Since::Upgrade,
            evidence: Evidence {
                before: Some(before.clone()),
                after: after.cloned(),
                rule: None,
            },
        });
    }
    issues
}

type RenamedData = Renamed<(ModelName, Option<FieldName>)>;

/// Where the field's data probably goes. A low rename is a hint, no reason
/// to expect the data there.
pub(crate) fn renamed_field(
    changes: &ChangeSet,
    model: &ModelName,
    field: &FieldName,
) -> Option<RenamedData> {
    changes.renames.iter().find_map(|rename| match rename {
        Rename::Field {
            model: from_model,
            from,
            to_model,
            to,
            confidence,
            ..
        } if from_model == model && from == field && *confidence > Confidence::Low => {
            Some(Renamed {
                to: (to_model.clone(), Some(to.clone())),
                confidence: *confidence,
            })
        }
        _ => None,
    })
}

/// The model that probably continues `model`.
pub(crate) fn renamed_model(changes: &ChangeSet, model: &ModelName) -> Option<RenamedData> {
    changes.renames.iter().find_map(|rename| match rename {
        Rename::Model {
            from,
            to,
            confidence,
            ..
        } if from == model => Some(Renamed {
            to: (to.clone(), None),
            confidence: *confidence,
        }),
        _ => None,
    })
}

/// The modules that declare a stored field `field` on `model`, each with
/// where.
pub(crate) fn declaring<'a>(
    addons: &'a Addons,
    model: &ModelName,
    field: &FieldName,
) -> BTreeMap<&'a ModuleName, &'a Location> {
    let mut found = BTreeMap::new();
    for module in &addons.modules {
        for def in &module.models {
            if *model_name(def, addons.version) != *model {
                continue;
            }
            for declared in def.fields.iter().filter(|declared| declared.name == *field) {
                if storage(&declared.field_type, &declared.attrs, Some(true)).holds_data()
                    == Some(true)
                {
                    found.entry(&module.name).or_insert(&declared.location);
                }
            }
        }
    }
    found
}

fn transient(models: &BTreeMap<ModelName, ModelView<'_>>, model: &ModelName) -> bool {
    models
        .get(model)
        .is_some_and(|view| view.base == ModelBase::Transient)
}

/// The core module whose directory holds `location`.
fn owner(core: &Installation<'_>, location: &Location) -> Option<ModuleName> {
    core.modules
        .iter()
        .filter(|module| location.file.starts_with(&module.path))
        .max_by_key(|module| module.path.as_os_str().len())
        .map(|module| module.name.clone())
}
