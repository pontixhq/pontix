//! References the module's Python code makes: method and function bodies,
//! and tests.
//!
//! Python is not typed, so these checks are stricter than the ones on
//! declarations: a name is reported only when it was a field, or a model,
//! in the version upgraded from. Anything else may be a Python attribute
//! Pontix cannot see, and is left alone.

use std::collections::BTreeSet;

use pontix_core::{
    CodeRef, CodeRoot, CodeUse, FieldName, FieldType, Location, ModelName, ModuleName, Records,
    Returned, ServerCode,
};
use pontix_index::registry::{Xmlid, qualified};
use pontix_index::{Lookup, Module};
use pontix_parsers::parse_python;

use super::{Checker, JSON_ROUTE, Side, find_method_in, method_defs, model_classes};

/// How many methods deep Pontix follows what a method returns: a helper
/// returning what another helper returns, and so on.
const RETURN_DEPTH: usize = 8;

/// How many keys a method's values need before their model is certain: a
/// few common names, such as `name` and `company_id`, fit many models.
const PREPARED_KEYS: usize = 5;
use crate::path::{MAGIC_FIELDS, Walk, lookup, reach, walk};
use crate::{
    ApiUse, ConfigKindChange, ConfigRead, Evidence, KeyUse, ModelUse, PathUse, Problem, Since,
};

impl Checker<'_, '_, '_, '_> {
    /// What the module's functions, non-model classes and tests use.
    pub(super) fn code(&mut self, module: &Module) {
        for found in &module.code_refs {
            self.code_ref(None, found, false);
        }
        for found in &module.test_refs {
            self.code_ref(None, found, true);
        }
        for (_, data) in &module.data {
            for server in &data.server_code {
                self.server_code(&module.name, server);
            }
        }
    }

    /// The code of a server action, scheduled action or automation: read as
    /// a method in which `model`, `record` and `records` are records of its
    /// `model_id`, and `env` the environment, as Odoo's evaluation context
    /// gives them (`ir.actions.server._get_eval_context`).
    fn server_code(&mut self, module: &ModuleName, server: &ServerCode) {
        // Lines before the code in the method read below.
        const HEADER: u32 = 8;
        let Some(model) = server
            .model
            .as_deref()
            .and_then(|written| self.server_model(module, written))
        else {
            return;
        };
        let lines: Vec<&str> = server.code.lines().collect();
        let indent = lines
            .iter()
            .filter(|line| !line.trim().is_empty())
            .map(|line| line.len() - line.trim_start().len())
            .min()
            .unwrap_or(0);
        let body: Vec<String> = lines
            .iter()
            .map(|line| format!("        {}", line.get(indent..).unwrap_or("").trim_end()))
            .collect();
        let source = format!(
            "from odoo import models\nclass ServerAction(models.AbstractModel):\n    _name = 'pontix.server.action'\n    def run(self):\n        env = self.env\n        model = self.env[{model:?}]\n        record = model\n        records = model\n{}\n",
            body.join("\n"),
            model = model.as_str(),
        );
        let parsed = parse_python(&server.location.file, &source);
        let refs = parsed
            .models
            .iter()
            .flat_map(|def| &def.methods)
            .flat_map(|method| &method.code_refs);
        for found in refs {
            let mut found = found.clone();
            let line = found.location.line.get().saturating_sub(HEADER + 1);
            found.location.line = server.location.line.saturating_add(line);
            self.code_ref(None, &found, false);
        }
    }

    /// The model a server action's `model_id` names, `model_sale_order` for
    /// `sale.order`: Odoo makes that id from the model's name, dots replaced.
    fn server_model(&self, module: &ModuleName, written: &str) -> Option<ModelName> {
        let id = qualified(module, written);
        let stem = id.split_once('.')?.1.strip_prefix("model_")?;
        self.versions
            .source
            .models
            .keys()
            .find(|model| model.as_str().replace('.', "_") == stem)
            .cloned()
    }

    /// One reference. `own` is the model whose method it is in, for
    /// references that start at `self`.
    pub(super) fn code_ref(&mut self, own: Option<&ModelName>, found: &CodeRef, in_tests: bool) {
        let tested = |how: ApiUse| {
            if in_tests {
                ApiUse::Test(Box::new(how))
            } else {
                how
            }
        };
        let start = match &found.root {
            CodeRoot::Config => return self.config_key(found, in_tests),
            CodeRoot::Framework(_) if found.how == CodeUse::JsonRoute => {
                return self.json_route(tested(ApiUse::Decorator), &found.location);
            }
            CodeRoot::Framework(name) => {
                let how = match found.how {
                    CodeUse::Import => ApiUse::Import,
                    _ => ApiUse::Attribute,
                };
                return self.framework_name(name, tested(how), &found.location);
            }
            CodeRoot::Own => match own {
                Some(model) => model.clone(),
                None => return,
            },
            CodeRoot::Model(model) if found.path.is_empty() => {
                let how = if is_orm(found.how) {
                    ModelUse::WebClient
                } else if in_tests {
                    ModelUse::Test
                } else {
                    ModelUse::Code
                };
                return self.code_model(model, how, &found.location);
            }
            CodeRoot::Model(model) => model.clone(),
            CodeRoot::Comodel(field) => field.0.clone(),
            CodeRoot::Prepared(method) => match own.and_then(|own| self.prepared(own, method)) {
                Some(model) => model,
                None => return,
            },
            CodeRoot::Xmlid(xmlid) => {
                let id = qualified(self.module, xmlid);
                match self.versions.source.xmlids.get(&id) {
                    Some(Xmlid {
                        model: Some(model), ..
                    }) => model.clone(),
                    _ => return,
                }
            }
            CodeRoot::Returned(returned) => match self.returned(own, returned, 0) {
                Some(model) => model,
                None => return,
            },
            CodeRoot::Called(function) => match self.called(function) {
                Some(model) => model,
                None => return,
            },
        };
        if matches!(found.how, CodeUse::Base64Bytes | CodeUse::Base64Decoded) {
            return self.binary_value(&start, &found.path, found.how, &found.location);
        }
        if let CodeUse::KeySet | CodeUse::KeyCompared = found.how {
            let Some((value, path)) = found.path.split_last() else {
                return;
            };
            let how = match found.how {
                CodeUse::KeySet => KeyUse::Set,
                _ => KeyUse::Compared,
            };
            let how = if in_tests {
                KeyUse::Test(Box::new(how))
            } else {
                how
            };
            return self.key_path(&start, path, value, how, &found.location);
        }
        let is_key = matches!(
            found.how,
            CodeUse::Values | CodeUse::ValuesRead | CodeUse::ValuesItem
        );
        if !is_key
            && let Some((model, member, index)) = self.member_read(&start, &found.path, found.how)
        {
            // Read before the name this starts from was bound, as in
            // `context.get()` after `context = self._context`: said there.
            if index < found.written_from {
                return;
            }
            let how = tested(ApiUse::Read(model.clone()));
            return self.method_call(&model, member, how, &found.location);
        }
        if matches!(found.how, CodeUse::Call | CodeUse::OrmCall) {
            let Some((method, path)) = found.path.split_last() else {
                return;
            };
            let Some(model) = reach(&self.versions.source.models, self.scope.0, &start, path)
            else {
                return;
            };
            let how = if found.how == CodeUse::OrmCall {
                ApiUse::OrmCall(model.clone())
            } else {
                tested(ApiUse::Call(model.clone()))
            };
            return self.method_call(&model, method, how, &found.location);
        }
        let how = match &found.root {
            _ if in_tests => PathUse::Test(found.how),
            CodeRoot::Comodel(field) => PathUse::Domain(field.1.clone()),
            _ => PathUse::Code(found.how),
        };
        self.code_path(
            &start,
            &found.path,
            found.written_from,
            how,
            &found.location,
        );
    }

    /// A binary field written as base64 bytes or decoded from base64, where
    /// the target keeps binary values raw. Only a field the path reaches in
    /// the target, binary or image there, counts.
    fn binary_value(&mut self, start: &ModelName, path: &[String], how: CodeUse, at: &Location) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        if source.full.version.binary_values() || !target.full.version.binary_values() {
            return;
        }
        let Some((field, before)) = path.split_last() else {
            return;
        };
        let Some(model) = reach(&target.models, self.scope.1, start, before) else {
            return;
        };
        let binary = target
            .models
            .get(&model)
            .and_then(|view| lookup(view, &FieldName::new(field.as_str()), self.scope.1));
        if !binary
            .is_some_and(|found| matches!(found.field_type, FieldType::Binary | FieldType::Image))
        {
            return;
        }
        let problem = Problem::BinaryAsBase64 {
            model,
            field: field.clone(),
            write: how == CodeUse::Base64Bytes,
        };
        let evidence = Evidence {
            rule: Some("odoo/orm/fields_binary.py, Binary.convert_to_cache (20.0)"),
            ..Evidence::default()
        };
        self.push(at, problem, Since::Upgrade, evidence);
    }

    /// A `BaseModel` attribute read on records rather than called, such as
    /// `_cr` in `self._cr.execute()`: the records' model, the attribute and
    /// its place in the path.
    fn member_read<'p>(
        &self,
        start: &ModelName,
        path: &'p [String],
        how: CodeUse,
    ) -> Option<(ModelName, &'p str, usize)> {
        let source = &self.versions.source;
        let called = matches!(how, CodeUse::Call | CodeUse::OrmCall);
        for (index, segment) in path.iter().enumerate() {
            if called && index + 1 == path.len() {
                return None;
            }
            let model = reach(&source.models, self.scope.0, start, &path[..index])?;
            let view = source.models.get(&model)?;
            let field = FieldName::new(segment.as_str());
            if lookup(view, &field, self.scope.0).is_some()
                || MAGIC_FIELDS.iter().any(|(name, _)| name == segment)
            {
                continue;
            }
            return source.framework.base_model(segment).is_some().then_some((
                model,
                segment.as_str(),
                index,
            ));
        }
        None
    }

    /// The model of the records a method returns, in the version upgraded
    /// from: every definition of the method on the records' model, overrides
    /// included, must return records of that one model. A definition that
    /// returns what `super()` does adds nothing of its own.
    fn returned(
        &self,
        own: Option<&ModelName>,
        returned: &Returned,
        depth: usize,
    ) -> Option<ModelName> {
        if depth > RETURN_DEPTH {
            return None;
        }
        let models = &self.versions.source.models;
        let start = self.records_root(own, &returned.records.root, depth)?;
        let on = reach(models, self.scope.0, &start, &returned.records.path)?;
        let mut found: Option<ModelName> = None;
        for (_, def) in method_defs(models, &on, &returned.method, self.scope.0) {
            let records = def.returns.as_ref()?;
            if calls_itself(records, &returned.method) {
                continue;
            }
            let start = self.records_root(Some(&on), &records.root, depth + 1)?;
            let model = reach(models, self.scope.0, &start, &records.path)?;
            match &found {
                None => found = Some(model),
                Some(known) if *known != model => return None,
                Some(_) => {}
            }
        }
        found
    }

    /// The model a root stands for. An external id written without its
    /// module is the module's own only in the module's code.
    fn records_root(
        &self,
        own: Option<&ModelName>,
        root: &CodeRoot,
        depth: usize,
    ) -> Option<ModelName> {
        match root {
            CodeRoot::Own => own.cloned(),
            CodeRoot::Model(model) => Some(model.clone()),
            CodeRoot::Comodel(field) => Some(field.0.clone()),
            CodeRoot::Xmlid(xmlid) => {
                let id = if depth == 0 {
                    qualified(self.module, xmlid)
                } else if xmlid.contains('.') {
                    xmlid.clone()
                } else {
                    return None;
                };
                self.versions.source.xmlids.get(&id)?.model.clone()
            }
            CodeRoot::Returned(returned) => self.returned(own, returned, depth),
            CodeRoot::Called(function) => self.called(function),
            CodeRoot::Prepared(_) | CodeRoot::Framework(_) | CodeRoot::Config => None,
        }
    }

    /// The model the values a method of `own` prepares are for: the only one
    /// with a field for every key its definitions outside this module
    /// return, and the same one in both versions.
    fn prepared(&self, own: &ModelName, method: &str) -> Option<ModelName> {
        let fits = |version: &Side<'_, '_>, scope| {
            let models = &version.models;
            let keys: BTreeSet<&str> = method_defs(models, own, method, scope)
                .into_iter()
                .filter(|(module, _)| *module != self.module)
                .flat_map(|(_, def)| &def.values)
                .map(String::as_str)
                .filter(|key| MAGIC_FIELDS.iter().all(|(magic, _)| magic != key))
                .collect();
            if keys.len() < PREPARED_KEYS {
                return None;
            }
            let mut fitting = models.iter().filter(|(model, view)| {
                version.defines(model, scope)
                    && keys
                        .iter()
                        .all(|key| lookup(view, &FieldName::new(*key), scope).is_some())
            });
            let (model, _) = fitting.next()?;
            fitting.next().is_none().then(|| model.clone())
        };
        let model = fits(&self.versions.source, self.scope.0)?;
        (fits(&self.versions.target, self.scope.1).as_ref() == Some(&model)).then_some(model)
    }

    /// The model of what a framework function returns, in the source.
    fn called(&self, function: &str) -> Option<ModelName> {
        match self.versions.source.framework.lookup(function) {
            Lookup::Found(api) => api.returns,
            Lookup::Missing | Lookup::Unknown => None,
        }
    }

    /// A framework name, such as `odoo.osv.expression.AND`: each part is
    /// looked up in turn, and only one that existed before is reported.
    fn framework_name(&mut self, name: &str, how: ApiUse, at: &Location) {
        let (source, target) = (
            self.versions.source.framework,
            self.versions.target.framework,
        );
        if source.is_empty() || target.is_empty() {
            return;
        }
        let parts: Vec<&str> = name.split('.').collect();
        for end in 2..=parts.len() {
            let prefix = parts[..end].join(".");
            let Lookup::Found(before) = source.lookup(&prefix) else {
                return;
            };
            let problem = match target.lookup(&prefix) {
                Lookup::Missing => Problem::ApiGone { api: prefix, how },
                Lookup::Found(after)
                    if after.deprecated.is_some() && before.deprecated.is_none() =>
                {
                    let evidence = Evidence {
                        before: Some(before.location),
                        after: after.deprecated,
                        rule: None,
                    };
                    let problem = Problem::ApiDeprecated { api: prefix, how };
                    return self.push(at, problem, Since::Upgrade, evidence);
                }
                // A module, or a class whose members the framework declares,
                // is followed: the next part is reported only when the source
                // knows it. Anything else ends at an unknown lookup.
                Lookup::Found(after) if after.module == before.module => continue,
                Lookup::Found(_) | Lookup::Unknown => return,
            };
            let evidence = Evidence {
                before: Some(before.location),
                after: None,
                rule: None,
            };
            return self.push(at, problem, Since::Upgrade, evidence);
        }
    }

    /// `@http.route(type='json')`, where the target made it an alias.
    fn json_route(&mut self, how: ApiUse, at: &Location) {
        let versions = (
            self.versions.source.full.version,
            self.versions.target.full.version,
        );
        if versions.0.json_route_deprecated() || !versions.1.json_route_deprecated() {
            return;
        }
        let problem = Problem::ApiDeprecated {
            api: JSON_ROUTE.to_string(),
            how,
        };
        let evidence = Evidence {
            rule: Some("odoo/http.py, route()"),
            ..Evidence::default()
        };
        self.push(at, problem, Since::Upgrade, evidence);
    }

    /// A configuration key the code reads: reported when the source declares
    /// it, the target does not, and the module does not set it itself.
    fn config_key(&mut self, found: &CodeRef, in_tests: bool) {
        let how = match found.how {
            CodeUse::ConfigItem | CodeUse::ConfigItemTested => ConfigRead::Item,
            CodeUse::ConfigGet | CodeUse::ConfigGetTested => ConfigRead::Get,
            _ => return,
        };
        let Some(key) = found.path.first() else {
            return;
        };
        if self.config_set.contains(key.as_str()) {
            return;
        }
        let (source, target) = (
            self.versions.source.framework,
            self.versions.target.framework,
        );
        let Lookup::Found(before) = source.config_key(key) else {
            return;
        };
        match target.config_key(key) {
            Lookup::Missing => {}
            Lookup::Found(after) => {
                // A value only tested reads the same whatever it holds.
                let tested = matches!(
                    found.how,
                    CodeUse::ConfigItemTested | CodeUse::ConfigGetTested
                );
                if !tested
                    && let (Some(from), Some(to)) =
                        (source.config_kind(key), target.config_kind(key))
                    && from != to
                {
                    let evidence = Evidence {
                        before: Some(before.location),
                        after: Some(after.location),
                        rule: None,
                    };
                    let change = ConfigKindChange {
                        key: key.clone(),
                        from,
                        to,
                    };
                    let problem = Problem::ConfigKeyKind { change, in_tests };
                    self.push(&found.location, problem, Since::Upgrade, evidence);
                }
                return;
            }
            Lookup::Unknown => return,
        }
        let evidence = Evidence {
            before: Some(before.location),
            after: None,
            rule: None,
        };
        let problem = Problem::ConfigKeyGone {
            key: key.clone(),
            how,
            in_tests,
        };
        self.push(&found.location, problem, Since::Upgrade, evidence);
    }

    /// `records.method(...)` on records of `model`: reported when the method
    /// existed before, on the model or on every model through `BaseModel`.
    pub(super) fn method_call(
        &mut self,
        model: &ModelName,
        method: &str,
        how: ApiUse,
        at: &Location,
    ) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        let (from, to) = self.scope;
        // A model gone for this module is reported where it is used.
        if !source.defines(model, from) || !target.defines(model, to) {
            return;
        }
        if find_method_in(&target.models, model, method, to).is_some()
            || target.framework.is_empty()
        {
            return;
        }
        // 19.0 moved `_transient_max_hours` from `BaseModel` to
        // `TransientModel`, and a class may set such an attribute itself.
        if target.models.get(model).is_some_and(|view| {
            view.attributes.contains(method)
                || model_classes(view.base)
                    .iter()
                    .any(|class| target.framework.model_class_has(class, method))
        }) {
            return;
        }
        let own = find_method_in(&source.models, model, method, from).map(|(found, _)| found);
        // A method only the modules being upgraded define is theirs.
        if own.is_some_and(|found| {
            found
                .by_module
                .keys()
                .all(|module| self.versions.upgrading.contains(module))
        }) {
            return;
        }
        let base_before = source.framework.base_model(method);
        let defined_before = own.is_some();
        if !defined_before && base_before.is_none() {
            return;
        }
        let location_before = own
            .map(|found| found.first.location.clone())
            .or_else(|| base_before.map(|api| api.location.clone()));
        let (problem, after_location) = match target.framework.base_model(method) {
            None if defined_before => (
                Problem::ApiGone {
                    api: format!("{model}.{method}"),
                    how,
                },
                None,
            ),
            None => (
                Problem::ApiGone {
                    api: format!("BaseModel.{method}"),
                    how,
                },
                None,
            ),
            // Also when the model's own override is gone and calls now reach
            // the deprecated `BaseModel` one.
            Some(api)
                if api.deprecated.is_some()
                    && base_before.is_some_and(|base| base.deprecated.is_none()) =>
            {
                (
                    Problem::ApiDeprecated {
                        api: format!("BaseModel.{method}"),
                        how,
                    },
                    api.deprecated.clone(),
                )
            }
            Some(_) => return,
        };
        let evidence = Evidence {
            before: location_before,
            after: after_location,
            rule: None,
        };
        self.push(at, problem, Since::Upgrade, evidence);
    }

    /// `env["model"]`: reported only when the model existed before.
    fn code_model(&mut self, model: &ModelName, how: ModelUse, at: &Location) {
        if self.versions.source.defines(model, self.scope.0) {
            self.model(model, how, at);
        }
    }

    /// A key of the selection field `path` ends with, on the model the same
    /// path reaches in both versions.
    pub(super) fn key_path(
        &mut self,
        start: &ModelName,
        path: &[String],
        value: &str,
        how: KeyUse,
        at: &Location,
    ) {
        let Some((field, before)) = path.split_last() else {
            return;
        };
        let (source, target) = (&self.versions.source, &self.versions.target);
        let Some(model) = reach(&source.models, self.scope.0, start, before) else {
            return;
        };
        if reach(&target.models, self.scope.1, start, before).as_ref() == Some(&model) {
            self.selection_key(&model, &FieldName::new(field.as_str()), value, how, at);
        }
    }

    /// The first field of `path` that no longer exists, when it was a field
    /// on the model the same path reached in the version upgraded from.
    fn code_path(
        &mut self,
        start: &ModelName,
        path: &[String],
        written_from: usize,
        how: PathUse,
        at: &Location,
    ) {
        let (source, target) = (&self.versions.source, &self.versions.target);
        // A model that is gone is reported where the code opens it.
        if !source.defines(start, self.scope.0) || !target.defines(start, self.scope.1) {
            return;
        }
        let mut prefix = String::new();
        for (index, segment) in path.iter().enumerate() {
            if !prefix.is_empty() {
                prefix.push('.');
            }
            prefix.push_str(segment);
            let Walk::Missing { model: on, field } =
                walk(&target.models, self.scope.1, start, &prefix)
            else {
                continue;
            };
            // Gone before the code wrote anything here: reported where the
            // name it starts from is bound.
            if index < written_from {
                return;
            }
            if walk(&source.models, self.scope.0, start, &prefix) != Walk::Reaches {
                return;
            }
            let Some(found) = source
                .models
                .get(&on)
                .and_then(|view| lookup(view, &field, self.scope.0))
            else {
                return;
            };
            // A field of a module being upgraded disappears only when its
            // class no longer applies, which is reported on the class.
            if self.versions.upgrading.contains(found.owner) {
                return;
            }
            let before = found.first.clone();
            let renamed = self.field_renamed(&on, &field);
            return self.push(
                at,
                Problem::FieldGone {
                    model: on,
                    field,
                    path: prefix,
                    how,
                    renamed,
                },
                Since::Upgrade,
                Evidence {
                    before: Some(before),
                    after: None,
                    rule: None,
                },
            );
        }
    }
}

/// `return super().method(...)` or `return self.method(...)` in `method`
/// itself: what the other definitions return.
fn calls_itself(records: &Records, method: &str) -> bool {
    matches!(
        &records.root,
        CodeRoot::Returned(returned)
            if returned.method == method
                && returned.records.root == CodeRoot::Own
                && returned.records.path.is_empty()
    ) && records.path.is_empty()
}

/// What the web client asks the server for through the ORM service.
fn is_orm(how: CodeUse) -> bool {
    matches!(
        how,
        CodeUse::OrmCall | CodeUse::OrmRead | CodeUse::OrmValues | CodeUse::OrmDomain
    )
}
