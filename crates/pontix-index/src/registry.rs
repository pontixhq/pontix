//! One version's models as a whole: every field and method across all the
//! modules that define or extend each model, in load order, and those it
//! gets from the models it inherits from (`_inherit` of another model, such
//! as `mail.thread`). Fields reached through delegation (`_inherits`) are
//! kept apart: they are reachable, but they belong to the other model.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::Installation;
use pontix_core::resolve::model_name;
use pontix_core::storage::{self, Storage};
use pontix_core::{
    Delegation, FieldAttrs, FieldName, FieldType, Location, MethodDef, ModelBase, ModelName,
    ModuleName, View, Written,
};

/// A model as a whole in one version: everything its class definitions
/// declare, and what it reaches through other models.
pub struct ModelView<'a> {
    /// Where the model is first defined.
    pub first: Location,
    /// The `odoo.models` class of the class that defines it.
    pub base: ModelBase,
    /// Whether it has a table: `None` when Pontix cannot tell.
    pub has_table: Option<bool>,
    /// Fields its own definitions declare.
    pub fields: BTreeMap<&'a FieldName, FieldView<'a>>,
    /// Methods its own definitions define.
    pub methods: BTreeMap<&'a str, MethodView<'a>>,
    /// Fields it only has through another model, with where they are
    /// declared. A model that stops inheriting `mail.thread` loses
    /// `message_ids` although none of its own code changed.
    pub inherited_fields: BTreeMap<&'a FieldName, FieldView<'a>>,
    /// Methods it only has through another model, with where they are
    /// defined.
    pub inherited_methods: BTreeMap<&'a str, &'a Location>,
    /// Fields reachable through `_inherits`, as `email` on `res.users`
    /// through `res.partner`. Their changes are reported on that model.
    pub delegated_fields: BTreeMap<&'a FieldName, FieldView<'a>>,
    /// The other models it inherits from.
    pub parents: BTreeSet<ModelName>,
    /// The models it delegates to.
    pub delegates: BTreeSet<ModelName>,
    /// Private attributes its own definitions set, such as
    /// `_transient_max_hours`.
    pub attributes: BTreeSet<&'a str>,
}

impl<'a> ModelView<'a> {
    /// Whether the field can be reached on the model at all: own,
    /// inherited, or through delegation.
    pub fn reaches_field(&self, field: &FieldName) -> bool {
        self.field_location(field).is_some() || self.delegated_fields.contains_key(field)
    }

    /// A field the model has, own or inherited.
    pub fn field(&self, field: &FieldName) -> Option<&FieldView<'a>> {
        self.fields
            .get(field)
            .or_else(|| self.inherited_fields.get(field))
    }

    /// Where a field the model has, own or inherited, is declared.
    pub fn field_location(&self, field: &FieldName) -> Option<&'a Location> {
        self.field(field).map(|view| view.first)
    }

    /// Where a field the model has keeps its values on this model, whose
    /// table decides as much as the field's own arguments.
    pub fn storage(&self, field: &FieldView<'_>) -> Storage {
        storage::storage(field.field_type, &field.attrs, self.has_table)
    }

    /// Whether the model has the method, own or inherited.
    pub fn has_method(&self, method: &str) -> bool {
        self.methods.contains_key(method) || self.inherited_methods.contains_key(method)
    }
}

/// A field as a whole: its first declaration, and what the declarations in
/// load order make of its type, comodel and arguments.
#[derive(Clone)]
pub struct FieldView<'a> {
    /// The module whose definition declares the field first.
    pub owner: &'a ModuleName,
    /// Every module whose definitions declare it. A field is only there
    /// for a module that installs one of them.
    pub modules: BTreeSet<&'a ModuleName>,
    /// The first declaration.
    pub first: &'a Location,
    /// The type of the last declaration, which is the one Odoo keeps.
    pub field_type: &'a FieldType,
    /// Where that last declaration is.
    pub type_at: &'a Location,
    /// The comodel of the last declaration that names one, and where.
    pub comodel: Option<(&'a ModelName, &'a Location)>,
    /// The arguments every declaration writes, merged in load order.
    pub attrs: FieldAttrs,
}

impl FieldView<'_> {
    /// The keys a selection field accepts.
    pub fn selection_keys(&self) -> Written<Vec<String>> {
        storage::selection_keys(&self.attrs)
    }

    /// Adds a later declaration: one of another type replaces the field and
    /// its arguments.
    fn redeclare(&mut self, field_type: &FieldType, attrs: &FieldAttrs) {
        self.attrs = if self.field_type == field_type {
            storage::merge(&self.attrs, attrs)
        } else {
            attrs.clone()
        };
    }
}

/// A method as a whole: its first definition and every module's own.
pub struct MethodView<'a> {
    /// The first definition in load order: the method's own signature.
    pub first: &'a MethodDef,
    /// Each module's definition; a module that defines it twice keeps the
    /// later one, as Python does.
    pub by_module: BTreeMap<&'a ModuleName, &'a MethodDef>,
    /// The modules defining it, in load order.
    pub order: Vec<&'a ModuleName>,
}

impl<'a> MethodView<'a> {
    /// The first definition in load order among the modules `keep` keeps:
    /// the method's signature as those modules see it.
    pub fn first_in(&self, keep: impl Fn(&ModuleName) -> bool) -> Option<&'a MethodDef> {
        self.order
            .iter()
            .find(|module| keep(module))
            .and_then(|module| self.by_module.get(module).copied())
    }
}

/// Every model of the installation, built from its class definitions in
/// load order.
pub fn models<'a>(installation: &Installation<'a>) -> BTreeMap<ModelName, ModelView<'a>> {
    let mut views = BTreeMap::new();
    for (name, definitions) in installation.models() {
        let Some(first) = definitions.first() else {
            continue;
        };
        // The class that defines the model decides its kind; any class may
        // set `_auto` or `_table_query`, and the last one to set `_auto` wins.
        let auto = definitions
            .iter()
            .rev()
            .map(|definition| &definition.def.auto)
            .find(|auto| auto.is_given())
            .unwrap_or(&Written::Absent);
        let table_query = definitions
            .iter()
            .any(|definition| definition.def.table_query);
        let mut view = ModelView {
            first: first.def.location.clone(),
            base: first.def.base,
            has_table: storage::has_table(first.def.base, auto, table_query),
            fields: BTreeMap::new(),
            methods: BTreeMap::new(),
            inherited_fields: BTreeMap::new(),
            inherited_methods: BTreeMap::new(),
            delegated_fields: BTreeMap::new(),
            parents: BTreeSet::new(),
            delegates: BTreeSet::new(),
            attributes: BTreeSet::new(),
        };
        for definition in &definitions {
            view.parents.extend(
                definition
                    .def
                    .parents()
                    .iter()
                    .filter(|parent| **parent != name)
                    .cloned(),
            );
            view.delegates
                .extend(definition.def.inherits.iter().map(|d| d.parent.clone()));
            view.attributes.extend(
                definition
                    .def
                    .attributes
                    .iter()
                    .map(|(name, _)| name.as_str()),
            );
            for field in &definition.def.fields {
                let entry = view.fields.entry(&field.name).or_insert(FieldView {
                    owner: &definition.module.name,
                    modules: BTreeSet::new(),
                    first: &field.location,
                    field_type: &field.field_type,
                    type_at: &field.location,
                    comodel: None,
                    attrs: FieldAttrs::default(),
                });
                entry.modules.insert(&definition.module.name);
                entry.redeclare(&field.field_type, &field.attrs);
                entry.field_type = &field.field_type;
                entry.type_at = &field.location;
                if let Some(comodel) = &field.comodel {
                    entry.comodel = Some((comodel, &field.location));
                }
            }
            for method in &definition.def.methods {
                let entry = view
                    .methods
                    .entry(method.name.as_str())
                    .or_insert(MethodView {
                        first: method,
                        by_module: BTreeMap::new(),
                        order: Vec::new(),
                    });
                if entry
                    .by_module
                    .insert(&definition.module.name, method)
                    .is_none()
                {
                    entry.order.push(&definition.module.name);
                }
            }
        }
        views.insert(name, view);
    }
    inherit(&mut views);
    delegate(&mut views);
    views
}

/// Gives each model the fields of the models it delegates to, own and
/// inherited, through any depth.
fn delegate<'a>(views: &mut BTreeMap<ModelName, ModelView<'a>>) {
    let names: Vec<ModelName> = views.keys().cloned().collect();
    for name in names {
        let mut reached = BTreeMap::new();
        let mut seen = BTreeSet::from([name.clone()]);
        let mut pending: Vec<ModelName> = views[&name].delegates.iter().cloned().collect();
        while let Some(target) = pending.pop() {
            if !seen.insert(target.clone()) {
                continue;
            }
            let Some(view) = views.get(&target) else {
                continue;
            };
            for (field, found) in view.fields.iter().chain(&view.inherited_fields) {
                reached.entry(*field).or_insert_with(|| found.clone());
            }
            pending.extend(view.delegates.iter().cloned());
        }
        if let Some(view) = views.get_mut(&name) {
            view.delegated_fields = reached;
        }
    }
}

/// Gives each model the fields and methods of the models it inherits from,
/// through any depth, keeping its own where both have one.
fn inherit<'a>(views: &mut BTreeMap<ModelName, ModelView<'a>>) {
    let names: Vec<ModelName> = views.keys().cloned().collect();
    for name in names {
        let mut fields = BTreeMap::new();
        let mut methods = BTreeMap::new();
        let mut seen = BTreeSet::from([name.clone()]);
        let mut pending: Vec<ModelName> = views[&name].parents.iter().cloned().collect();
        while let Some(parent) = pending.pop() {
            if !seen.insert(parent.clone()) {
                continue;
            }
            let Some(view) = views.get(&parent) else {
                continue;
            };
            for (field, own) in &view.fields {
                fields.entry(*field).or_insert_with(|| own.clone());
            }
            for (method, own) in &view.methods {
                methods.entry(*method).or_insert(&own.first.location);
            }
            pending.extend(view.parents.iter().cloned());
        }
        let Some(view) = views.get_mut(&name) else {
            continue;
        };
        // A model's own declaration of a field it also inherits builds on
        // the inherited one, as Odoo merges the arguments of every class.
        for (field, own) in &mut view.fields {
            let Some(inherited) = fields.get(field) else {
                continue;
            };
            // The field is there for a module that installs either
            // declaration.
            own.modules.extend(inherited.modules.iter().copied());
            if inherited.field_type == own.field_type {
                own.attrs = storage::merge(&inherited.attrs, &own.attrs);
            }
        }
        fields.retain(|field, _| !view.fields.contains_key(field));
        methods.retain(|method, _| !view.methods.contains_key(method));
        view.inherited_fields = fields;
        view.inherited_methods = methods;
    }
}

/// A record an external id names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Xmlid<'a> {
    /// The record's model, such as `ir.ui.view` or `res.groups`. `None`
    /// when `_update_xmlids` names a record made elsewhere.
    pub model: Option<ModelName>,
    /// Where the record is first declared.
    pub location: Location,
    /// The view, for an `ir.ui.view` record or a `<template>`.
    pub view: Option<&'a View>,
    /// Whether only demo files declare it: the record is not there in a
    /// database without demo data.
    pub demo: bool,
}

/// Every external id of the installation, as `module.xmlid`: the records its
/// data files declare, and those Odoo makes for each model (`model_sale_order`)
/// and field (`field_sale_order__name`) a module declares. A module that
/// writes another module's record, as `<record id="sale.view_order_form">`,
/// updates it; the first declaration is kept as where the record comes from.
/// `_update_xmlids` calls in data files declare ids too, and so does a record
/// of an `_inherits` model for the parent record it creates
/// (`product_product_7_product_template`) when it is first declared. A record is demo only while no
/// data file declares it.
pub fn xmlids<'a>(installation: &Installation<'a>) -> BTreeMap<String, Xmlid<'a>> {
    let mut found = BTreeMap::new();
    // `_inherits` of each model: a record loaded without its parent link
    // gets `<id>_<parent model>` for the parent record Odoo creates.
    let mut delegations: BTreeMap<ModelName, Vec<&Delegation>> = BTreeMap::new();
    for module in &installation.modules {
        for def in &module.models {
            delegations
                .entry(model_name(def, installation.version).into_owned())
                .or_default()
                .extend(&def.inherits);
        }
    }
    for &module in &installation.modules {
        for def in &module.models {
            let model = model_name(def, installation.version);
            let stem = model.as_str().replace('.', "_");
            found
                .entry(format!("{}.model_{stem}", module.name))
                .or_insert_with(|| Xmlid {
                    model: Some(ModelName::new("ir.model")),
                    location: def.location.clone(),
                    view: None,
                    demo: false,
                });
            for field in &def.fields {
                found
                    .entry(format!("{}.field_{stem}__{}", module.name, field.name))
                    .or_insert_with(|| Xmlid {
                        model: Some(ModelName::new("ir.model.fields")),
                        location: field.location.clone(),
                        view: None,
                        demo: false,
                    });
            }
        }
        let demo: Vec<PathBuf> = module
            .manifest
            .demo
            .iter()
            .map(|file| module.path.join(file))
            .collect();
        for (path, data) in &module.data {
            let in_demo = demo.contains(path);
            for record in &data.records {
                let Some(id) = &record.id else {
                    continue;
                };
                let id = qualified(&module.name, id);
                // Only the record's first declaration creates it; a later one
                // updates it, and Odoo names no parent record on an update.
                let creates = !found.contains_key(&id);
                for delegation in delegations
                    .get(&record.model)
                    .into_iter()
                    .flatten()
                    .filter(|_| creates)
                {
                    if record
                        .fields
                        .iter()
                        .any(|(field, _)| *field == delegation.field)
                    {
                        continue;
                    }
                    found
                        .entry(format!(
                            "{id}_{}",
                            delegation.parent.as_str().replace('.', "_")
                        ))
                        .and_modify(|found: &mut Xmlid| found.demo &= in_demo)
                        .or_insert_with(|| Xmlid {
                            model: Some(delegation.parent.clone()),
                            location: record.location.clone(),
                            view: None,
                            demo: in_demo,
                        });
                }
                found
                    .entry(id)
                    .and_modify(|found: &mut Xmlid| found.demo &= in_demo)
                    .or_insert_with(|| Xmlid {
                        model: Some(record.model.clone()),
                        location: record.location.clone(),
                        view: record.view.as_deref(),
                        demo: in_demo,
                    });
            }
            for (id, location) in &data.xmlids {
                found
                    .entry(qualified(&module.name, id))
                    .and_modify(|found: &mut Xmlid| found.demo &= in_demo)
                    .or_insert_with(|| Xmlid {
                        model: None,
                        location: location.clone(),
                        view: None,
                        demo: in_demo,
                    });
            }
        }
    }
    found
}

/// `xmlid` of `module` as `module.xmlid`; one that names its module already
/// is kept as written.
pub fn qualified(module: &ModuleName, xmlid: &str) -> String {
    if xmlid.contains('.') {
        xmlid.to_string()
    } else {
        format!("{module}.{xmlid}")
    }
}
