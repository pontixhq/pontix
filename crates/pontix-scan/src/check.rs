//! The checks: each reference a module being upgraded makes to core, looked
//! up in both versions.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::PathBuf;

use pontix_core::resolve::{model_kind, model_name};
use pontix_core::{
    ApiDecorator, ChangeSet, CodeRoot, CodeUse, DiagnosticKind, Element, FieldDef, FieldName,
    FieldType, KeyValue, Location, MethodDef, ModelBase, ModelDef, ModelKind, ModelName,
    ModuleName, OdooVersion, Precision, Record, RefKind, Rename, Storage, View, Written, XmlRef,
};
use pontix_index::Assets;
use pontix_index::registry::{self, MethodView, ModelView, Xmlid, qualified};
use pontix_index::views::{self, Located, Views};
use pontix_index::{Addons, Framework, Installation, Lookup, Module};
use pontix_parsers::ViewSchema;

use crate::findings::only_renamed;
use crate::path::{MAGIC_FIELDS, Scope, Walk, lookup, reach, walk};
use crate::port::{brings, declarations};

mod code;
mod js;
mod qweb;
use crate::{
    ApiUse, Evidence, FieldClash, Issue, KeyUse, ModelUse, PathUse, Problem, Renamed, Since,
    defining, derived,
};

/// Where Odoo 19 names a class's model: only a string `_inherit` becomes
/// `_name`, otherwise the name comes from the class name. Odoo 18 used a
/// one-item `_inherit` list as the name too.
const MODEL_NAME_RULE: &str = "odoo/orm/models.py, MetaModel (19.0) vs odoo/models.py (18.0)";

/// Where Odoo 19 says it no longer reads `_sql_constraints`.
const SQL_CONSTRAINTS_RULE: &str = "odoo/orm/model_classes.py, add_to_registry (19.0)";

/// Where Odoo says what operators a field's search method gets.
const SEARCH_OPERATOR_RULE: &str = "odoo/orm/fields.py, the search parameter of Field, and odoo/orm/domains.py, _optimize_field_search_method (19.0)";

/// Where Odoo makes `@api.model` on `create` take a list.
const CREATE_RULE: &str =
    "odoo/orm/decorators.py, model (19.0) vs odoo/api.py, model_create_single (18.0)";

/// The route type 19.0 renamed to `jsonrpc`, as a finding names it.
pub(crate) const JSON_ROUTE: &str = "odoo.http.route(type='json')";

/// Operators a search method gets in the source version and never in a
/// target that normalizes conditions.
const OLD_OPERATORS: [&str; 3] = ["=", "!=", "<>"];

/// One version: the installation with the modules being upgraded, and the
/// core it installs on its own.
pub(crate) struct Side<'i, 'a> {
    full: &'i Installation<'a>,
    /// Every model, the upgraded modules' declarations included.
    models: BTreeMap<ModelName, ModelView<'a>>,
    /// Every core model.
    core: BTreeMap<ModelName, ModelView<'a>>,
    /// Models a core class defines rather than only extends.
    core_defined: BTreeSet<ModelName>,
    /// The modules whose classes define each model, rather than only
    /// extend it: a model only extended does not exist in Odoo.
    definers: BTreeMap<ModelName, BTreeSet<ModuleName>>,
    /// Every external id, the upgraded modules' records included.
    xmlids: BTreeMap<String, Xmlid<'a>>,
    /// The framework, empty when it was not read.
    framework: &'a Framework,
    /// Every view, the upgraded modules' included.
    views: Views<'a>,
    /// The web client code, the upgraded modules' included.
    assets: Assets<'a>,
    /// What core methods call by name with keywords.
    keyword_calls: BTreeSet<(&'a str, &'a str)>,
    /// Every decimal precision, with the module whose data declares it.
    precisions: Vec<(&'a ModuleName, &'a Precision)>,
    /// The RelaxNG schema of each view type Odoo checks against one.
    schemas: BTreeMap<&'static str, ViewSchema>,
}

impl<'i, 'a> Side<'i, 'a> {
    pub(crate) fn new(
        full: &'i Installation<'a>,
        core: &Installation<'a>,
        framework: &'a Framework,
    ) -> Self {
        Self {
            full,
            models: registry::models(full),
            core: registry::models(core),
            core_defined: defined(core),
            definers: definers(full),
            xmlids: registry::xmlids(full),
            framework,
            views: Views::new(full),
            assets: Assets::new(full),
            keyword_calls: core
                .modules
                .iter()
                .flat_map(|module| &module.models)
                .flat_map(|model| &model.methods)
                .flat_map(|method| &method.keyword_calls)
                .map(|(called, keyword)| (called.as_str(), keyword.as_str()))
                .collect(),
            precisions: full
                .modules
                .iter()
                .flat_map(|&module| {
                    module
                        .data
                        .iter()
                        .flat_map(|(_, data)| &data.precisions)
                        .map(move |precision| (&module.name, precision))
                })
                .collect(),
            schemas: views::view_schemas(full),
        }
    }
}

impl Side<'_, '_> {
    /// Whether core Python or the web client calls a method of this name
    /// with this keyword.
    fn calls_with(&self, method: &str, keyword: &str) -> bool {
        self.keyword_calls.contains(&(method, keyword)) || self.assets.web_passes(method, keyword)
    }

    /// Whether a module in scope defines the model.
    fn defines(&self, model: &ModelName, scope: Scope<'_>) -> bool {
        self.definers
            .get(model)
            .is_some_and(|modules| modules.iter().any(|module| scope.has(module)))
    }
}

/// Each element of `element`'s tree that carries attributes: its tag, the
/// attributes' names and its location. One entry per element, since two
/// elements can share a line.
fn given(element: &Element, found: &mut Vec<(String, Vec<String>, Location)>) {
    if !element.attributes.is_empty() {
        found.push((
            element.tag.clone(),
            element
                .attributes
                .iter()
                .map(|(name, _)| name.clone())
                .collect(),
            element.location.clone(),
        ));
    }
    for child in &element.children {
        given(child, found);
    }
}

fn definers(installation: &Installation<'_>) -> BTreeMap<ModelName, BTreeSet<ModuleName>> {
    installation
        .models()
        .into_iter()
        .map(|(name, definitions)| {
            let modules = definitions
                .iter()
                .filter(|definition| definition.kind != ModelKind::Extension)
                .map(|definition| definition.module.name.clone())
                .collect();
            (name, modules)
        })
        .collect()
}

fn defined(installation: &Installation<'_>) -> BTreeSet<ModelName> {
    installation
        .models()
        .into_iter()
        .filter(|(_, definitions)| {
            definitions
                .iter()
                .any(|definition| definition.kind != ModelKind::Extension)
        })
        .map(|(name, _)| name)
        .collect()
}

/// For each module being upgraded, the modules it installs in the source
/// and in the target version. `None` on a side stands for every module, as
/// when a dependency cannot be installed there.
pub(crate) type Scopes =
    BTreeMap<ModuleName, (Option<BTreeSet<ModuleName>>, Option<BTreeSet<ModuleName>>)>;

/// Both versions and what is checked between them.
pub(crate) struct Versions<'s, 'i, 'a> {
    /// Every module the target's folders hold, installed or not.
    pub(crate) addons: &'a Addons,
    pub(crate) source: Side<'i, 'a>,
    pub(crate) target: Side<'i, 'a>,
    pub(crate) upgrading: &'s [ModuleName],
    pub(crate) changes: &'s ChangeSet,
    /// What each module being upgraded can rely on.
    pub(crate) scopes: &'s Scopes,
}

pub(crate) fn check(versions: &Versions<'_, '_, '_>) -> Vec<Issue> {
    let mut issues = Vec::new();
    dependencies(versions, &mut issues);
    for module in &versions.source.full.modules {
        if !versions.upgrading.contains(&module.name) {
            continue;
        }
        // A module the target cannot find at all is reported on its manifest
        // alone: everything else about it would fail the same way.
        if !versions
            .target
            .full
            .modules
            .iter()
            .any(|found| found.name == module.name)
        {
            continue;
        }
        let scope = match versions.scopes.get(&module.name) {
            Some((source, target)) => (scope_of(source.as_ref()), scope_of(target.as_ref())),
            None => (Scope::All, Scope::All),
        };
        let mut checker = Checker {
            versions,
            module: &module.name,
            scope,
            issues: &mut issues,
            in_data_file: false,
            config_set: config_set(module),
        };
        for def in &module.models {
            checker.class(def);
        }
        checker.data(module);
        checker.qweb(module);
        checker.js(module);
        checker.code(module);
        checker.precisions(module);
    }
    issues
}

/// The configuration keys the module's code and tests set,
/// `config["key"] = value`.
fn config_set(module: &Module) -> BTreeSet<&str> {
    let methods = module
        .models
        .iter()
        .flat_map(|def| &def.methods)
        .flat_map(|method| &method.code_refs);
    module
        .code_refs
        .iter()
        .chain(&module.test_refs)
        .chain(methods)
        .filter(|found| found.root == CodeRoot::Config && found.how == CodeUse::ConfigSet)
        .filter_map(|found| found.path.first().map(String::as_str))
        .collect()
}

/// `None` stands for every module.
fn scope_of(modules: Option<&BTreeSet<ModuleName>>) -> Scope<'_> {
    modules.map_or(Scope::All, Scope::Modules)
}

/// Dependencies the target version cannot install.
fn dependencies(versions: &Versions<'_, '_, '_>, issues: &mut Vec<Issue>) {
    let refused = |diagnostic: &pontix_core::Diagnostic| {
        matches!(
            diagnostic.kind,
            DiagnosticKind::MissingDependency | DiagnosticKind::DependencyNotInstallable
        )
    };
    for diagnostic in versions
        .target
        .full
        .diagnostics
        .iter()
        .filter(|d| refused(d))
    {
        let Some(module) = versions
            .target
            .full
            .modules
            .iter()
            .find(|module| *module.manifest_path == *diagnostic.location.file)
            .filter(|module| versions.upgrading.contains(&module.name))
        else {
            continue;
        };
        let dependency = ModuleName::new(diagnostic.snippet.as_str());
        let before = versions
            .source
            .full
            .modules
            .iter()
            .find(|module| module.name == dependency)
            .map(|module| Location::new(&module.manifest_path, NonZeroU32::MIN));
        let since = if before.is_some() {
            Since::Upgrade
        } else {
            Since::Before
        };
        let renamed = versions
            .changes
            .renames
            .iter()
            .find_map(|rename| match rename {
                Rename::Module {
                    from,
                    to,
                    confidence,
                    ..
                } if *from == dependency => Some(Renamed {
                    to: to.clone(),
                    confidence: *confidence,
                }),
                _ => None,
            });
        let missing = if diagnostic.kind == DiagnosticKind::DependencyNotInstallable {
            missing_behind(&versions.target.full.diagnostics, &dependency)
        } else {
            Vec::new()
        };
        issues.push(Issue {
            module: module.name.clone(),
            at: diagnostic.location.clone(),
            problem: Problem::DependencyGone {
                dependency,
                renamed,
                missing,
            },
            since,
            evidence: Evidence {
                before,
                after: None,
                rule: None,
            },
        });
    }
}

/// The modules no folder holds that keep `dependency` from installing,
/// followed through the dependencies that cannot install either: `mis_builder`
/// needs `date_range`, from another repository not given.
fn missing_behind(
    diagnostics: &[pontix_core::Diagnostic],
    dependency: &ModuleName,
) -> Vec<ModuleName> {
    let mut pending = vec![dependency.clone()];
    let mut seen = BTreeSet::from([dependency.clone()]);
    let mut missing = BTreeSet::new();
    while let Some(name) = pending.pop() {
        // A diagnostic about a module sits on its manifest.
        let of_name = diagnostics.iter().filter(|diagnostic| {
            diagnostic
                .location
                .file
                .parent()
                .and_then(|dir| dir.file_name())
                .is_some_and(|dir| dir == name.as_str())
        });
        for diagnostic in of_name {
            let next = ModuleName::new(diagnostic.snippet.as_str());
            match diagnostic.kind {
                DiagnosticKind::MissingDependency => {
                    missing.insert(next);
                }
                DiagnosticKind::DependencyNotInstallable if seen.insert(next.clone()) => {
                    pending.push(next);
                }
                _ => {}
            }
        }
    }
    missing.into_iter().collect()
}

/// One module being upgraded.
struct Checker<'c, 's, 'i, 'a> {
    versions: &'c Versions<'s, 'i, 'a>,
    module: &'c ModuleName,
    /// What the module can rely on in the source and in the target version.
    scope: (Scope<'c>, Scope<'c>),
    issues: &'c mut Vec<Issue>,
    /// Whether the references looked at are those of a data file Odoo
    /// loads into every database, with demo data or without.
    in_data_file: bool,
    /// The configuration keys the module sets itself: reading them does not
    /// depend on Odoo declaring them.
    config_set: BTreeSet<&'c str>,
}

impl Checker<'_, '_, '_, '_> {
    /// A model class.
    fn class(&mut self, def: &ModelDef) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        let name = model_name(def, source.full.version).into_owned();
        let renamed_to = model_name(def, target.full.version).into_owned();
        if renamed_to != name {
            self.push(
                &def.location,
                Problem::ModelNameChanges {
                    class: def.class_name.clone(),
                    from: name.clone(),
                    to: renamed_to,
                },
                Since::Upgrade,
                Evidence {
                    rule: Some(MODEL_NAME_RULE),
                    ..Evidence::default()
                },
            );
        }

        if let Some(at) = &def.sql_constraints
            && source.full.version < OdooVersion::V19
            && target.full.version >= OdooVersion::V19
        {
            self.push(
                at,
                Problem::SqlConstraintsIgnored {
                    class: def.class_name.clone(),
                },
                Since::Upgrade,
                Evidence {
                    rule: Some(SQL_CONSTRAINTS_RULE),
                    ..Evidence::default()
                },
            );
        }

        self.base_model_names(def, &name);

        for parent in def.parents() {
            self.model(parent, ModelUse::Inherit, &def.location);
        }
        // Nothing else of a class can work on a model that is gone.
        if model_kind(def, source.full.version) == ModelKind::Extension
            && !target.defines(&name, self.scope.1)
        {
            return;
        }
        for delegation in &def.inherits {
            self.model(&delegation.parent, ModelUse::Delegate, &def.location);
        }
        if model_kind(def, source.full.version) != ModelKind::Extension
            && !source.core_defined.contains(&name)
            && target.core_defined.contains(&name)
        {
            let after = target.core.get(&name).map(|view| view.first.clone());
            self.push(
                &def.location,
                Problem::ModelNameTaken {
                    model: name.clone(),
                },
                Since::Upgrade,
                Evidence {
                    before: None,
                    after,
                    rule: None,
                },
            );
        }

        for field in &def.fields {
            if let Some(comodel) = &field.comodel {
                self.model(
                    comodel,
                    ModelUse::Comodel(field.name.clone()),
                    &field.location,
                );
                self.ids_of_gone_model(&name, field, comodel);
            }
            if let Written::Value(path) = &field.attrs.related {
                self.path(
                    &name,
                    path,
                    PathUse::Related(field.name.clone()),
                    &field.location,
                );
            }
            self.redeclared(&name, field);
            self.field_parameters(&name, field);
            self.search_operators(&name, def, field);
        }
        for method in &def.methods {
            for paths in &method.field_paths {
                let how = |method: String| match paths.decorator {
                    ApiDecorator::Depends => PathUse::Depends(method),
                    ApiDecorator::Onchange => PathUse::Onchange(method),
                    ApiDecorator::Constrains => PathUse::Constrains(method),
                };
                for path in &paths.paths {
                    // A mixin names fields the models inheriting it declare:
                    // Odoo checks them there, so only what reached in the
                    // source version can break.
                    if def.base == ModelBase::Abstract
                        && walk(&self.versions.source.models, self.scope.0, &name, path)
                            != Walk::Reaches
                    {
                        continue;
                    }
                    self.path(&name, path, how(method.name.clone()), &paths.location);
                }
            }
            for found in &method.code_refs {
                self.code_ref(Some(&name), found, false);
            }
            self.single_create(&name, method);
            self.overridden(&name, method);
        }
    }

    /// A `create` under `@api.model` written for one dictionary, where the
    /// target passes it a list.
    fn single_create(&mut self, model: &ModelName, method: &MethodDef) {
        let changes = self.versions.changes;
        if changes.source.api_model_create_takes_list()
            || !changes.target.api_model_create_takes_list()
        {
            return;
        }
        let (at, problem) = match (&method.single_vals, method.params.first()) {
            (Some(at), Some(param)) => (
                at,
                Problem::SingleCreate {
                    model: model.clone(),
                    param: param.clone(),
                },
            ),
            _ => {
                let read = (method.created_reads.iter())
                    .find_map(|(path, at)| Some((at, self.value_read(model, path)?)));
                let Some((at, path)) = read else {
                    return;
                };
                (
                    at,
                    Problem::SingleCreated {
                        model: model.clone(),
                        path,
                    },
                )
            }
        };
        self.push(
            at,
            problem,
            Since::Upgrade,
            Evidence {
                rule: Some(CREATE_RULE),
                ..Evidence::default()
            },
        );
    }

    /// The part of an attribute path that reads a value, which Odoo refuses
    /// to do on several records (`Field.__get__` calls `ensure_one`).
    /// `None` when the path stops at records, or at a name that is no field.
    fn value_read(&self, model: &ModelName, path: &[String]) -> Option<String> {
        let mut model = model.clone();
        for (index, name) in path.iter().enumerate() {
            let view = self.versions.target.models.get(&model)?;
            let field = lookup(view, &FieldName::new(name.as_str()), self.scope.1);
            let comodel = match field {
                Some(field) if field.field_type.is_relational() => {
                    field.comodel.map(|(comodel, _)| comodel.clone())
                }
                Some(_) => None,
                None => {
                    let (_, comodel) = MAGIC_FIELDS.iter().find(|(magic, _)| magic == name)?;
                    comodel.map(ModelName::new)
                }
            };
            match comodel {
                Some(next) => model = next,
                None if field.is_some_and(|field| field.field_type.is_relational()) => return None,
                None => return Some(path[..=index].join(".")),
            }
        }
        None
    }

    /// The module's data files and its `env.ref` calls.
    fn data(&mut self, module: &Module) {
        let demo: Vec<PathBuf> = module
            .manifest
            .demo
            .iter()
            .map(|file| module.path.join(file))
            .collect();
        for (path, file) in &module.data {
            for (model, at) in &file.models {
                self.model(model, ModelUse::Record, at);
            }
            for record in &file.records {
                self.model(&record.model, ModelUse::Record, &record.location);
                let id = record
                    .id
                    .as_deref()
                    .map(|id| qualified(&module.name, id))
                    .unwrap_or_default();
                let mut through = Vec::new();
                if self.versions.target.defines(&record.model, self.scope.1) {
                    through = self.record_fields(module, record, &id);
                }
                // After its fields, so that a locator whose field is gone is
                // reported once, as that field.
                if let Some(view) = &record.view {
                    self.view_targets(&id, view, &through);
                    self.view_schema(&id, view);
                    self.qweb_directives(&id, view);
                    self.view_buttons(module, &id, view);
                }
            }
            for value in &file.keys {
                self.selection_value(module, value);
            }
            self.in_data_file = !demo.contains(path);
            for reference in &file.refs {
                self.xmlid(reference);
            }
            self.in_data_file = false;
        }
        for reference in &module.xmlid_refs {
            self.xmlid(reference);
        }
    }

    /// A record that sets a selection field to a key the source accepts and
    /// the target does not: `convert_to_cache` raises `ValueError`. Only
    /// when the code gives every key in both versions.
    // shortcut: records of CSV files are not read for this: none of 1,074
    // set such a key (30 Dec 2026), extend if modules turn out to.
    fn selection_value(&mut self, module: &Module, set: &KeyValue) {
        let record = (set.id.as_deref())
            .map(|id| qualified(&module.name, id))
            .unwrap_or_default();
        self.selection_key(
            &set.model,
            &set.field,
            &set.value,
            KeyUse::Record(record),
            &set.location,
        );
    }

    /// A key the code writes to a selection field or compares it with.
    fn selection_key(
        &mut self,
        model: &ModelName,
        field: &FieldName,
        value: &str,
        how: KeyUse,
        at: &Location,
    ) {
        let value = value.to_string();
        let (source, target) = (&self.versions.source, &self.versions.target);
        let (from, to) = self.scope;
        let (Some(before), Some(after)) = (
            source
                .models
                .get(model)
                .and_then(|view| lookup(view, field, from)),
            target
                .models
                .get(model)
                .and_then(|view| lookup(view, field, to)),
        ) else {
            return;
        };
        if *before.field_type != FieldType::Selection || *after.field_type != FieldType::Selection {
            return;
        }
        // Gone from the target, the field is now the module's own, with the
        // keys the module gives it: `PTX-F205` says that.
        if self.versions.upgrading.contains(after.owner) {
            return;
        }
        let (Written::Value(had), Written::Value(has)) =
            (before.selection_keys(), after.selection_keys())
        else {
            return;
        };
        if !had.contains(&value) || has.contains(&value) {
            return;
        }
        // A key a gone dependency added went with it: `PTX-M001` says that.
        let kept = |module: &Module| target.full.modules.iter().any(|m| m.name == module.name);
        if source.full.modules.iter().any(|module| {
            !kept(module)
                && declarations(module, model, field, source.full.version)
                    .into_iter()
                    .any(|def| brings(def, &value))
        }) {
            return;
        }
        let problem = Problem::SelectionValueGone {
            model: model.clone(),
            field: field.clone(),
            value,
            how,
            accepted: has,
        };
        let evidence = Evidence {
            before: Some(before.type_at.clone()),
            after: Some(after.type_at.clone()),
            rule: None,
        };
        self.push(at, problem, Since::Upgrade, evidence);
    }

    /// The fields a record sets and, for a view, those its architecture
    /// shows or locates. Returns the paths of the view that are gone before
    /// they reach the field written there, with where that is.
    fn record_fields(
        &mut self,
        module: &Module,
        record: &Record,
        id: &str,
    ) -> Vec<(Location, String)> {
        let mut through = Vec::new();
        for (field, at) in &record.fields {
            let how = PathUse::RecordValue(id.to_string());
            self.path(&record.model, field.as_str(), how, at);
        }
        let Some(view) = &record.view else {
            return through;
        };
        let Some(model) = self.view_model(&module.name, view) else {
            return through;
        };
        for field in &view.fields {
            let path: Vec<&str> = field
                .within
                .iter()
                .chain(std::iter::once(&field.name))
                .map(FieldName::as_str)
                .collect();
            if let (Some(value), Some(attribute)) = (&field.compared, &field.attribute) {
                let how = KeyUse::View(id.to_string(), attribute.clone());
                let path: Vec<String> = path.iter().map(ToString::to_string).collect();
                self.key_path(&model, &path, value, how, &field.location);
                continue;
            }
            // Odoo installed the source version, so a locator naming a field
            // the view's model lacks there matched one in an embedded view
            // of another model, such as `qty` in a list of `item_ids`.
            if field.locator
                && walk(
                    &self.versions.source.models,
                    self.scope.0,
                    &model,
                    &path.join("."),
                ) != Walk::Reaches
            {
                continue;
            }
            let how = match &field.attribute {
                Some(attribute) => PathUse::ViewExpression(id.to_string(), attribute.clone()),
                None => PathUse::View(id.to_string()),
            };
            let into = path[..field.within.len()].join(".");
            if walk(&self.versions.target.models, self.scope.1, &model, &into) != Walk::Reaches {
                through.push((field.location.clone(), path.join(".")));
            }
            self.path(&model, &path.join("."), how, &field.location);
        }
        through
    }

    /// The specs of an inheriting view, XPath or locator, that find
    /// something in the source version of the view it inherits and nothing
    /// in the target one. Each spec looks at the architecture the ones before it made, in
    /// the target version as far as they still apply. Whatever Pontix
    /// cannot combine or read with certainty is left out.
    ///
    /// `through` is what [`Checker::record_fields`] returned.
    fn view_targets(&mut self, id: &str, view: &View, through: &[(Location, String)]) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        let (Some(own), Some(parent)) = (&view.arch, &view.inherit_id) else {
            return;
        };
        let (from, to) = self.scope;
        let in_source = |module: &ModuleName| from.has(module);
        let in_target = |module: &ModuleName| to.has(module);
        let Some(mut before) = source.views.before(id, &in_source) else {
            return;
        };
        let Some(mut after) = target.views.before(id, &in_target) else {
            return;
        };
        let parent = qualified(self.module, parent);
        let Some(parent_view) = target.views.get(&parent) else {
            return;
        };
        let parent_at = parent_view.location.clone();
        for spec in views::specs(own) {
            let Located::Found(found) = views::locate(&before, spec) else {
                return;
            };
            let worked = before.at(&found).map(|element| element.location.clone());
            // A `<field>` locator whose field is gone from the model is
            // reported once, as that field.
            let reported = spec.tag == "field"
                && self.issues.iter().any(|issue| {
                    issue.module == *self.module
                        && issue.at == spec.location
                        && matches!(
                            &issue.problem,
                            Problem::FieldGone { path, .. }
                                if Some(path.as_str()) == spec.attribute("name")
                        )
                });
            if !reported && views::locate(&after, spec) == Located::Missing {
                let xpath = spec.tag == "xpath";
                self.forget_paths_through(spec, through);
                self.push(
                    &spec.location,
                    Problem::ViewTargetGone {
                        view: parent.clone(),
                        spec: if xpath {
                            spec.attribute("expr").unwrap_or_default().to_string()
                        } else {
                            locator(spec)
                        },
                        xpath,
                    },
                    Since::Upgrade,
                    Evidence {
                        before: worked,
                        after: Some(parent_at.clone()),
                        rule: None,
                    },
                );
            }
            if !views::apply_spec(&mut before, spec) {
                return;
            }
            // In the target, a spec that no longer applies is passed over.
            views::apply_spec(&mut after, spec);
        }
    }

    /// Drops the findings on fields inside `spec` that only repeat that the
    /// field it goes into is gone: `invisible="not x"` in an XPath into the
    /// list of `move_ids_without_package` names a field of that list, which
    /// is there under the new name of the field too.
    fn forget_paths_through(&mut self, spec: &Element, through: &[(Location, String)]) {
        let mut inside = Vec::new();
        let mut pending: Vec<&Element> = spec.children.iter().collect();
        while let Some(element) = pending.pop() {
            inside.push(&element.location);
            pending.extend(&element.children);
        }
        let module = self.module;
        self.issues.retain(|issue| {
            let Problem::FieldGone { path, .. } = &issue.problem else {
                return true;
            };
            issue.module != *module
                || !inside.contains(&&issue.at)
                || !through
                    .iter()
                    .any(|(at, gone)| *at == issue.at && gone == path)
        });
    }

    /// The QWeb directives a view or template uses that the source's
    /// `ir.qweb` compiles (`_compile_directive_esc`) and the target's no
    /// longer does: Odoo logs them as unknown and renders nothing for them.
    fn qweb_directives(&mut self, id: &str, view: &View) {
        let Some(own) = &view.arch else {
            return;
        };
        let qweb = ModelName::new("ir.qweb");
        let (Some(before), Some(after)) = (
            self.versions.source.core.get(&qweb),
            self.versions.target.core.get(&qweb),
        ) else {
            return;
        };
        // What the view itself writes: in an inheriting view, the content
        // its specs add and the attributes they set, not what a spec only
        // matches on (`<span t-esc="x" position="replace">`).
        let mut found = Vec::new();
        if view.inherit_id.is_none() {
            given(own, &mut found);
        } else {
            for spec in views::specs(own) {
                if spec.attribute("position") == Some("attributes") {
                    for attribute in spec.children.iter().filter(|child| {
                        child.tag == "attribute"
                            && (child.text.is_some() || child.attribute("add").is_some())
                    }) {
                        if let Some(name) = attribute.attribute("name") {
                            found.push((
                                attribute.tag.clone(),
                                vec![name.to_string()],
                                attribute.location.clone(),
                            ));
                        }
                    }
                } else {
                    for child in spec
                        .children
                        .iter()
                        .filter(|child| child.attribute("position").is_none())
                    {
                        given(child, &mut found);
                    }
                }
            }
        }
        let mut gone = Vec::new();
        for (_, names, location) in found {
            for name in names {
                let Some(directive) = name.strip_prefix("t-") else {
                    continue;
                };
                let method = format!("_compile_directive_{}", directive.replace('-', "_"));
                if let Some(compiled) = before.methods.get(method.as_str())
                    && !after.has_method(&method)
                {
                    gone.push((directive.to_string(), location.clone(), compiled.first));
                }
            }
        }
        if gone.is_empty() {
            return;
        }
        // Odoo takes a view's type from its root tag, an inheriting view's
        // from the view it inherits, and keeps a `<template>` as `<t>`. Other
        // roots are views the web client renders, where `t-esc` still works.
        // shortcut: an `ir.ui.view` of type qweb whose root is an HTML
        // element is skipped, check it once such views turn up in clients.
        let root = if view.inherit_id.is_none() {
            own.tag.clone()
        } else {
            let from = self.scope.0;
            let in_source = |module: &ModuleName| from.has(module);
            match self.versions.source.views.before(id, &in_source) {
                Some(base) => base.tag.clone(),
                None => return,
            }
        };
        if root != "t" {
            return;
        }
        for (directive, location, compiled) in gone {
            let evidence = Evidence {
                before: Some(compiled.location.clone()),
                after: None,
                rule: None,
            };
            let problem = Problem::QwebDirectiveGone { directive };
            self.push(&location, problem, Since::Upgrade, evidence);
        }
    }

    /// The attributes a view gives elements of a schema-checked view type
    /// that the source schema allows there and the target one no longer
    /// does. Elements a spec only locates are the inherited view's, not
    /// this one's.
    fn view_schema(&mut self, id: &str, view: &View) {
        let Some(own) = &view.arch else {
            return;
        };
        let mut found = Vec::new();
        if view.inherit_id.is_none() {
            given(own, &mut found);
            self.schema_attributes(&own.tag, &found);
            return;
        }
        let from = self.scope.0;
        let in_source = |module: &ModuleName| from.has(module);
        let Some(mut before) = self.versions.source.views.before(id, &in_source) else {
            return;
        };
        let view_type = before.tag.clone();
        if !self
            .versions
            .target
            .schemas
            .contains_key(view_type.as_str())
        {
            return;
        }
        for spec in views::specs(own) {
            if spec.attribute("position") == Some("attributes") {
                if let Located::Found(path) = views::locate(&before, spec)
                    && let Some(target) = before.at(&path)
                {
                    for attribute in spec.children.iter().filter(|child| {
                        child.tag == "attribute"
                            && (child.text.is_some() || child.attribute("add").is_some())
                    }) {
                        if let Some(name) = attribute.attribute("name") {
                            found.push((
                                target.tag.as_str().to_string(),
                                vec![name.to_string()],
                                attribute.location.clone(),
                            ));
                        }
                    }
                }
            } else {
                for child in spec
                    .children
                    .iter()
                    .filter(|child| child.attribute("position").is_none())
                {
                    given(child, &mut found);
                }
            }
            if !views::apply_spec(&mut before, spec) {
                break;
            }
        }
        self.schema_attributes(&view_type, &found);
    }

    /// The methods the `type="object"` buttons a view adds call, on the
    /// model of the view or of the embedded view each sits in: Odoo
    /// refuses a view whose button calls a method the model lacks. Buttons
    /// a spec only locates are the inherited view's.
    fn view_buttons(&mut self, module: &Module, id: &str, view: &View) {
        let Some(own) = &view.arch else {
            return;
        };
        let Some(model) = self.view_model(&module.name, view) else {
            return;
        };
        let mut found = Vec::new();
        if view.inherit_id.is_none() {
            self.buttons(own, &model, &mut found);
        } else {
            let from = self.scope.0;
            let in_source = |module: &ModuleName| from.has(module);
            let Some(mut before) = self.versions.source.views.before(id, &in_source) else {
                return;
            };
            for spec in views::specs(own) {
                let Located::Found(path) = views::locate(&before, spec) else {
                    break;
                };
                let position = spec.attribute("position").unwrap_or("inside");
                if position != "attributes" {
                    // Content goes inside the target, or beside it in its parent.
                    let depth = if position == "inside" {
                        path.len()
                    } else {
                        path.len().saturating_sub(1)
                    };
                    if let Some(at) = self.model_at(&before, &path[..depth], &model) {
                        for child in spec
                            .children
                            .iter()
                            .filter(|child| child.attribute("position").is_none())
                        {
                            self.buttons(child, &at, &mut found);
                        }
                    }
                }
                if !views::apply_spec(&mut before, spec) {
                    break;
                }
            }
        }
        for (model, method, at) in found {
            self.method_call(&model, &method, ApiUse::Button(model.clone()), &at);
        }
    }

    /// The model of the records shown where `path` leads in `arch`: each
    /// `<field>` on the way holds an embedded view of its comodel.
    fn model_at(&self, arch: &Element, path: &[usize], model: &ModelName) -> Option<ModelName> {
        let mut element = arch;
        let mut model = model.clone();
        for depth in 0..=path.len() {
            if element.tag == "field" {
                model = self.comodel(&model, element)?;
            }
            if let Some(&index) = path.get(depth) {
                element = element.children.get(index)?;
            }
        }
        Some(model)
    }

    fn comodel(&self, model: &ModelName, field: &Element) -> Option<ModelName> {
        let name = field.attribute("name")?;
        reach(
            &self.versions.source.models,
            self.scope.0,
            model,
            &[name.to_string()],
        )
    }

    /// Each `type="object"` button under `element`, with the model it calls
    /// on. Embedded views of a field Pontix cannot follow are left out.
    fn buttons(
        &self,
        element: &Element,
        model: &ModelName,
        found: &mut Vec<(ModelName, String, Location)>,
    ) {
        if element.tag == "button"
            && element.attribute("type") == Some("object")
            && let Some(name) = element.attribute("name")
        {
            found.push((model.clone(), name.to_string(), element.location.clone()));
        }
        if element.children.is_empty() {
            return;
        }
        let inner = if element.tag == "field" {
            match self.comodel(model, element) {
                Some(comodel) => comodel,
                None => return,
            }
        } else {
            model.clone()
        };
        for child in &element.children {
            self.buttons(child, &inner, found);
        }
    }

    /// Reports, once per element, the attributes the target schema of the
    /// view type no longer allows and the source one did.
    fn schema_attributes(&mut self, view_type: &str, found: &[(String, Vec<String>, Location)]) {
        let (Some(source), Some(target)) = (
            self.versions.source.schemas.get(view_type),
            self.versions.target.schemas.get(view_type),
        ) else {
            return;
        };
        for (element, attributes, at) in found {
            let (Some(before), Some(after)) =
                (source.elements.get(element), target.elements.get(element))
            else {
                continue;
            };
            if after.any {
                continue;
            }
            // Allowed in the source and not in the target, in written order.
            let gone: Vec<(&String, &Location)> = attributes
                .iter()
                .filter(|attribute| !after.attributes.contains_key(*attribute))
                .filter_map(|attribute| Some((attribute, before.attributes.get(attribute)?)))
                .collect();
            let Some(&(_, allowed)) = gone.first() else {
                continue;
            };
            self.push(
                at,
                Problem::ViewAttributeGone {
                    view_type: view_type.to_string(),
                    element: element.clone(),
                    attributes: gone
                        .iter()
                        .map(|(attribute, _)| (*attribute).clone())
                        .collect(),
                },
                Since::Upgrade,
                Evidence {
                    before: Some(allowed.clone()),
                    after: Some(after.location.clone()),
                    rule: None,
                },
            );
        }
    }

    /// The model of a view: its own `model`, or that of the views it
    /// inherits, followed in the target version, then in the source one.
    fn view_model(&self, module: &ModuleName, view: &View) -> Option<ModelName> {
        if let Some(model) = &view.model {
            return Some(model.clone());
        }
        let mut parent = view.inherit_id.as_deref().map(|id| qualified(module, id));
        // Inheritance chains are short; a cycle must not loop forever.
        for _ in 0..32 {
            let id = parent?;
            let found = self
                .versions
                .target
                .xmlids
                .get(&id)
                .or_else(|| self.versions.source.xmlids.get(&id))?;
            let view = found.view?;
            if let Some(model) = &view.model {
                return Some(model.clone());
            }
            let owner = id
                .split_once('.')
                .map(|(owner, _)| ModuleName::new(owner))?;
            parent = view.inherit_id.as_deref().map(|id| qualified(&owner, id));
        }
        None
    }

    /// A reference to a record by external id, or to a report by its
    /// `report_name`.
    fn xmlid(&mut self, reference: &XmlRef) {
        let by_ref = matches!(reference.kind, RefKind::ReportRef | RefKind::TestReportRef);
        if !by_ref
            && !matches!(
                reference.kind,
                RefKind::ReportName | RefKind::TestReportName
            )
        {
            let id = qualified(self.module, &reference.xmlid);
            return self.record(reference, id.clone(), id);
        }
        // Unknown report names are left alone, as other names Pontix cannot
        // see.
        if let Some(id) = self.report(&reference.xmlid) {
            self.record(reference, id, reference.xmlid.clone());
        } else if by_ref && reference.xmlid.contains('.') {
            // `_get_report` takes an external id when no `report_name` matches.
            let id = reference.xmlid.clone();
            self.record(reference, id.clone(), id);
        }
    }

    /// The external id of the report with `report_name` `name`, in the
    /// source version, else in the target.
    fn report(&self, name: &str) -> Option<String> {
        [&self.versions.source, &self.versions.target]
            .into_iter()
            .find_map(|side| {
                side.full.modules.iter().find_map(|module| {
                    let report = module
                        .data
                        .iter()
                        .flat_map(|(_, data)| &data.reports)
                        .find(|report| report.template == name)?;
                    Some(qualified(&module.name, report.id.as_deref()?))
                })
            })
    }

    /// A reference to the record with external id `id`, reported as `shown`:
    /// what the code writes.
    fn record(&mut self, reference: &XmlRef, id: String, shown: String) {
        let Some((owner, local)) = id.split_once('.') else {
            return;
        };
        // Records Odoo makes for modules and their categories are not core's
        // to break.
        if local.starts_with("module_") {
            return;
        }
        let (source, target) = (&self.versions.source, &self.versions.target);
        // Records of the modules being upgraded are theirs to keep, but
        // tests may still rely on the module's own demo data.
        if self
            .versions
            .upgrading
            .iter()
            .any(|module| module.as_str() == owner)
        {
            if let Some(record) = source.xmlids.get(&id) {
                // The module's own files are the same in both versions: the
                // record is still there, only demo data makes it.
                let evidence = Evidence {
                    before: None,
                    after: Some(record.location.clone()),
                    rule: None,
                };
                self.demo_record(reference, record, shown, evidence);
            }
            return;
        }
        // A record is only there for a module that installs its owner.
        let owner = ModuleName::new(owner);
        if let Some(record) = target.xmlids.get(&id)
            && self.scope.1.has(&owner)
        {
            let evidence = Evidence {
                before: None,
                after: Some(record.location.clone()),
                rule: None,
            };
            self.demo_record(reference, record, shown, evidence);
            return;
        }
        let before = source
            .xmlids
            .get(&id)
            .filter(|_| self.scope.0.has(&owner))
            .map(|found| found.location.clone());
        let existed = before.is_some();
        // Tests refer to records Pontix cannot see, such as those of CSV
        // files: only one that is gone with the upgrade is worth a word.
        if !existed && reference.kind.in_tests() {
            return;
        }
        self.push(
            &reference.location,
            Problem::RecordGone {
                xmlid: shown,
                how: reference.kind,
            },
            since(existed),
            Evidence {
                before,
                after: None,
                rule: None,
            },
        );
    }

    /// Decimal precisions the module finds by name: one a module in scope
    /// declared in the source and none declares in the target. Odoo then
    /// rounds with 2 digits, without a word.
    fn precisions(&mut self, module: &Module) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        for (name, at) in &module.precision_refs {
            let declared = |(owner, found): &&(&ModuleName, &Precision), scope: Scope<'_>| {
                found.name == *name && scope.has(owner)
            };
            let Some(&(owner, before)) = source
                .precisions
                .iter()
                .find(|found| declared(found, self.scope.0))
            else {
                continue;
            };
            if target
                .precisions
                .iter()
                .any(|found| declared(&found, self.scope.1))
            {
                continue;
            }
            // The record that declared it, under the same id, perhaps moved
            // to another module.
            let local = |owner: &ModuleName, found: &Precision| {
                let id = qualified(owner, found.id.as_deref()?);
                Some(id.split_once('.')?.1.to_string())
            };
            let id = local(owner, before);
            let same: Vec<_> = target
                .precisions
                .iter()
                .filter(|(owner, found)| {
                    self.scope.1.has(owner) && id.is_some() && local(owner, found) == id
                })
                .collect();
            let renamed = match same.as_slice() {
                [(owner, found)] => Some((
                    qualified(owner, found.id.as_deref().unwrap_or_default()),
                    found.name.clone(),
                    found.location.clone(),
                )),
                _ => None,
            };
            let evidence = Evidence {
                before: Some(before.location.clone()),
                after: renamed.as_ref().map(|(_, _, at)| at.clone()),
                rule: None,
            };
            let problem = Problem::PrecisionGone {
                name: name.clone(),
                renamed: renamed.map(|(id, name, _)| (id, name)),
            };
            self.push(at, problem, Since::Upgrade, evidence);
        }
    }

    /// A record that only demo data creates, used by a test or by a data
    /// file Odoo loads without demo data too, when the target makes
    /// databases without demo data by default.
    fn demo_record(
        &mut self,
        reference: &XmlRef,
        record: &Xmlid,
        xmlid: String,
        evidence: Evidence,
    ) {
        let changes = self.versions.changes;
        if !record.demo || changes.target.demo_by_default() {
            return;
        }
        let problem = if reference.kind.in_tests() {
            Problem::DemoRecord { xmlid }
        } else if self.in_data_file {
            Problem::DemoRecordInData { xmlid }
        } else {
            return;
        };
        self.push(
            &reference.location,
            problem,
            since(changes.source.demo_by_default()),
            evidence,
        );
    }

    /// A model the class inherits, delegates to or points a field at.
    fn model(&mut self, model: &ModelName, how: ModelUse, at: &Location) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        if target.defines(model, self.scope.1) {
            return;
        }
        let existed = source.defines(model, self.scope.0);
        // A model that moved to a module this one does not install keeps its
        // name: nothing was renamed.
        let elsewhere = defining(self.versions.addons, model);
        let renamed = (existed && elsewhere.is_empty())
            .then(|| {
                self.versions
                    .changes
                    .renames
                    .iter()
                    .find_map(|rename| match rename {
                        Rename::Model {
                            from,
                            to,
                            confidence,
                            ..
                        } if from == model => Some(Renamed {
                            to: to.clone(),
                            confidence: *confidence,
                        }),
                        _ => None,
                    })
            })
            .flatten();
        let before = source
            .core
            .get(model)
            .or_else(|| source.models.get(model))
            .filter(|_| existed)
            .map(|view| view.first.clone());
        self.push(
            at,
            Problem::ModelGone {
                model: model.clone(),
                how,
                renamed,
                elsewhere: elsewhere.keys().copied().cloned().collect(),
            },
            since(existed),
            Evidence {
                before,
                after: elsewhere.into_values().next().cloned(),
                rule: None,
            },
        );
    }

    /// A field of the module that keeps ids of a core model the target no
    /// longer has.
    fn ids_of_gone_model(&mut self, model: &ModelName, field: &FieldDef, comodel: &ModelName) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        if !source.core_defined.contains(comodel) || target.core_defined.contains(comodel) {
            return;
        }
        // Not a model that is only missing because the target has no copy of
        // its module: a dependency still to be ported brings it back.
        let kept =
            |module: &ModuleName| {
                target
                    .full
                    .modules
                    .iter()
                    .any(|found| found.name == *module)
                    || self.versions.changes.renames.iter().any(
                        |rename| matches!(rename, Rename::Module { from, .. } if from == module),
                    )
            };
        if !source
            .definers
            .get(comodel)
            .is_some_and(|modules| modules.iter().any(kept))
        {
            return;
        }
        let Some(view) = source.models.get(model) else {
            return;
        };
        // Odoo empties the table of a transient model by itself, and one that
        // moved to another module keeps its ids.
        if view.base == ModelBase::Transient || !defining(self.versions.addons, comodel).is_empty()
        {
            return;
        }
        let Some(whole) = view.field(&field.name) else {
            return;
        };
        // A core field declared again is core's data.
        if !self.versions.upgrading.contains(whole.owner)
            || view.storage(whole).holds_data() != Some(true)
            || derived(&whole.attrs, &field.params)
        {
            return;
        }
        let renamed = self
            .versions
            .changes
            .renames
            .iter()
            .find_map(|rename| match rename {
                Rename::Model {
                    from,
                    to,
                    merged: false,
                    confidence,
                    ..
                } if from == comodel => Some(Renamed {
                    to: to.clone(),
                    confidence: *confidence,
                }),
                _ => None,
            });
        let before = source.core.get(comodel).map(|view| view.first.clone());
        self.push(
            &field.location,
            Problem::IdsOfGoneModel {
                model: model.clone(),
                field: field.name.clone(),
                comodel: comodel.clone(),
                renamed,
            },
            Since::Upgrade,
            Evidence {
                before,
                after: None,
                rule: None,
            },
        );
    }

    /// A field path, followed from the class's model.
    fn path(&mut self, model: &ModelName, path: &str, how: PathUse, at: &Location) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        // A model that is gone is reported where it is used; its fields would
        // only repeat that.
        if !target.defines(model, self.scope.1) {
            return;
        }
        let Walk::Missing { model: on, field } = walk(&target.models, self.scope.1, model, path)
        else {
            return;
        };
        let worked = walk(&source.models, self.scope.0, model, path) == Walk::Reaches;
        // Odoo installs the source version, so a name of a view expression
        // it does not know there is one Pontix cannot see, such as a field
        // a mixin adds at run time: only what the upgrade removes counts.
        if !worked && matches!(how, PathUse::ViewExpression(..) | PathUse::Qweb(..)) {
            return;
        }
        let existing = source
            .models
            .get(&on)
            .and_then(|view| lookup(view, &field, self.scope.0));
        // A field of a module being upgraded disappears only when its class
        // no longer applies, which is reported on the class.
        if existing.is_some_and(|found| self.versions.upgrading.contains(found.owner)) {
            return;
        }
        let before = existing.filter(|_| worked).map(|found| found.first.clone());
        let renamed = worked.then(|| self.field_renamed(&on, &field)).flatten();
        self.push(
            at,
            Problem::FieldGone {
                model: on,
                field,
                path: path.to_string(),
                how,
                renamed,
            },
            since(worked),
            Evidence {
                before,
                after: None,
                rule: None,
            },
        );
    }

    /// The field core most likely renamed `model.field` to.
    fn field_renamed(
        &self,
        model: &ModelName,
        field: &FieldName,
    ) -> Option<Renamed<(ModelName, FieldName)>> {
        self.versions
            .changes
            .renames
            .iter()
            .find_map(|rename| match rename {
                Rename::Field {
                    model: on,
                    from,
                    to_model,
                    to,
                    confidence,
                    ..
                } if on == model && from == field => Some(Renamed {
                    to: (to_model.clone(), to.clone()),
                    confidence: *confidence,
                }),
                _ => None,
            })
    }

    /// A field the class declares that core declares too.
    fn redeclared(&mut self, model: &ModelName, field: &FieldDef) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        let Some(before) = source
            .core
            .get(model)
            .and_then(|view| view.field(&field.name))
        else {
            self.name_taken(model, field);
            return;
        };
        let Some(core) = target.core.get(model) else {
            return;
        };
        match core.field(&field.name) {
            None if !core.delegated_fields.contains_key(&field.name) => self.push(
                &field.location,
                Problem::RedeclaredFieldGone {
                    model: model.clone(),
                    field: field.name.clone(),
                },
                Since::Upgrade,
                Evidence {
                    before: Some(before.first.clone()),
                    after: None,
                    rule: None,
                },
            ),
            Some(after) if after.field_type != before.field_type => self.push(
                &field.location,
                Problem::RedeclaredFieldType {
                    model: model.clone(),
                    field: field.name.clone(),
                    from: before.field_type.clone(),
                    to: after.field_type.clone(),
                },
                Since::Upgrade,
                Evidence {
                    before: Some(before.type_at.clone()),
                    after: Some(after.type_at.clone()),
                    rule: None,
                },
            ),
            _ => {}
        }
    }

    /// A field the class adds to a core model, which the target has without
    /// it.
    fn name_taken(&mut self, model: &ModelName, field: &FieldDef) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        let new = source
            .core
            .get(model)
            .filter(|view| !view.delegated_fields.contains_key(&field.name))
            .and_then(|_| target.core.get(model)?.field(&field.name));
        let Some(other) = new else {
            return;
        };
        let kept = |models: &BTreeMap<ModelName, ModelView<'_>>| {
            let view = models.get(model)?;
            Some(view.storage(view.field(&field.name)?))
        };
        let (before, after) = (kept(&source.models), kept(&target.models));
        let told = |field_type: &FieldType, comodel: Option<&ModelName>| match comodel {
            Some(comodel) => format!("{field_type} to {comodel}"),
            None => field_type.to_string(),
        };
        let installed = (other.modules.iter()).any(|module| self.scope.1.has(module));
        let comodel = other.comodel.map(|(comodel, _)| comodel);
        let repointed =
            matches!((&field.comodel, comodel), (Some(own), Some(other)) if own != other);
        // An `Image` is a `Binary` that resizes what it is given.
        let image = |of: &FieldType| matches!(of, FieldType::Binary | FieldType::Image);
        let same = field.field_type == *other.field_type
            || (image(&field.field_type) && image(other.field_type));
        let clash = if !same || repointed {
            FieldClash::Differs {
                own: told(&field.field_type, field.comodel.as_ref()),
                other: told(other.field_type, comodel),
                column: installed
                    && before == Some(Storage::Column)
                    && kept(&target.core) == Some(Storage::Column)
                    && (repointed || !alike(&field.field_type, other.field_type)),
            }
        } else if before.and_then(Storage::holds_data) == Some(true)
            && after == Some(Storage::NotStored)
        {
            FieldClash::NotStored
        } else {
            FieldClash::Alike
        };
        self.push(
            &field.location,
            Problem::FieldNameTaken {
                model: model.clone(),
                field: field.name.clone(),
                by: other.owner.clone(),
                installed,
                clash,
            },
            Since::Upgrade,
            Evidence {
                before: None,
                after: Some(other.first.clone()),
                rule: None,
            },
        );
    }

    /// The parameters a field is declared with that its field class knew
    /// in the source version and no longer knows in the target one.
    fn field_parameters(&mut self, model: &ModelName, field: &FieldDef) {
        let (source, target) = (
            self.versions.source.framework,
            self.versions.target.framework,
        );
        let field_type = field.field_type.as_str();
        for (parameter, at) in &field.params {
            let Lookup::Found(before) = source.field_parameter(field_type, parameter) else {
                continue;
            };
            if target.field_parameter(field_type, parameter) != Lookup::Missing {
                continue;
            }
            self.push(
                at,
                Problem::FieldParameterGone {
                    model: model.clone(),
                    field: field.name.clone(),
                    field_type: field_type.to_string(),
                    parameter: parameter.clone(),
                },
                Since::Upgrade,
                Evidence {
                    before: Some(before.location.clone()),
                    after: None,
                    rule: None,
                },
            );
        }
    }

    /// The search method of a field, defined in the same class, that waits
    /// for an operator the target's ORM no longer passes, handles none it
    /// does, and never tells the ORM it cannot (`return NotImplemented`),
    /// which would make it retry with the old form.
    fn search_operators(&mut self, model: &ModelName, def: &ModelDef, field: &FieldDef) {
        let changes = self.versions.changes;
        if changes.source.normalizes_search_operators()
            || !changes.target.normalizes_search_operators()
        {
            return;
        }
        let Written::Value(name) = &field.attrs.search else {
            return;
        };
        let Some(method) = def.methods.iter().rev().find(|method| &method.name == name) else {
            return;
        };
        // Telling the ORM it cannot handle 'in' makes it retry with '='.
        if method.signals_unsupported {
            return;
        }
        let compared = &method.first_param_compared;
        if compared
            .iter()
            .any(|(operator, _)| operator == "in" || operator == "not in")
        {
            return;
        }
        for (operator, at) in compared {
            if !OLD_OPERATORS.contains(&operator.as_str()) {
                continue;
            }
            self.push(
                at,
                Problem::SearchOperator {
                    model: model.clone(),
                    field: field.name.clone(),
                    method: method.name.clone(),
                },
                Since::Upgrade,
                Evidence {
                    before: None,
                    after: None,
                    rule: Some(SEARCH_OPERATOR_RULE),
                },
            );
        }
    }

    /// Private names the class defines that `BaseModel` has in the source
    /// and not in the target. A value of `BaseModel` (`_table_query` in
    /// 20.0) is one Odoo no longer reads, whether the class sets it or
    /// defines it as a property; overriding a method of `BaseModel` breaks
    /// when it calls `super()`. One a core model defines too is an override,
    /// reported as one.
    // shortcut: an override of a BaseModel method that does not call super()
    // is skipped: it may be the module's own (an @api.constrains named
    // _check_recursion), or a hook Odoo no longer calls.
    fn base_model_names(&mut self, def: &ModelDef, model: &ModelName) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        if target.framework.is_empty() {
            return;
        }
        let from = self.scope.0;
        let methods = def
            .methods
            .iter()
            .filter(|method| method.name.starts_with('_') && !method.name.starts_with("__"))
            .filter(|method| {
                method.calls_super || source.framework.base_model_method(&method.name).is_none()
            })
            .map(|method| {
                let overrides = source.framework.base_model_method(&method.name).is_some();
                (&method.name, &method.location, overrides)
            });
        let names = def
            .attributes
            .iter()
            .map(|(name, at)| (name, at, false))
            .chain(methods);
        let mut found = Vec::new();
        for (name, at, method) in names {
            // `PTX-M104` says what dropping it means.
            // 19.0 moved what only transient models read, such as
            // `_transient_max_hours`, from `BaseModel` to `TransientModel`.
            let classes = model_classes(def.base);
            if name == "_sql_constraints"
                || target.framework.base_model(name).is_some()
                || classes
                    .iter()
                    .any(|class| target.framework.model_class_has(class, name))
            {
                continue;
            }
            let Some(before) = source.framework.base_model(name) else {
                continue;
            };
            let in_core = std::iter::once(model)
                .chain(
                    source
                        .models
                        .get(model)
                        .into_iter()
                        .flat_map(|view| &view.parents),
                )
                .any(|model| find_method_in(&source.core, model, name, from).is_some());
            if !in_core {
                found.push((name.clone(), at.clone(), before.location.clone(), method));
            }
        }
        for (name, at, before, method) in found {
            let problem = if method {
                Problem::OverriddenMethodGone {
                    model: model.clone(),
                    method: name,
                    calls_super: true,
                }
            } else {
                Problem::ApiGone {
                    api: format!("BaseModel.{name}"),
                    how: ApiUse::Define(model.clone()),
                }
            };
            let evidence = Evidence {
                before: Some(before),
                after: None,
                rule: None,
            };
            self.push(&at, problem, Since::Upgrade, evidence);
        }
    }

    /// A method the class defines whose `super()` is `BaseModel`'s in the
    /// target, given the one it extends in the source. Those change in every
    /// version: only what breaks the override is said.
    fn overridden_base_model(
        &mut self,
        model: &ModelName,
        method: &MethodDef,
        before: (Location, &[String]),
    ) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        // That the core model itself is gone is said once, where it is extended.
        if source.core.contains_key(model) && !target.core.contains_key(model) {
            return;
        }
        let framework = &target.framework;
        let (Some(api), Some(to)) = (
            framework.base_model(&method.name),
            framework.base_model_method(&method.name),
        ) else {
            return;
        };
        let (at, from) = before;
        let (passed_gone, mut called_missing) = broken_params(method, to, target);
        // One the source has too was missing before the upgrade.
        called_missing.retain(|param| !from.contains(param));
        if passed_gone.is_empty() && called_missing.is_empty() {
            return;
        }
        let evidence = Evidence {
            before: Some(at),
            after: Some(api.location.clone()),
            rule: None,
        };
        let problem = Problem::OverriddenMethodParams {
            model: model.clone(),
            method: method.name.clone(),
            from: from.to_vec(),
            to: to.to_vec(),
            passed_gone,
            called_missing,
            body_changed: None,
        };
        self.push(&method.location, problem, Since::Upgrade, evidence);
    }

    /// A method the class defines that core defines on the model, or on a
    /// model it inherits from.
    fn overridden(&mut self, model: &ModelName, method: &MethodDef) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        let (from, to) = self.scope;
        // A model of the module's own overrides what the core models it
        // inherits have.
        let own_model = !source.core.contains_key(model);
        let core_model = if !own_model {
            Some(model)
        } else {
            source.models.get(model).and_then(|view| {
                view.parents.iter().find(|parent| {
                    find_method_in(&source.core, parent, &method.name, from).is_some()
                })
            })
        };
        let Some((model, (before, first_before))) = core_model.and_then(|core_model| {
            let found = find_method_in(&source.core, core_model, &method.name, from)?;
            Some((core_model, found))
        }) else {
            // No core model defines it: `BaseModel` may.
            let framework = &source.framework;
            if let (Some(api), Some(params)) = (
                framework.base_model(&method.name),
                framework.base_model_method(&method.name),
            ) {
                self.overridden_base_model(model, method, (api.location.clone(), params));
            }
            return;
        };
        // What every model inherits, such as `create` from a mixin or
        // `get_view` from `base`, changes in each version: only what breaks
        // the override is said for it, not that its logic changed.
        let generic = own_model
            || find_method_through(&source.core, model, &method.name, from, false).is_none();
        if !target.core.contains_key(model) || !target.defines(model, to) {
            return;
        }
        let Some((after, first_after)) = find_method_in(&target.core, model, &method.name, to)
        else {
            if target.framework.base_model(&method.name).is_some() {
                let before = (first_before.location.clone(), &first_before.params[..]);
                self.overridden_base_model(model, method, before);
                return;
            }
            self.push(
                &method.location,
                Problem::OverriddenMethodGone {
                    model: model.clone(),
                    method: method.name.clone(),
                    calls_super: method.calls_super,
                },
                Since::Upgrade,
                Evidence {
                    before: Some(first_before.location.clone()),
                    after: None,
                    rule: None,
                },
            );
            return;
        };
        let evidence = Evidence {
            before: Some(first_before.location.clone()),
            after: Some(first_after.location.clone()),
            rule: None,
        };
        let body_changed = fingerprints(before, from) != fingerprints(after, to);
        // Renamed parameters alone, with the body changed too, are said in
        // the body's finding, not in a second one.
        let mut renamed_params = None;
        let mut broken = false;
        if first_before.params != first_after.params {
            let (passed_gone, called_missing) =
                broken_params(method, &first_after.params, &self.versions.target);
            let breaks = !passed_gone.is_empty() || !called_missing.is_empty();
            if !breaks
                && (generic
                    || body_changed && only_renamed(&first_before.params, &first_after.params))
            {
                renamed_params = Some((first_before.params.clone(), first_after.params.clone()));
            } else {
                // An override that breaks is rewritten anyway: that the core
                // logic changed too is said with it, not apart.
                let body = (breaks && body_changed && !generic).then_some(method.calls_super);
                broken = body.is_some();
                self.push(
                    &method.location,
                    Problem::OverriddenMethodParams {
                        model: model.clone(),
                        method: method.name.clone(),
                        from: first_before.params.clone(),
                        to: first_after.params.clone(),
                        passed_gone,
                        called_missing,
                        body_changed: body,
                    },
                    Since::Upgrade,
                    evidence.clone(),
                );
            }
        }
        if body_changed && !generic && !broken {
            // Point at the definition that changed, not at the first one of
            // the chain, which may be the same in both versions.
            let changed = after
                .order
                .iter()
                .chain(&before.order)
                .filter(|module| from.has(module) || to.has(module))
                .find(|module| {
                    let fingerprint = |view: &MethodView<'_>| {
                        view.by_module.get(*module).map(|def| def.fingerprint)
                    };
                    fingerprint(before) != fingerprint(after)
                });
            let evidence = match changed {
                Some(module) => Evidence {
                    before: before
                        .by_module
                        .get(*module)
                        .map(|def| def.location.clone())
                        .or(evidence.before),
                    after: after
                        .by_module
                        .get(*module)
                        .map(|def| def.location.clone())
                        .or(evidence.after),
                    rule: None,
                },
                None => evidence,
            };
            self.push(
                &method.location,
                Problem::OverriddenMethodBody {
                    model: model.clone(),
                    method: method.name.clone(),
                    calls_super: method.calls_super,
                    renamed_params,
                },
                Since::Upgrade,
                evidence,
            );
        }
    }

    fn push(&mut self, at: &Location, problem: Problem, since: Since, evidence: Evidence) {
        self.issues.push(Issue {
            module: self.module.clone(),
            at: at.clone(),
            problem,
            since,
            evidence,
        });
    }
}

/// A locator spec as written, without its `position`: `<button
/// name="action_confirm">`.
fn locator(spec: &Element) -> String {
    let attributes: String = spec
        .attributes
        .iter()
        .filter(|(name, _)| name != "position")
        .map(|(name, value)| format!(" {name}=\"{value}\""))
        .collect();
    format!("<{}{attributes}>", spec.tag)
}

/// The `odoo.models` classes a model of this kind is made from.
fn model_classes(base: ModelBase) -> &'static [&'static str] {
    match base {
        ModelBase::Model => &["Model"],
        ModelBase::Transient => &["TransientModel"],
        ModelBase::Abstract => &["AbstractModel"],
        ModelBase::Unknown => &["Model", "TransientModel", "AbstractModel"],
    }
}

/// Whether a column of one type takes the values of the other unharmed.
fn alike(one: &FieldType, other: &FieldType) -> bool {
    use FieldType::{Char, Float, Html, Monetary, Reference, Selection, Text};
    let text = |of: &FieldType| matches!(of, Char | Html | Reference | Selection | Text);
    let number = |of: &FieldType| matches!(of, Float | Monetary);
    one == other || (text(one) && text(other)) || (number(one) && number(other))
}

fn since(worked_before: bool) -> Since {
    if worked_before {
        Since::Upgrade
    } else {
        Since::Before
    }
}

/// The method as the modules in scope have it, with its first definition
/// among them: on the model, or on the nearest model it inherits from that
/// a module in scope defines it on.
pub(super) fn find_method_in<'v, 'a>(
    models: &'v BTreeMap<ModelName, ModelView<'a>>,
    model: &ModelName,
    method: &str,
    scope: Scope<'_>,
) -> Option<(&'v MethodView<'a>, &'a MethodDef)> {
    find_method_through(models, model, method, scope, true)
}

/// [`find_method_in`], looking in `base` too only when `base` is true.
fn find_method_through<'v, 'a>(
    models: &'v BTreeMap<ModelName, ModelView<'a>>,
    model: &ModelName,
    method: &str,
    scope: Scope<'_>,
    base: bool,
) -> Option<(&'v MethodView<'a>, &'a MethodDef)> {
    let mut seen = BTreeSet::new();
    let mut pending = vec![model.clone()];
    while let Some(name) = if base {
        next_model(&mut pending, &seen)
    } else {
        pending.pop()
    } {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(view) = models.get(&name) else {
            continue;
        };
        if let Some(found) = view.methods.get(method)
            && let Some(first) = found.first_in(|module| scope.has(module))
        {
            return Some((found, first));
        }
        pending.extend(view.parents.iter().rev().cloned());
    }
    None
}

/// What the parameters of the method an override extends break in it: those
/// it passes to `super()` by keyword that are gone, and those core passes by
/// keyword that the override does not take.
fn broken_params(
    method: &MethodDef,
    after: &[String],
    target: &Side<'_, '_>,
) -> (Vec<String>, Vec<String>) {
    let takes_any = |params: &[String]| params.iter().any(|param| param.starts_with("**"));
    let passed_gone = method
        .super_keywords
        .iter()
        .filter(|keyword| !takes_any(after) && !after.contains(keyword))
        .cloned()
        .collect();
    let called_missing = after
        .iter()
        .filter(|param| {
            !takes_any(&method.params)
                && !method.params.contains(param)
                && target.calls_with(&method.name, param)
        })
        .cloned()
        .collect();
    (passed_gone, called_missing)
}

/// The next model to look in, `base` last: Odoo makes every other model
/// inherit it, after the parents it names.
fn next_model(pending: &mut Vec<ModelName>, seen: &BTreeSet<ModelName>) -> Option<ModelName> {
    pending.pop().or_else(|| {
        let base = ModelName::new("base");
        (!seen.contains(&base)).then_some(base)
    })
}

/// Every definition in scope of `method` on `model` and the models it
/// inherits: what a call on its records may run.
pub(super) fn method_defs<'a>(
    models: &BTreeMap<ModelName, ModelView<'a>>,
    model: &ModelName,
    method: &str,
    scope: Scope<'_>,
) -> Vec<(&'a ModuleName, &'a MethodDef)> {
    let mut found = Vec::new();
    let mut seen = BTreeSet::new();
    let mut pending = vec![model.clone()];
    while let Some(name) = next_model(&mut pending, &seen) {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(view) = models.get(&name) else {
            continue;
        };
        if let Some(defined) = view.methods.get(method) {
            found.extend(
                defined
                    .by_module
                    .iter()
                    .filter(|(module, _)| scope.has(module))
                    .map(|(module, def)| (*module, *def)),
            );
        }
        pending.extend(view.parents.iter().cloned());
    }
    found
}

/// What each module in scope makes the method do.
fn fingerprints<'a>(method: &MethodView<'a>, scope: Scope<'_>) -> BTreeMap<&'a ModuleName, u64> {
    method
        .by_module
        .iter()
        .filter(|(module, _)| scope.has(module))
        .map(|(module, def)| (*module, def.fingerprint))
        .collect()
}
