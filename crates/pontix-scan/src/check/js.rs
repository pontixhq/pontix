//! The module's web client code against the web client of each version:
//! what its ES modules import, what its `patch()` calls override, what
//! its static templates inherit, and the models, methods and fields its
//! ORM calls name.
//!
//! Only what the source version has is checked: an import, a member or an
//! XPath that already found nothing there is not the upgrade's doing, and
//! Pontix cannot tell it from code in a module it was not given. Classes
//! Pontix cannot follow to their root, such as one extending a mixin call,
//! are left alone.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use pontix_core::{Imported, JsFile, Location, OwlTemplate};
use pontix_index::views::{self, Located};
use pontix_index::{Assets, Module, Resolved, TemplateLookup};

use super::Checker;
use crate::path::Scope;
use crate::{Evidence, Problem, Since};

/// Longest chain of classes, re-exports and templates followed.
const MAX_HOPS: usize = 16;

/// Where Odoo 20.0's `Component` refuses static `props` and `defaultProps`.
const OWL_PROPS_RULE: &str =
    "web/static/src/owl2/owl3_compatibility_layer.js, class Component (20.0)";

/// Where Owl 3 lists the directives it removed.
const OWL_DIRECTIVES_RULE: &str = "web/static/lib/owl/owl.js, REMOVED_DIRECTIVES (20.0)";

/// The module OWL comes from.
const OWL: &str = "@odoo/owl";

/// Members every OWL component has on its prototype.
const COMPONENT_MEMBERS: [&str; 2] = ["setup", "render"];

/// Static members OWL reads from a component class.
const COMPONENT_STATICS: [&str; 4] = ["template", "props", "defaultProps", "components"];

/// Where a chain of classes ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// At a class that extends nothing.
    Root,
    /// At OWL's `Component`.
    Component,
    /// Somewhere Pontix cannot follow.
    Unknown,
}

/// The members a class has, its own and those it inherits.
#[derive(Debug)]
struct Members {
    found: BTreeMap<String, Location>,
    end: End,
}

impl Members {
    fn has(&self, member: &str, prototype: bool) -> Option<bool> {
        if self.found.contains_key(member) {
            return Some(true);
        }
        match self.end {
            End::Root => Some(false),
            End::Component => {
                let owl: &[&str] = if prototype {
                    &COMPONENT_MEMBERS
                } else {
                    &COMPONENT_STATICS
                };
                Some(owl.contains(&member))
            }
            End::Unknown => None,
        }
    }
}

impl Checker<'_, '_, '_, '_> {
    /// The module's ES modules and static templates.
    pub(super) fn js(&mut self, module: &Module) {
        let versions = self.versions;
        // The module's own files are the same in both versions.
        for (path, file) in versions.source.assets.module_js(module) {
            for import in file.imports.iter().chain(&file.reexports) {
                self.js_import(&import.source, &import.imported, &import.location, false);
            }
            for patch in &file.patches {
                self.patched(&file, patch);
            }
            self.static_props(&path, &file);
            // What it asks the server for is checked as Python code is.
            for found in &file.orm_refs {
                self.code_ref(None, found, false);
            }
        }
        // Only what the tests import: they run in the browser, but not for
        // users.
        for (_, file) in versions.source.assets.module_test_js(module) {
            for import in file.imports.iter().chain(&file.reexports) {
                self.js_import(&import.source, &import.imported, &import.location, true);
            }
        }
        let templates = versions
            .source
            .assets
            .module_templates(module.name.as_str());
        for template in templates.iter() {
            self.inheriting_template(template);
            self.owl_directives(&template.arch);
        }
    }

    /// Component classes declaring static `props` or `defaultProps` where
    /// the target's `Component` refuses them, the module's own and imported
    /// ones it sets them on. Only a class whose chain is followed to OWL's
    /// `Component` in the source counts.
    // shortcut: `const { Component } = owl;` is not followed (2 classes in
    // OCA 19, queue_job); read such destructuring if clients use it.
    fn static_props(&mut self, path: &Path, file: &Rc<JsFile>) {
        let versions = self.versions;
        if versions.source.full.version.owl_refuses_static_props()
            || !versions.target.full.version.owl_refuses_static_props()
        {
            return;
        }
        for (local, member, at) in &file.foreign_statics {
            if member != "props" && member != "defaultProps" {
                continue;
            }
            let Some(import) = file.imports.iter().find(|import| &import.local == local) else {
                continue;
            };
            let name = match &import.imported {
                Imported::Name(name) => name.as_str(),
                Imported::Default => "default",
                Imported::Namespace => continue,
            };
            let assets = &versions.source.assets;
            let Some(class) = imported_class(assets, self.scope.0, &import.source, name) else {
                continue;
            };
            if members(assets, class, false).end != End::Component {
                continue;
            }
            self.push(
                at,
                Problem::OwlStaticProps {
                    class: local.clone(),
                    members: vec![member.clone()],
                },
                Since::Upgrade,
                Evidence {
                    rule: Some(OWL_PROPS_RULE),
                    ..Evidence::default()
                },
            );
        }
        for (name, class) in &file.classes {
            let declared: Vec<String> = ["props", "defaultProps"]
                .into_iter()
                .filter(|member| class.statics.contains_key(*member))
                .map(String::from)
                .collect();
            let Some(at) = declared.first().map(|member| class.statics[member].clone()) else {
                continue;
            };
            let chain = (path.to_path_buf(), Rc::clone(file), name.clone());
            if members(&versions.source.assets, chain, false).end != End::Component {
                continue;
            }
            self.push(
                &at,
                Problem::OwlStaticProps {
                    class: name.clone(),
                    members: declared,
                },
                Since::Upgrade,
                Evidence {
                    rule: Some(OWL_PROPS_RULE),
                    ..Evidence::default()
                },
            );
        }
    }

    /// Directives of an OWL template that the target's OWL removed and the
    /// source's still compiled.
    // shortcut: a directive an extension sets with <attribute name="t-raw">
    // is not seen; none in OCA 18 or 19, revisit if one turns up.
    fn owl_directives(&mut self, arch: &pontix_core::Element) {
        let versions = self.versions;
        let (before, after) = (
            versions.source.full.version.owl_removed_directives(),
            versions.target.full.version.owl_removed_directives(),
        );
        if after.is_empty() {
            return;
        }
        let mut pending = vec![arch];
        while let Some(element) = pending.pop() {
            for (name, _) in &element.attributes {
                if after.contains(&name.as_str()) && !before.contains(&name.as_str()) {
                    self.push(
                        &element.location,
                        Problem::OwlDirectiveGone {
                            directive: name.clone(),
                        },
                        Since::Upgrade,
                        Evidence {
                            rule: Some(OWL_DIRECTIVES_RULE),
                            ..Evidence::default()
                        },
                    );
                }
            }
            pending.extend(&element.children);
        }
    }

    /// An import of another module: gone, or no longer exporting the name.
    fn js_import(&mut self, specifier: &str, imported: &Imported, at: &Location, in_tests: bool) {
        let versions = self.versions;
        let (source, target) = (&versions.source.assets, &versions.target.assets);
        let Resolved::File {
            module,
            path: before,
        } = source.resolve(specifier)
        else {
            return;
        };
        if !self.scope.0.has(module) {
            return;
        }
        let evidence = |after: Option<Location>| Evidence {
            before: Some(Location::new(&before, line_one())),
            after,
            rule: None,
        };
        let after = match target.resolve(specifier) {
            Resolved::File { path, .. } => path,
            // The source found the file, so the specifier is a plain module
            // path: the target lacks the whole module, such as `web_editor`.
            Resolved::Missing { .. } | Resolved::Unknown => {
                self.push(
                    at,
                    Problem::JsModuleGone {
                        specifier: specifier.to_string(),
                        in_tests,
                    },
                    Since::Upgrade,
                    evidence(None),
                );
                return;
            }
        };
        let name = match imported {
            Imported::Name(name) => name.as_str(),
            Imported::Default => "default",
            Imported::Namespace => return,
        };
        let (Some(was), Some(now)) = (source.js(&before), target.js(&after)) else {
            return;
        };
        if exports(source, &before, &was, name, 0) == Some(true)
            && exports(target, &after, &now, name, 0) == Some(false)
        {
            self.push(
                at,
                Problem::JsExportGone {
                    specifier: specifier.to_string(),
                    name: name.to_string(),
                    in_tests,
                },
                Since::Upgrade,
                evidence(Some(Location::new(&after, line_one()))),
            );
        }
    }

    /// The members a `patch()` overrides that the class patched lost.
    fn patched(&mut self, file: &JsFile, patch: &pontix_core::JsPatch) {
        let versions = self.versions;
        let Some(import) = file
            .imports
            .iter()
            .find(|import| import.local == patch.target)
        else {
            return;
        };
        let name = match &import.imported {
            Imported::Name(name) => name.clone(),
            Imported::Default => "default".to_string(),
            Imported::Namespace => return,
        };
        let side = |assets: &Assets<'_>, scope: Scope<'_>| {
            let (path, file, class) = imported_class(assets, scope, &import.source, &name)?;
            Some((
                members(assets, (path.clone(), file, class), patch.prototype),
                path,
            ))
        };
        let Some((before, _)) = side(&versions.source.assets, self.scope.0) else {
            return;
        };
        let Some((after, after_path)) = side(&versions.target.assets, self.scope.1) else {
            return;
        };
        for (member, at) in &patch.members {
            let Some(was) = before.found.get(member) else {
                // Not an override in the source version either.
                continue;
            };
            if after.has(member, patch.prototype) != Some(false) {
                continue;
            }
            self.push(
                at,
                Problem::PatchedMemberGone {
                    class: import.local.clone(),
                    member: member.clone(),
                    prototype: patch.prototype,
                },
                Since::Upgrade,
                Evidence {
                    before: Some(was.clone()),
                    after: Some(Location::new(&after_path, line_one())),
                    rule: None,
                },
            );
        }
    }

    /// A template that inherits another: the one inherited gone, or what an
    /// XPath or locator of it finds gone from it.
    fn inheriting_template(&mut self, template: &OwlTemplate) {
        let Some(parent) = &template.inherit else {
            return;
        };
        let versions = self.versions;
        let (source, target) = (&versions.source.assets, &versions.target.assets);
        let TemplateLookup::Found(was, module) = source.template(parent) else {
            return;
        };
        // A module the target does not install is reported as a dependency.
        if !self.scope.0.has(module) || !target.has_module(module.as_str()) {
            return;
        }
        let now = match target.template(parent) {
            TemplateLookup::Found(now, _) => now,
            TemplateLookup::Missing => {
                self.push(
                    &template.location,
                    Problem::TemplateGone {
                        template: parent.clone(),
                    },
                    Since::Upgrade,
                    Evidence {
                        before: Some(was.location.clone()),
                        after: None,
                        rule: None,
                    },
                );
                return;
            }
        };
        let (Some(mut before), Some(mut after)) = (built(source, &was, 0), built(target, &now, 0))
        else {
            return;
        };
        for spec in &template.arch.children {
            let Located::Found(found) = views::locate(&before, spec) else {
                // Already found nothing, or relies on another extension.
                break;
            };
            if views::locate(&after, spec) == Located::Missing {
                let evidence = Evidence {
                    before: before.at(&found).map(|element| element.location.clone()),
                    after: Some(now.location.clone()),
                    rule: None,
                };
                self.push(
                    &spec.location,
                    Problem::TemplateTargetGone {
                        template: parent.clone(),
                        spec: spec_text(spec),
                        xpath: spec.tag == "xpath",
                    },
                    Since::Upgrade,
                    evidence,
                );
                break;
            }
            // Later specs see what earlier ones did.
            if !views::apply_spec(&mut before, spec) || !views::apply_spec(&mut after, spec) {
                break;
            }
        }
    }
}

/// Line one, where a file's evidence points when no line is better.
fn line_one() -> std::num::NonZeroU32 {
    std::num::NonZeroU32::MIN
}

/// An XPath as its `expr`, a locator as written without its `position`.
fn spec_text(spec: &pontix_core::Element) -> String {
    if spec.tag == "xpath" {
        return spec.attribute("expr").unwrap_or_default().to_string();
    }
    let attributes: String = spec
        .attributes
        .iter()
        .filter(|(name, _)| name != "position")
        .map(|(name, value)| format!(" {name}=\"{value}\""))
        .collect();
    format!("<{}{attributes}>", spec.tag)
}

/// The template as the web client builds it: a primary template made from
/// another is that one with its specs applied. `None` when that cannot be
/// told.
fn built(assets: &Assets<'_>, template: &OwlTemplate, hops: usize) -> Option<pontix_core::Element> {
    let Some(parent) = &template.inherit else {
        return Some(template.arch.clone());
    };
    if hops > MAX_HOPS {
        return None;
    }
    let TemplateLookup::Found(parent, _) = assets.template(parent) else {
        return None;
    };
    let mut arch = built(assets, &parent, hops + 1)?;
    for spec in &template.arch.children {
        if !views::apply_spec(&mut arch, spec) {
            return None;
        }
    }
    Some(arch)
}

/// Whether the module at `path` exports `name`, following re-exports;
/// `None` when that cannot be told.
fn exports(
    assets: &Assets<'_>,
    path: &Path,
    file: &JsFile,
    name: &str,
    hops: usize,
) -> Option<bool> {
    if file.exports.local.contains_key(name) || file.exports.reexports.contains_key(name) {
        return Some(true);
    }
    if file.exports.star.is_empty() {
        return Some(false);
    }
    if hops > MAX_HOPS {
        return None;
    }
    let mut known = true;
    for specifier in &file.exports.star {
        let Some(next) = resolve(assets, path, specifier) else {
            known = false;
            continue;
        };
        let Some(next_file) = assets.js(&next) else {
            known = false;
            continue;
        };
        match exports(assets, &next, &next_file, name, hops + 1) {
            Some(true) => return Some(true),
            Some(false) => {}
            None => known = false,
        }
    }
    known.then_some(false)
}

/// Where an import of the module at `from` leads: `@module/...` or relative.
fn resolve(assets: &Assets<'_>, from: &Path, specifier: &str) -> Option<PathBuf> {
    match assets.resolve(specifier) {
        Resolved::File { path, .. } => Some(path),
        Resolved::Missing { .. } => None,
        Resolved::Unknown => assets.resolve_relative(from, specifier),
    }
}

/// The class an import names, when its module is in `scope`: the file that
/// defines it and its local name there.
fn imported_class(
    assets: &Assets<'_>,
    scope: Scope<'_>,
    specifier: &str,
    name: &str,
) -> Option<(PathBuf, Rc<JsFile>, String)> {
    let Resolved::File { module, path } = assets.resolve(specifier) else {
        return None;
    };
    if !scope.has(module) {
        return None;
    }
    let file = assets.js(&path)?;
    exported_class(assets, path, file, name, 0)
}

/// The class a module exports as `name`, following re-exports: the file
/// that defines it and its local name there.
fn exported_class(
    assets: &Assets<'_>,
    path: PathBuf,
    file: Rc<JsFile>,
    name: &str,
    hops: usize,
) -> Option<(PathBuf, Rc<JsFile>, String)> {
    if hops > MAX_HOPS {
        return None;
    }
    if let Some(local) = file.exports.local.get(name) {
        return file
            .classes
            .contains_key(local)
            .then(|| (path, Rc::clone(&file), local.clone()));
    }
    let (specifier, imported) = file.exports.reexports.get(name)?;
    let next = resolve(assets, &path, specifier)?;
    let next_file = assets.js(&next)?;
    exported_class(assets, next, next_file, imported, hops + 1)
}

/// The members of a class and the classes it extends, the nearest
/// definition first.
fn members(assets: &Assets<'_>, class: (PathBuf, Rc<JsFile>, String), prototype: bool) -> Members {
    let mut found = BTreeMap::new();
    let mut current = class;
    for _ in 0..MAX_HOPS {
        let (path, file, name) = &current;
        let Some(class) = file.classes.get(name) else {
            return Members {
                found,
                end: End::Unknown,
            };
        };
        let own = if prototype {
            &class.prototype
        } else {
            &class.statics
        };
        for (member, at) in own {
            found.entry(member.clone()).or_insert_with(|| at.clone());
        }
        if class.extends_unknown {
            return Members {
                found,
                end: End::Unknown,
            };
        }
        let Some(parent) = &class.extends else {
            return Members {
                found,
                end: End::Root,
            };
        };
        if file.classes.contains_key(parent) {
            current = (path.clone(), Rc::clone(file), parent.clone());
            continue;
        }
        let Some(import) = file.imports.iter().find(|import| &import.local == parent) else {
            return Members {
                found,
                end: End::Unknown,
            };
        };
        let imported = match &import.imported {
            Imported::Name(name) => name.clone(),
            Imported::Default => "default".to_string(),
            Imported::Namespace => {
                return Members {
                    found,
                    end: End::Unknown,
                };
            }
        };
        if import.source == OWL && imported == "Component" {
            return Members {
                found,
                end: End::Component,
            };
        }
        let next = resolve(assets, path, &import.source)
            .and_then(|next| Some((assets.js(&next)?, next)))
            .and_then(|(next_file, next)| exported_class(assets, next, next_file, &imported, 0));
        match next {
            Some(next) => current = next,
            None => {
                return Members {
                    found,
                    end: End::Unknown,
                };
            }
        }
    }
    Members {
        found,
        end: End::Unknown,
    }
}
