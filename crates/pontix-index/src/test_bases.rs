//! Base classes of test cases defined in other files, such as
//! `TestStockCommon` in `odoo.addons.stock.tests.common`: what a test case
//! inherits from them types its attributes and helpers.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use pontix_parsers::{ParseOptions, PlainClass, parse_python_in};

use crate::files::Root;

/// Looks up classes by full dotted name in the files of every module found,
/// reading each file at most once.
pub(crate) struct TestBases<'a> {
    /// Each module's directory and the addons path it was found in.
    modules: HashMap<String, (&'a Root, PathBuf)>,
    /// The classes of each file read, by path.
    files: RefCell<HashMap<PathBuf, Rc<Vec<PlainClass>>>>,
    /// Files being read: a base that leads back to one is not followed.
    reading: RefCell<HashSet<PathBuf>>,
}

impl<'a> TestBases<'a> {
    pub(crate) fn new(modules: impl IntoIterator<Item = (String, &'a Root, PathBuf)>) -> Self {
        Self {
            modules: modules
                .into_iter()
                .map(|(name, root, dir)| (name, (root, dir)))
                .collect(),
            files: RefCell::new(HashMap::new()),
            reading: RefCell::new(HashSet::new()),
        }
    }

    /// The class `full` names, such as
    /// `odoo.addons.stock.tests.common.TestStockCommon`, with what it
    /// inherits. Only classes of `odoo.addons` modules are found.
    pub(crate) fn class(&self, full: &str) -> Option<PlainClass> {
        let mut parts: Vec<&str> = full.strip_prefix("odoo.addons.")?.split('.').collect();
        let class = parts.pop()?;
        let (module, inner) = parts.split_first()?;
        let (root, dir) = self.modules.get(*module)?;
        let mut path = dir.clone();
        path.extend(inner);
        let (file, package) = if path.with_extension("py").is_file() {
            let package = inner.split_last().map_or(&[][..], |(_, rest)| rest);
            (path.with_extension("py"), dotted(module, package))
        } else {
            (path.join("__init__.py"), dotted(module, inner))
        };
        let classes = self.file(root, &file, &package)?;
        classes.iter().find(|found| found.name == class).cloned()
    }

    fn file(&self, root: &Root, file: &Path, package: &str) -> Option<Rc<Vec<PlainClass>>> {
        if let Some(found) = self.files.borrow().get(file) {
            return Some(found.clone());
        }
        if !self.reading.borrow_mut().insert(file.to_path_buf()) {
            return None;
        }
        let classes = root.read(file).ok().map(|source| {
            let lookup = |full: &str| self.class(full);
            let parsed = parse_python_in(
                file,
                &source,
                ParseOptions {
                    read_code: true,
                    package: Some(package),
                    bases: Some(&lookup),
                },
            );
            Rc::new(parsed.plain_classes)
        });
        self.reading.borrow_mut().remove(file);
        let classes = classes?;
        self.files
            .borrow_mut()
            .insert(file.to_path_buf(), classes.clone());
        Some(classes)
    }
}

fn dotted(module: &str, parts: &[&str]) -> String {
    std::iter::once("odoo.addons")
        .chain(std::iter::once(module))
        .chain(parts.iter().copied())
        .collect::<Vec<_>>()
        .join(".")
}
