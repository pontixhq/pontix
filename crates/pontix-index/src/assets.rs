//! The web client code of an installation: ES modules under `static/src`
//! and the templates of its static XML files, read when a check asks for
//! them. Pontix checks the web client against what a module imports or
//! inherits, so only those files are ever read, each once, and those of `web`
//! that call the server when a check asks how it is called.
//!
//! Every file is read through its module's folder: one that leads outside it
//! through a symbolic link, or that is over [`MAX_FILE_SIZE`], is left
//! unread, as if it were not there.
//!
//! [`MAX_FILE_SIZE`]: crate::MAX_FILE_SIZE

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use pontix_core::{JsFile, ModuleName, OwlTemplate};
use pontix_parsers::{parse_js, parse_templates};

use crate::files::Root;
use crate::install::Installation;
use crate::scan::Module;

/// Deepest folder under `static/src` Pontix walks into.
const MAX_DEPTH: usize = 16;

/// Most files Pontix lists under one module's `static/src`.
const MAX_FILES: usize = 20_000;

/// Where an import specifier such as `@web/core/utils/hooks` leads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved<'a> {
    /// To this file of this installed module.
    File {
        /// The module.
        module: &'a ModuleName,
        /// The file.
        path: PathBuf,
    },
    /// To an installed module that has no such file.
    Missing {
        /// The module.
        module: &'a ModuleName,
    },
    /// Somewhere Pontix does not follow: a library such as `@odoo/owl`, a
    /// module the installation does not have, or `static/lib`.
    Unknown,
}

/// What a template name gives.
#[derive(Debug, Clone)]
pub enum TemplateLookup<'a> {
    /// The template, not an extension, and the module defining it.
    Found(Rc<OwlTemplate>, &'a ModuleName),
    /// No module of the installation defines it.
    Missing,
}

/// The web client code of one installation.
#[derive(Debug)]
pub struct Assets<'a> {
    modules: HashMap<&'a str, &'a Module>,
    files: RefCell<HashMap<PathBuf, Option<Rc<JsFile>>>>,
    templates: RefCell<HashMap<&'a str, Rc<Vec<OwlTemplate>>>>,
    /// The modules whose static XML files write each `t-name`, found
    /// without parsing them, for a template its name does not place.
    named: RefCell<Option<HashMap<String, Vec<&'a str>>>>,
    /// What [`Assets::web_passes`] answers from.
    keywords: OnceCell<BTreeSet<(String, String)>>,
}

impl<'a> Assets<'a> {
    /// The web client code of these modules.
    pub fn new(installation: &Installation<'a>) -> Self {
        Self {
            modules: installation
                .modules
                .iter()
                .map(|module| (module.name.as_str(), *module))
                .collect(),
            files: RefCell::default(),
            templates: RefCell::default(),
            named: RefCell::default(),
            keywords: OnceCell::new(),
        }
    }

    /// Whether the installation has this module.
    pub fn has_module(&self, name: &str) -> bool {
        self.modules.contains_key(name)
    }

    /// Where `@module/path` leads, as Odoo's module loader maps it:
    /// `module/static/src/path.js`, or `path/index.js`. Odoo names the
    /// files of `static/tests` from `static/src` too: `@module/../tests/x`
    /// is `module/static/tests/x.js`.
    pub fn resolve(&self, specifier: &str) -> Resolved<'a> {
        let Some((name, path)) = specifier
            .strip_prefix('@')
            .and_then(|rest| rest.split_once('/'))
        else {
            return Resolved::Unknown;
        };
        let Some(module) = self.modules.get(name) else {
            return Resolved::Unknown;
        };
        let (folder, path) = match path.strip_prefix("../tests/") {
            Some(path) => ("tests", path),
            None => ("src", path),
        };
        if !plain(path) {
            return Resolved::Unknown;
        }
        // Joined part by part, so that the path uses this system's separator.
        let mut base = module.path.join("static").join(folder);
        base.extend(path.split('/'));
        let name = base
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let Some(name) = name else {
            return Resolved::Unknown;
        };
        for candidate in [
            base.with_file_name(format!("{name}.js")),
            base.join("index.js"),
        ] {
            if candidate.is_file() {
                return Resolved::File {
                    module: &module.name,
                    path: candidate,
                };
            }
        }
        Resolved::Missing {
            module: &module.name,
        }
    }

    /// Where a relative import (`./x`, `../y`) of the file `from` leads,
    /// within the module that holds `from`.
    pub fn resolve_relative(&self, from: &Path, specifier: &str) -> Option<PathBuf> {
        if !specifier.starts_with("./") && !specifier.starts_with("../") {
            return None;
        }
        let module = self.module_of(from)?;
        let mut joined = from.parent()?.to_path_buf();
        for part in Path::new(specifier).components() {
            match part {
                Component::CurDir => {}
                Component::ParentDir => {
                    joined.pop();
                }
                Component::Normal(name) => joined.push(name),
                _ => return None,
            }
        }
        if !joined.starts_with(&module.path) {
            return None;
        }
        let name = joined.file_name()?.to_str()?.to_string();
        [
            joined.with_file_name(format!("{name}.js")),
            joined.join("index.js"),
        ]
        .into_iter()
        .find(|candidate| candidate.is_file())
    }

    /// The ES module at `path`, read once; `None` when it cannot be read or
    /// does not parse.
    pub fn js(&self, path: &Path) -> Option<Rc<JsFile>> {
        if let Some(found) = self.files.borrow().get(path) {
            return found.clone();
        }
        let read = self
            .module_of(path)
            .and_then(|module| Root::new(&module.path).ok())
            .and_then(|root| root.read(path).ok())
            .map(|text| parse_js(path, &text))
            .filter(|file| file.parsed)
            .map(Rc::new);
        self.files
            .borrow_mut()
            .insert(path.to_path_buf(), read.clone());
        read
    }

    /// Every ES module of a module's `static/src`, in path order.
    pub fn module_js(&self, module: &Module) -> Vec<(PathBuf, Rc<JsFile>)> {
        self.module_folder_js(module, "src")
    }

    /// Every ES module of a module's `static/tests`, in path order.
    pub fn module_test_js(&self, module: &Module) -> Vec<(PathBuf, Rc<JsFile>)> {
        self.module_folder_js(module, "tests")
    }

    fn module_folder_js(&self, module: &Module, folder: &str) -> Vec<(PathBuf, Rc<JsFile>)> {
        static_files(module, folder, "js")
            .into_iter()
            .filter_map(|path| {
                let file = self.js(&path)?;
                Some((path, file))
            })
            .collect()
    }

    /// Whether the `web` module's code calls a server method of this name
    /// with this keyword, on any model: `name_search` with `domain` since
    /// 19.0, which the search bar calls on the model of any relation.
    pub fn web_passes(&self, method: &str, keyword: &str) -> bool {
        let passed = self.keywords.get_or_init(|| {
            let Some(web) = self.modules.get("web") else {
                return BTreeSet::new();
            };
            let Ok(root) = Root::new(&web.path) else {
                return BTreeSet::new();
            };
            static_files(web, "src", "js")
                .iter()
                .filter_map(|path| Some((path, root.read(path).ok()?)))
                .filter(|(_, text)| text.contains("orm.call("))
                .flat_map(|(path, text)| parse_js(path, &text).orm_keywords)
                .collect()
        });
        passed.contains(&(method.to_string(), keyword.to_string()))
    }

    /// Every template of a module's static XML files, in path order.
    pub fn module_templates(&self, name: &str) -> Rc<Vec<OwlTemplate>> {
        if let Some(found) = self.templates.borrow().get(name) {
            return Rc::clone(found);
        }
        let Some((&key, module)) = self.modules.get_key_value(name) else {
            return Rc::default();
        };
        let root = Root::new(&module.path).ok();
        let templates: Vec<OwlTemplate> = static_files(module, "src", "xml")
            .into_iter()
            .filter_map(|path| root.as_ref()?.read(&path).ok().map(|text| (path, text)))
            .flat_map(|(path, text)| parse_templates(&path, &text).templates)
            .collect();
        let templates = Rc::new(templates);
        self.templates
            .borrow_mut()
            .insert(key, Rc::clone(&templates));
        templates
    }

    /// The template named `name`, not an extension: first in the module its
    /// name starts with, then in every module of the installation.
    pub fn template(&self, name: &str) -> TemplateLookup<'a> {
        let find = |module: &'a Module| {
            self.module_templates(module.name.as_str())
                .iter()
                .find(|template| !template.extension && template.name.as_deref() == Some(name))
                .cloned()
                .map(|template| TemplateLookup::Found(Rc::new(template), &module.name))
        };
        let first = name
            .split_once('.')
            .and_then(|(prefix, _)| self.modules.get(prefix).copied());
        if let Some(found) = first.and_then(find) {
            return found;
        }
        let candidates = self.modules_naming(name);
        candidates
            .into_iter()
            .filter_map(|module| self.modules.get(module).copied())
            .find_map(find)
            .unwrap_or(TemplateLookup::Missing)
    }

    /// The modules, in name order, whose static XML files write
    /// `t-name="name"`: the only ones that can define it.
    fn modules_naming(&self, name: &str) -> Vec<&'a str> {
        if self.named.borrow().is_none() {
            let mut named: HashMap<String, Vec<&'a str>> = HashMap::new();
            let mut modules: Vec<(&&'a str, &&'a Module)> = self.modules.iter().collect();
            modules.sort_by_key(|(name, _)| **name);
            for (&module_name, module) in modules {
                let Ok(root) = Root::new(&module.path) else {
                    continue;
                };
                for path in static_files(module, "src", "xml") {
                    let Ok(text) = root.read(&path) else {
                        continue;
                    };
                    for written in written_names(&text) {
                        let modules = named.entry(written.to_string()).or_default();
                        if modules.last() != Some(&module_name) {
                            modules.push(module_name);
                        }
                    }
                }
            }
            *self.named.borrow_mut() = Some(named);
        }
        self.named
            .borrow()
            .as_ref()
            .and_then(|named| named.get(name).cloned())
            .unwrap_or_default()
    }

    /// The installed module whose folder holds `path`.
    fn module_of(&self, path: &Path) -> Option<&'a Module> {
        self.modules
            .values()
            .filter(|module| path.starts_with(&module.path))
            .max_by_key(|module| module.path.as_os_str().len())
            .copied()
    }
}

/// The values of every `t-name` attribute written in a file, read as text:
/// a superset of the templates it defines.
fn written_names(text: &str) -> impl Iterator<Item = &str> {
    text.match_indices("t-name=")
        .filter_map(move |(at, found)| {
            let rest = &text[at + found.len()..];
            let quote = rest
                .chars()
                .next()
                .filter(|quote| matches!(quote, '"' | '\''))?;
            let rest = &rest[1..];
            rest.find(quote).map(|end| &rest[..end])
        })
}

/// A path of plain names: no `..`, no root.
fn plain(path: &str) -> bool {
    Path::new(path)
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
}

/// The files with this extension under a module's `static/<folder>`, in
/// path order, that stay inside the module.
fn static_files(module: &Module, folder: &str, extension: &str) -> Vec<PathBuf> {
    let Ok(root) = Root::new(&module.path) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut pending = vec![(module.path.join("static").join(folder), 0)];
    while let Some((dir, depth)) = pending.pop() {
        if depth > MAX_DEPTH || found.len() >= MAX_FILES {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !matches!(root.resolve(&path), Ok(Some(_))) {
                continue;
            }
            if path.is_dir() {
                pending.push((path, depth + 1));
            } else if path.extension().is_some_and(|found| found == extension) {
                found.push(path);
            }
        }
    }
    found.sort();
    found.truncate(MAX_FILES);
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{InstallOptions, install_with};
    use pontix_core::OdooVersion;

    fn write(dir: &Path, relative: &str, content: &str) {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
        fs::write(path, content).expect("a file");
    }

    #[test]
    fn imports_and_templates_resolve_as_the_web_client_loads_them() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        write(
            dir.path(),
            "web/__manifest__.py",
            "{'name': 'Web', 'version': '18.0.1.0'}",
        );
        write(
            dir.path(),
            "web/static/src/core/hooks.js",
            "export function useThing() {}",
        );
        write(
            dir.path(),
            "web/static/src/views/index.js",
            "export const views = 1;",
        );
        write(
            dir.path(),
            "web/static/src/views/form.js",
            "import { views } from \"./index\";\nexport class Form {}\n\
             export const find = (orm, model, domain) => orm.call(model, \"name_search\", [], { domain });",
        );
        write(
            dir.path(),
            "web/static/src/views/form.xml",
            "<templates><t t-name=\"web.Form\"><div/></t>\
             <t t-inherit=\"web.Form\" t-inherit-mode=\"extension\"/></templates>",
        );
        write(
            dir.path(),
            "web/static/tests/helpers.js",
            "export function mountView() {}",
        );
        write(
            dir.path(),
            "web/static/src/other.xml",
            "<templates><t t-name=\"mail.Moved\"><div/></t></templates>",
        );
        let addons = crate::scan(&[dir.path().to_path_buf()], OdooVersion::V18);
        let installation = install_with(
            &addons,
            &[ModuleName::new("web")],
            &InstallOptions::default(),
        );
        let assets = Assets::new(&installation);

        let src = dir.path().join("web").join("static").join("src");
        let file = |parts: &[&str]| {
            let mut path = src.clone();
            path.extend(parts);
            Resolved::File {
                module: &installation.modules[0].name,
                path,
            }
        };
        assert_eq!(
            assets.resolve("@web/core/hooks"),
            file(&["core", "hooks.js"])
        );
        assert_eq!(assets.resolve("@web/views"), file(&["views", "index.js"]));
        assert!(
            matches!(assets.resolve("@web/gone"), Resolved::Missing { module } if module.as_str() == "web")
        );
        assert_eq!(assets.resolve("@odoo/owl"), Resolved::Unknown);
        assert_eq!(assets.resolve("@web/../lib/x"), Resolved::Unknown);
        // Odoo names the files of `static/tests` from `static/src`.
        let mut helpers = dir.path().join("web").join("static").join("tests");
        helpers.push("helpers.js");
        assert_eq!(
            assets.resolve("@web/../tests/helpers"),
            Resolved::File {
                module: &installation.modules[0].name,
                path: helpers,
            }
        );
        assert_eq!(assets.resolve("@web/../tests/../src/x"), Resolved::Unknown);
        assert_eq!(
            assets
                .module_test_js(installation.modules[0])
                .into_iter()
                .map(|(path, _)| path.ends_with("helpers.js"))
                .collect::<Vec<_>>(),
            [true]
        );

        let form = assets
            .js(&dir.path().join("web/static/src/views/form.js"))
            .expect("parsed");
        assert!(form.classes.contains_key("Form"));
        let index =
            assets.resolve_relative(&dir.path().join("web/static/src/views/form.js"), "./index");
        assert_eq!(
            index,
            Some(dir.path().join("web/static/src/views/index.js"))
        );

        assert!(
            matches!(assets.template("web.Form"), TemplateLookup::Found(_, module) if module.as_str() == "web")
        );
        // Named after another module, defined in this one: still found.
        assert!(matches!(
            assets.template("mail.Moved"),
            TemplateLookup::Found(..)
        ));
        assert!(matches!(
            assets.template("web.Gone"),
            TemplateLookup::Missing
        ));
        let web_module = installation.modules[0];
        assert_eq!(assets.module_js(web_module).len(), 3);
        assert!(assets.web_passes("name_search", "domain"));
        assert!(!assets.web_passes("name_search", "args"));
    }
}
