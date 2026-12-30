//! Finding modules in addons paths.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use pontix_core::{
    CodeRef, DataFile, Diagnostic, DiagnosticKind, Manifest, ModelDef, ModuleName, OdooVersion,
    XmlRef,
};
use pontix_parsers::{parse_csv, parse_manifest, parse_python_with, parse_xml};

use crate::bases;
use crate::files::{Root, whole_file};
use crate::framework::Framework;
use crate::load::{Class, PythonSource, load, load_tests};
use crate::test_bases::TestBases;

/// One Odoo module and what Odoo would load from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    /// Technical name: the directory name.
    pub name: ModuleName,
    /// The module directory, under the addons path it was found in.
    pub path: PathBuf,
    /// The manifest file Odoo reads for this module.
    pub manifest_path: PathBuf,
    /// The manifest, as written.
    pub manifest: Manifest,
    /// Python files Odoo imports, in import order.
    pub python_files: Vec<PathBuf>,
    /// Model classes from those files, in the order Python defines them.
    pub models: Vec<ModelDef>,
    /// `env.ref(...)` calls in those files, then in the module's tests
    /// ([`pontix_core::RefKind::Test`]) when its code is read.
    pub xmlid_refs: Vec<XmlRef>,
    /// Fields and models used by code outside model classes in those files.
    /// Methods of models keep theirs in [`pontix_core::MethodDef::code_refs`].
    pub code_refs: Vec<CodeRef>,
    /// Decimal precisions the module's code finds by name, outside its
    /// tests: `digits="Product Price"`, `precision_get("Discount")`.
    pub precision_refs: Vec<(String, pontix_core::Location)>,
    /// Fields and models used by the module's tests.
    pub test_refs: Vec<CodeRef>,
    /// The XML files of `data`, then `demo`, in load order, with what each
    /// declares.
    pub data: Vec<(PathBuf, DataFile)>,
    /// Imports of other addons' Python code, in the files and then in the
    /// tests, when its code is read.
    pub addon_imports: Vec<AddonImport>,
}

/// An absolute import of another addon's Python code, such as
/// `from odoo.addons.sale.models import sale_order`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddonImport {
    /// The addon imported from.
    pub addon: ModuleName,
    /// The dotted path inside it, `["models"]` above; empty for the addon
    /// itself. Names after `import` in a `from` import are not part of it.
    pub path: Vec<String>,
    /// The names after `import` in a `from` import below the addon, `*`
    /// included; empty otherwise.
    pub names: Vec<String>,
    /// Whether a test file has it.
    pub in_tests: bool,
    /// The statement, exactly as written.
    pub statement: String,
    /// Where the statement is.
    pub location: pontix_core::Location,
}

/// What `from odoo.addons.<addon>.<path> import <name>` can find in one
/// version: the names the file or the package's `__init__.py` binds at
/// module level, and the modules of a package.
#[derive(Debug, Clone)]
pub struct Bound {
    /// `None` when Pontix cannot tell: the file cannot be read or parsed,
    /// or it imports `*` or defines `__getattr__`.
    names: Option<Vec<String>>,
    /// The package's folder, for a package.
    package: Option<PathBuf>,
}

impl Bound {
    /// Whether `name` is there; `None` when Pontix cannot tell.
    pub fn has(&self, name: &str) -> Option<bool> {
        if let Some(dir) = &self.package
            && (dir.join(name).is_dir() || dir.join(format!("{name}.py")).is_file())
        {
            return Some(true);
        }
        Some(self.names.as_ref()?.iter().any(|bound| bound == name))
    }
}

impl Addons {
    /// What an import below `addon` can find at `path`; `None` when the
    /// addon or the path is not there.
    pub fn bound(&self, addon: &ModuleName, path: &[String]) -> Option<Bound> {
        let module = self.modules.iter().find(|found| &found.name == addon)?;
        let mut target = module.path.clone();
        target.extend(path);
        let (file, package) = if target.is_dir() {
            (target.join("__init__.py"), Some(target))
        } else {
            let file = target.with_extension("py");
            if !file.is_file() {
                return None;
            }
            (file, None)
        };
        let names = Root::new(&module.path)
            .ok()
            .and_then(|root| root.read(&file).ok())
            .and_then(|text| {
                let parsed = parse_python_with(&file, &text, false);
                let unknown = parsed
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.kind == DiagnosticKind::SyntaxError)
                    || parsed
                        .imports
                        .iter()
                        .any(|import| import.names.iter().any(|imported| imported == "*"))
                    || parsed
                        .bound_names
                        .iter()
                        .any(|bound| bound == "__getattr__");
                (!unknown).then_some(parsed.bound_names)
            });
        Some(Bound { names, package })
    }
}

/// Every module found in a set of addons paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Addons {
    /// The Odoo version whose rules found these modules.
    pub version: OdooVersion,
    /// Modules, in addons-path order, then by name.
    pub modules: Vec<Module>,
    /// Everything that could not be read, across all modules.
    pub diagnostics: Vec<Diagnostic>,
    /// The framework the modules run on, when read with [`framework`]:
    /// empty otherwise, and then nothing is checked against it.
    ///
    /// [`framework`]: crate::framework()
    pub framework: Framework,
}

/// Finds the modules in `addons_paths` as `version` would: a module is a
/// directory directly inside an addons path holding a manifest file. When a
/// name appears in several paths, the first one wins, as in Odoo.
pub fn scan(addons_paths: &[PathBuf], version: OdooVersion) -> Addons {
    scan_with(addons_paths, version, ScanOptions::default())
}

/// What [`scan_with`] reads beyond the declarations of each module.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScanOptions<'a> {
    /// Read method bodies, tests and what data files refer to only of the
    /// modules in these addons paths, written exactly as in the list given to [`scan_with`]. Empty
    /// means every module: [`scan`] reads them all.
    pub read_code_in: &'a [PathBuf],
}

/// [`scan`], with `options`. Reading bodies and tests costs time that core
/// modules, which are never checked, do not need.
pub fn scan_with(
    addons_paths: &[PathBuf],
    version: OdooVersion,
    options: ScanOptions<'_>,
) -> Addons {
    let mut addons = Addons {
        version,
        modules: Vec::new(),
        diagnostics: Vec::new(),
        framework: Framework::default(),
    };
    let mut seen = HashSet::new();
    let mut pending = Pending::default();
    let mut roots = Vec::new();
    // The addons path each module was found in, in `Addons::modules` order.
    let mut module_roots = Vec::new();
    for addons_path in addons_paths {
        let root = match Root::new(addons_path) {
            Ok(root) => root,
            Err(diagnostic) => {
                addons.diagnostics.push(diagnostic);
                continue;
            }
        };
        roots.push(root);
        let root_index = roots.len() - 1;
        let root = &roots[root_index];
        let Ok(entries) = fs::read_dir(addons_path) else {
            addons
                .diagnostics
                .push(whole_file(DiagnosticKind::UnreadableFile, addons_path));
            continue;
        };
        let mut dirs: Vec<PathBuf> = entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .collect();
        dirs.sort();
        let read_code =
            options.read_code_in.is_empty() || options.read_code_in.contains(addons_path);
        for dir in dirs {
            let module = Found {
                dir: &dir,
                version,
                read_code,
            };
            let before = addons.modules.len();
            scan_module(root, &module, &mut seen, &mut addons, &mut pending);
            if addons.modules.len() > before {
                module_roots.push((root_index, read_code));
            }
        }
    }
    // Tests are read once every module is found: a test case may inherit a
    // class from another module's tests, such as `TestStockCommon`.
    let bases = TestBases::new(addons.modules.iter().zip(&module_roots).map(
        |(module, (root, _))| {
            (
                module.name.as_str().to_string(),
                &roots[*root],
                module.path.clone(),
            )
        },
    ));
    let lookup = |full: &str| bases.class(full);
    let tests: Vec<_> = addons
        .modules
        .iter()
        .zip(&module_roots)
        .map(|(module, (root, read_code))| {
            read_code.then(|| load_tests(&roots[*root], &module.path, &module.name, &lookup))
        })
        .collect();
    for (module, tests) in addons.modules.iter_mut().zip(tests) {
        if let Some((test_refs, test_records, test_imports)) = tests {
            module.test_refs = test_refs;
            module.xmlid_refs.extend(test_records);
            module.addon_imports.extend(test_imports);
        }
    }
    // Bases may live in any module, so candidates are decided last.
    let models = bases::resolve(pending.classes, &pending.sources, &mut addons.diagnostics);
    for (module, models) in addons.modules.iter_mut().zip(models) {
        module.models = models;
    }
    addons
}

/// Classes and files of every module, kept until all modules are read.
#[derive(Default)]
struct Pending {
    /// Per module, in `Addons::modules` order.
    classes: Vec<Vec<Class>>,
    sources: Vec<PythonSource>,
}

/// A directory that may hold a module, and how to read it.
struct Found<'a> {
    dir: &'a Path,
    version: OdooVersion,
    read_code: bool,
}

fn scan_module(
    root: &Root,
    found: &Found<'_>,
    seen: &mut HashSet<ModuleName>,
    addons: &mut Addons,
    pending: &mut Pending,
) {
    let (dir, version) = (found.dir, found.version);
    match root.resolve(dir) {
        Ok(Some(canonical)) if canonical.is_dir() => {}
        Ok(_) => return,
        Err(diagnostic) => return addons.diagnostics.push(diagnostic),
    }
    let Some(manifest_path) = version
        .manifest_file_names()
        .iter()
        .map(|file_name| dir.join(file_name))
        .find(|path| path.is_file())
    else {
        return;
    };
    // A directory name that is not UTF-8 cannot be a Python package name.
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
        return;
    };
    let name = ModuleName::new(name);
    if !seen.insert(name.clone()) {
        return addons
            .diagnostics
            .push(whole_file(DiagnosticKind::DuplicateModule, &manifest_path));
    }
    let source = match root.read(&manifest_path) {
        Ok(source) => source,
        Err(diagnostic) => return addons.diagnostics.push(diagnostic),
    };
    let parsed = parse_manifest(&manifest_path, &source);
    addons.diagnostics.extend(parsed.diagnostics);
    // Odoo ignores a module whose manifest it cannot read.
    let Some(manifest) = parsed.manifest else {
        return;
    };
    let loaded = load(root, dir, &name, found.read_code);
    addons.diagnostics.extend(loaded.diagnostics);
    let offset = pending.sources.len();
    pending.sources.extend(loaded.sources);
    pending.classes.push(
        loaded
            .classes
            .into_iter()
            .map(|class| match class {
                Class::Candidate { candidate, source } => Class::Candidate {
                    candidate,
                    source: source + offset,
                },
                model => model,
            })
            .collect(),
    );
    let mut data = data_files(root, dir, &manifest, &mut addons.diagnostics);
    if !found.read_code {
        // Only what the modules being upgraded write is checked: of the
        // others, what they declare is enough.
        for (_, file) in &mut data {
            file.keys = Vec::new();
            file.refs = Vec::new();
            file.models = Vec::new();
            for record in &mut file.records {
                record.fields = Vec::new();
                if let Some(view) = &mut record.view {
                    view.fields = Vec::new();
                }
            }
            file.records.shrink_to_fit();
        }
    }
    for record in data.iter_mut().flat_map(|(_, file)| &mut file.records) {
        if let Some(arch) = record.view.as_mut().and_then(|view| view.arch.as_mut()) {
            crate::views::qualify_references(arch, name.as_str());
        }
    }
    addons.modules.push(Module {
        name,
        path: dir.to_path_buf(),
        manifest_path,
        manifest,
        python_files: loaded.files,
        // Filled in once candidates are resolved.
        models: Vec::new(),
        xmlid_refs: loaded.xmlid_refs,
        code_refs: loaded.code_refs,
        precision_refs: loaded.precision_refs,
        // Filled in once every module is found.
        test_refs: Vec::new(),
        data,
        addon_imports: loaded.addon_imports,
    });
}

/// Reads the XML and CSV files the manifest lists in `data` and `demo`.
/// Other files, such as SQL, are not read. A path that leaves the module directory is not
/// followed; one Odoo cannot read is reported, since Odoo would fail to
/// install the module.
fn data_files(
    root: &Root,
    dir: &Path,
    manifest: &Manifest,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<(PathBuf, DataFile)> {
    let mut files = Vec::new();
    for listed in manifest.data.iter().chain(&manifest.demo) {
        let relative = Path::new(listed);
        let inside = relative
            .components()
            .all(|component| matches!(component, Component::Normal(_)));
        if !inside {
            diagnostics.push(whole_file(DiagnosticKind::OutsideRoot, &dir.join(relative)));
            continue;
        }
        let csv = match relative
            .extension()
            .and_then(|extension| extension.to_str())
        {
            Some("xml") => false,
            Some("csv") => true,
            _ => continue,
        };
        let path = dir.join(relative);
        match root.read(&path) {
            Ok(text) if csv => {
                let parsed = parse_csv(&path, &text);
                diagnostics.extend(parsed.diagnostics);
                files.push((path, parsed.data));
            }
            Ok(text) => {
                let parsed = parse_xml(&path, &text);
                diagnostics.extend(parsed.diagnostics);
                files.push((path, parsed.data));
            }
            Err(diagnostic) => diagnostics.push(diagnostic),
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_FILE_SIZE;
    use pontix_core::RefKind;

    /// An addons path in a temporary directory, removed when dropped.
    struct Tree {
        dir: tempfile::TempDir,
    }

    impl Tree {
        fn new() -> Self {
            Self {
                dir: tempfile::tempdir().expect("a temporary directory"),
            }
        }

        fn path(&self) -> PathBuf {
            self.dir.path().to_path_buf()
        }

        fn write(&self, relative: &str, content: impl AsRef<[u8]>) -> &Self {
            let path = self.dir.path().join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("parent directories");
            }
            fs::write(path, content).expect("a written file");
            self
        }

        fn module(&self, name: &str, init: &str) -> &Self {
            self.write(&format!("{name}/__manifest__.py"), "{'name': 'Test'}")
                .write(&format!("{name}/__init__.py"), init)
        }

        fn scan(&self, version: OdooVersion) -> Addons {
            scan(&[self.path()], version)
        }
    }

    fn relative(tree: &Tree, paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|path| {
                path.strip_prefix(tree.dir.path())
                    .expect("inside the tree")
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    fn class_names(module: &Module) -> Vec<&str> {
        module
            .models
            .iter()
            .map(|m| m.class_name.as_str())
            .collect()
    }

    fn kinds(addons: &Addons) -> Vec<DiagnosticKind> {
        addons.diagnostics.iter().map(|d| d.kind).collect()
    }

    #[test]
    fn record_references_in_views_are_qualified_with_the_module() {
        let tree = Tree::new();
        tree.write(
            "stock_custom/__manifest__.py",
            "{'name': 'Test', 'data': ['views/v.xml']}",
        )
        .write("stock_custom/__init__.py", "")
        .write(
            "stock_custom/views/v.xml",
            "<odoo><record id='v' model='ir.ui.view'><field name='model'>stock.picking</field>\
             <field name='arch' type='xml'><form><button name='%(act_return)d' type='action'/>\
             <button name='%(stock.act)d' type='action'/></form></field></record></odoo>",
        );
        let addons = tree.scan(OdooVersion::V18);
        let arch = addons.modules[0].data[0].1.records[0]
            .view
            .as_ref()
            .and_then(|view| view.arch.as_ref())
            .expect("an architecture");
        let names: Vec<_> = arch
            .children
            .iter()
            .map(|button| button.attribute("name").unwrap_or_default())
            .collect();
        assert_eq!(names, ["%(stock_custom.act_return)d", "%(stock.act)d"]);
    }

    #[test]
    fn reads_the_xml_files_the_manifest_lists() {
        let tree = Tree::new();
        tree.write(
            "sale_custom/__manifest__.py",
            "{'name': 'Test', 'data': ['security/ir.model.access.csv', 'views/sale.xml', \
             '../other/views.xml', 'views/missing.xml'], 'demo': ['demo/demo.xml']}",
        )
        .write("sale_custom/__init__.py", "")
        .write("sale_custom/security/ir.model.access.csv", "id,name\n")
        .write(
            "sale_custom/views/sale.xml",
            "<odoo><record id='x' model='res.partner'/></odoo>",
        )
        .write("sale_custom/views/unlisted.xml", "<odoo/>")
        .write(
            "sale_custom/demo/demo.xml",
            "<odoo><menuitem id='m'/></odoo>",
        )
        .write("other/views.xml", "<odoo/>");
        let addons = tree.scan(OdooVersion::V19);
        let module = &addons.modules[0];
        let read: Vec<PathBuf> = module.data.iter().map(|(path, _)| path.clone()).collect();
        assert_eq!(
            relative(&tree, &read),
            [
                "sale_custom/security/ir.model.access.csv",
                "sale_custom/views/sale.xml",
                "sale_custom/demo/demo.xml"
            ]
        );
        assert_eq!(module.data[1].1.records[0].model.as_str(), "res.partner");
        assert_eq!(
            kinds(&addons),
            [DiagnosticKind::OutsideRoot, DiagnosticKind::UnreadableFile]
        );
    }

    #[test]
    fn reads_only_files_odoo_imports() {
        let tree = Tree::new();
        tree.module("sale_custom", "from . import models\n")
            .write(
                "sale_custom/models/__init__.py",
                "from . import sale_order\n",
            )
            .write(
                "sale_custom/models/sale_order.py",
                "class SaleOrder(models.Model):\n    _inherit = 'sale.order'\n",
            )
            .write(
                "sale_custom/models/ghost.py",
                "class Ghost(models.Model):\n    _inherit = 'ir.attachment'\n",
            )
            .write("not_a_module/README.md", "no manifest here");
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.diagnostics.is_empty(), "{:?}", addons.diagnostics);
        assert_eq!(addons.modules.len(), 1);
        let module = &addons.modules[0];
        assert_eq!(module.name.as_str(), "sale_custom");
        assert_eq!(module.manifest.name.as_deref(), Some("Test"));
        assert_eq!(
            relative(&tree, &module.python_files),
            [
                "sale_custom/__init__.py",
                "sale_custom/models/__init__.py",
                "sale_custom/models/sale_order.py",
            ]
        );
        assert_eq!(class_names(module), ["SaleOrder"]);
    }

    #[test]
    fn models_follow_python_execution_order() {
        let tree = Tree::new();
        tree.module(
            "m",
            "class A(models.Model): pass\nfrom . import b\nclass C(models.Model): pass\n",
        )
        .write("m/b.py", "class B(models.Model): pass\n");
        let addons = tree.scan(OdooVersion::V19);
        assert_eq!(class_names(&addons.modules[0]), ["A", "B", "C"]);
    }

    #[test]
    fn follows_from_package_imports_and_absolute_self_imports() {
        let tree = Tree::new();
        tree.module(
            "m",
            "from .models import sale_order\nfrom odoo.addons.m import wizard\n",
        )
        .write("m/models/__init__.py", "")
        .write(
            "m/models/sale_order.py",
            "class SaleOrder(models.Model): pass\n",
        )
        .write("m/wizard.py", "class Wizard(models.TransientModel): pass\n");
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.diagnostics.is_empty(), "{:?}", addons.diagnostics);
        assert_eq!(class_names(&addons.modules[0]), ["SaleOrder", "Wizard"]);
    }

    #[test]
    fn imports_of_other_modules_and_attributes_are_not_errors() {
        let tree = Tree::new();
        tree.module(
            "m",
            "from odoo import models\nfrom odoo.addons.sale.models import sale_order\nfrom .hooks import post_init_hook\nfrom . import models as m\n",
        )
        .write("m/hooks.py", "def post_init_hook(env): pass\n")
        .write("m/models/__init__.py", "");
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.diagnostics.is_empty(), "{:?}", addons.diagnostics);
    }

    #[test]
    fn a_missing_import_target_is_reported_verbatim() {
        let tree = Tree::new();
        tree.module("m", "from . import models\nfrom .wizard import helper\n")
            .write("m/models/__init__.py", "");
        let addons = tree.scan(OdooVersion::V19);
        let seen: Vec<(DiagnosticKind, &str)> = addons
            .diagnostics
            .iter()
            .map(|d| (d.kind, d.snippet.as_str()))
            .collect();
        assert_eq!(
            seen,
            [(
                DiagnosticKind::UnresolvedImport,
                "from .wizard import helper"
            )]
        );
    }

    #[test]
    fn names_bound_in_the_package_init_are_not_missing_files() {
        let tree = Tree::new();
        tree.module("m", "from . import controllers\n")
            .write(
                "m/controllers/__init__.py",
                "NOTICE = 'deprecated'\nfrom . import jsonrpc\n",
            )
            .write("m/controllers/jsonrpc.py", "from . import NOTICE\n");
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.diagnostics.is_empty(), "{:?}", addons.diagnostics);
    }

    #[test]
    fn a_directory_without_init_is_a_namespace_package() {
        let tree = Tree::new();
        tree.module("m", "from . import demo\n")
            .write("m/demo/data.xml", "<odoo/>");
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.diagnostics.is_empty(), "{:?}", addons.diagnostics);
    }

    #[test]
    fn fallback_imports_in_except_handlers_are_not_followed() {
        let tree = Tree::new();
        tree.module(
            "m",
            "try:\n    from werkzeug.utils import send_file\nexcept ImportError:\n    from .vendor import send_file\n",
        );
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.diagnostics.is_empty(), "{:?}", addons.diagnostics);
    }

    /// `z_base` defines a model class that modules sorted before it import.
    fn with_identity_check(tree: &Tree) -> &Tree {
        tree.module("z_base", "from . import models\n")
            .write(
                "z_base/models/__init__.py",
                "from . import res_users\nfrom .res_users import CheckIdentity\n",
            )
            .write(
                "z_base/models/res_users.py",
                "class CheckIdentity(models.TransientModel):\n    _name = 'res.users.identitycheck'\n",
            )
    }

    #[test]
    fn a_model_base_imported_from_another_module_makes_a_model() {
        let tree = Tree::new();
        with_identity_check(&tree)
            .module(
                "a_passkey",
                "from odoo.addons.z_base.models.res_users import CheckIdentity\n\nclass CheckIdentityPasskeys(CheckIdentity):\n    _inherit = 'res.users.identitycheck'\n",
            );
        let addons = tree.scan(OdooVersion::V18);
        assert!(addons.diagnostics.is_empty(), "{:?}", addons.diagnostics);
        assert_eq!(addons.modules[0].name.as_str(), "a_passkey");
        assert_eq!(class_names(&addons.modules[0]), ["CheckIdentityPasskeys"]);
    }

    #[test]
    fn module_attributes_reexports_and_chains_are_followed() {
        let tree = Tree::new();
        with_identity_check(&tree).module(
            "a_custom",
            concat!(
                "from odoo.addons.z_base.models import res_users\n",
                "from odoo.addons.z_base.models import CheckIdentity as Check\n",
                "import odoo.addons.z_base.models.res_users as users\n",
                "class ByAttribute(res_users.CheckIdentity): pass\n",
                "class ByReexport(Check): pass\n",
                "class ByAlias(users.CheckIdentity): pass\n",
                "class ByChain(ByReexport): pass\n",
            ),
        );
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.diagnostics.is_empty(), "{:?}", addons.diagnostics);
        assert_eq!(
            class_names(&addons.modules[0]),
            ["ByAttribute", "ByReexport", "ByAlias", "ByChain"]
        );
    }

    #[test]
    fn unresolved_candidates_are_reported_only_when_they_look_like_models() {
        let tree = Tree::new();
        tree.module(
            "m",
            concat!(
                "from odoo.addons.elsewhere import Mystery\n",
                "class Error(Exception): pass\n",
                "class Controller(http.Controller): pass\n",
                "class SaleOrder(Mystery):\n",
                "    _inherit = 'sale.order'\n",
            ),
        );
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.modules[0].models.is_empty());
        let seen: Vec<(DiagnosticKind, &str)> = addons
            .diagnostics
            .iter()
            .map(|d| (d.kind, d.snippet.as_str()))
            .collect();
        assert_eq!(
            seen,
            [(
                DiagnosticKind::UnrecognizedModelClass,
                "class SaleOrder(Mystery):"
            )]
        );
    }

    #[test]
    fn openerp_manifests_are_read_by_18_only() {
        let tree = Tree::new();
        tree.write("legacy/__openerp__.py", "{'name': 'Legacy'}");
        assert_eq!(tree.scan(OdooVersion::V18).modules.len(), 1);
        assert!(tree.scan(OdooVersion::V19).modules.is_empty());
    }

    #[test]
    fn an_unreadable_manifest_hides_the_module() {
        let tree = Tree::new();
        tree.write("m/__manifest__.py", "{'name': NAME}");
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.modules.is_empty());
        assert_eq!(kinds(&addons), [DiagnosticKind::UnrecognizedManifest]);
    }

    #[test]
    fn the_first_addons_path_wins() {
        let first = Tree::new();
        first.module("m", "");
        let second = Tree::new();
        second.module("m", "");
        let addons = scan(&[first.path(), second.path()], OdooVersion::V19);
        assert_eq!(addons.modules.len(), 1);
        assert!(addons.modules[0].path.starts_with(first.dir.path()));
        assert_eq!(kinds(&addons), [DiagnosticKind::DuplicateModule]);
    }

    #[test]
    fn oversized_and_non_utf8_files_are_reported_not_read() {
        let tree = Tree::new();
        let oversized = usize::try_from(MAX_FILE_SIZE + 1).expect("fits in memory");
        tree.module("m", "from . import big, latin\n")
            .write("m/big.py", vec![b' '; oversized])
            .write("m/latin.py", b"# caf\xe9\n");
        let addons = tree.scan(OdooVersion::V19);
        assert_eq!(
            kinds(&addons),
            [DiagnosticKind::FileTooLarge, DiagnosticKind::UnreadableFile]
        );
        assert_eq!(addons.diagnostics[0].location.line.get(), 1);
        assert!(addons.diagnostics[0].snippet.is_empty());
    }

    #[test]
    fn a_byte_order_mark_is_ignored() {
        let tree = Tree::new();
        tree.write("m/__manifest__.py", "\u{feff}{'name': 'Bom'}")
            .write("m/__init__.py", "");
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.diagnostics.is_empty(), "{:?}", addons.diagnostics);
        assert_eq!(addons.modules[0].manifest.name.as_deref(), Some("Bom"));
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_out_of_the_addons_path_are_not_followed() {
        let outside = Tree::new();
        outside.write("secret.py", "class Secret(models.Model): pass\n");
        let tree = Tree::new();
        tree.module("m", "from . import secret\n");
        std::os::unix::fs::symlink(
            outside.dir.path().join("secret.py"),
            tree.dir.path().join("m/secret.py"),
        )
        .expect("a symbolic link");
        let addons = tree.scan(OdooVersion::V19);
        assert!(addons.modules[0].models.is_empty());
        assert_eq!(kinds(&addons), [DiagnosticKind::OutsideRoot]);
    }

    /// The field paths of `refs`: method calls and framework names left out.
    fn ref_paths(refs: &[CodeRef]) -> Vec<String> {
        refs.iter()
            .filter(|found| {
                found.how != pontix_core::CodeUse::Call
                    && !matches!(found.root, pontix_core::CodeRoot::Framework(_))
            })
            .map(|found| found.path.join("."))
            .collect()
    }

    fn lines(lines: &[&str]) -> String {
        lines.join("\n")
    }

    #[test]
    fn imports_of_other_addons_are_kept_with_their_path() {
        let tree = Tree::new();
        tree.module("m", "from . import models\n")
            .write(
                "m/models.py",
                lines(&[
                    "from odoo.addons.sale.models import sale_order",
                    "import odoo.addons.stock.models.stock_move",
                    "from odoo.addons import mail, m",
                    "from odoo.addons.m import models",
                    "from odoo import models",
                ]),
            )
            .write("m/tests/__init__.py", "from . import test_m\n")
            .write(
                "m/tests/test_m.py",
                "from odoo.addons.base_exception.tests.common import Common\n",
            );
        let addons = tree.scan(OdooVersion::V19);
        let imports: Vec<(&str, String, bool, u32)> = addons.modules[0]
            .addon_imports
            .iter()
            .map(|found| {
                (
                    found.addon.as_str(),
                    found.path.join("."),
                    found.in_tests,
                    found.location.line.get(),
                )
            })
            .collect();
        assert_eq!(
            imports,
            [
                ("sale", "models".to_string(), false, 1),
                ("stock", "models.stock_move".to_string(), false, 2),
                ("mail", String::new(), false, 3),
                ("base_exception", "tests.common".to_string(), true, 1),
            ]
        );
    }

    #[test]
    fn tests_are_read_for_code_only_and_only_inside_tests() {
        let tree = Tree::new();
        let model = lines(&[
            "from odoo import models",
            "class Partner(models.Model):",
            "    _inherit = 'res.partner'",
            "    def run(self):",
            "        return self.email",
            "def hook(env):",
            "    env['res.users'].search([('login', '=', 'a')])",
        ]);
        let test = lines(&[
            "from odoo import models",
            "from odoo.tests import TransactionCase",
            "class TestM(TransactionCase):",
            "    def test_one(self):",
            "        self.env['res.partner'].create({'groups_id': []})",
            "        self.env.ref('base.res_partner_1')",
            "class Fake(models.Model):",
            "    _name = 'm.fake'",
            "    def run(self):",
            "        self.env['res.users'].login",
            "        return self.name",
        ]);
        tree.module("m", "from . import models\n")
            .write("m/models.py", model)
            .write(
                "m/tests/__init__.py",
                "from . import test_m\nfrom .. import models\n",
            )
            .write("m/tests/test_m.py", test)
            .write(
                "m/tests/unused.py",
                "def f(env):\n    env['res.users'].name\n",
            );
        let addons = tree.scan(OdooVersion::V19);
        let module = &addons.modules[0];
        assert_eq!(class_names(module), ["Partner"]);
        assert_eq!(ref_paths(&module.models[0].methods[0].code_refs), ["email"]);
        assert_eq!(ref_paths(&module.code_refs), ["", "login", "login.a"]);
        // `from .. import models` leaves tests/ and is not read again, and
        // the fake model's own fields are not the module's.
        assert_eq!(ref_paths(&module.test_refs), ["", "groups_id", "login", ""]);
        let records: Vec<(&str, RefKind)> = module
            .xmlid_refs
            .iter()
            .map(|found| (found.xmlid.as_str(), found.kind))
            .collect();
        assert_eq!(records, [("base.res_partner_1", RefKind::Test)]);
    }

    #[test]
    fn code_is_read_only_in_the_addons_paths_asked_for() {
        let core = Tree::new();
        let model = lines(&[
            "from odoo import models",
            "class Partner(models.Model):",
            "    _name = 'res.partner'",
            "    def run(self):",
            "        return self.email",
        ]);
        let view = "<odoo><record id='v' model='ir.ui.view'><field name='model'>res.partner</field>\
             <field name='inherit_id' ref='base.other'/>\
             <field name='arch' type='xml'><form><field name='email'/></form></field></record></odoo>";
        let manifest = "{'name': 'Test', 'data': ['v.xml']}";
        core.module("base", "from . import models\n")
            .write("base/models.py", model)
            .write("base/__manifest__.py", manifest)
            .write("base/v.xml", view);
        let custom = Tree::new();
        custom
            .module("m", "")
            .write(
                "m/tests/__init__.py",
                "def f(env):\n    env['res.partner'].email\n",
            )
            .write("m/__manifest__.py", manifest)
            .write("m/v.xml", view);
        let paths = [core.path(), custom.path()];
        let options = ScanOptions {
            read_code_in: &paths[1..],
        };
        let addons = scan_with(&paths, OdooVersion::V19, options);
        assert!(addons.modules[0].models[0].methods[0].code_refs.is_empty());
        assert_eq!(ref_paths(&addons.modules[1].test_refs), ["email", ""]);
        // Both views can be inherited; only the custom one is checked.
        let [declared, checked] = [0, 1].map(|index| &addons.modules[index].data[0].1);
        for file in [declared, checked] {
            let view = file.records[0].view.as_ref().expect("a view");
            assert_eq!(view.inherit_id.as_deref(), Some("base.other"));
            assert!(view.arch.is_some());
        }
        let refers = |file: &DataFile| {
            let record = &file.records[0];
            let view = record.view.as_ref().expect("a view");
            [file.refs.len(), record.fields.len(), view.fields.len()]
        };
        assert_eq!(refers(declared), [0, 0, 0]);
        assert_eq!(refers(checked), [1, 3, 1]);
    }

    #[test]
    fn test_cases_inherit_classes_from_other_modules_tests() {
        let core = Tree::new();
        core.module("stock", "")
            .write("stock/tests/__init__.py", "")
            .write(
                "stock/tests/common.py",
                lines(&[
                    "from odoo.tests import TransactionCase",
                    "class TestStockCommon(TransactionCase):",
                    "    @classmethod",
                    "    def setUpClass(cls):",
                    "        cls.picking = cls.env['stock.picking'].create({})",
                    "    def _move(self):",
                    "        return self.env['stock.move'].create({})",
                ]),
            );
        let custom = Tree::new();
        custom
            .module("m", "")
            .write("m/tests/__init__.py", "from . import common, test_m\n")
            .write(
                "m/tests/common.py",
                lines(&[
                    "from odoo.addons.stock.tests.common import TestStockCommon",
                    "class Common(TestStockCommon):",
                    "    @classmethod",
                    "    def setUpClass(cls):",
                    "        super().setUpClass()",
                    "        cls.partner = cls.env['res.partner'].create({})",
                ]),
            )
            .write(
                "m/tests/test_m.py",
                lines(&[
                    "from .common import Common",
                    "class TestM(Common):",
                    "    def test_one(self):",
                    "        self.picking.move_ids_without_package",
                    "        self.partner.mobile",
                    "        self._move().name",
                ]),
            );
        let paths = [core.path(), custom.path()];
        let options = ScanOptions {
            read_code_in: &paths[1..],
        };
        let addons = scan_with(&paths, OdooVersion::V19, options);
        // The core module's tests are not read for refs of their own.
        assert!(addons.modules[0].test_refs.is_empty());
        let models: Vec<String> = addons.modules[1]
            .test_refs
            .iter()
            .filter(|found| !found.path.is_empty() && found.how != pontix_core::CodeUse::Call)
            .map(|found| match &found.root {
                pontix_core::CodeRoot::Model(model) => format!("{model}.{}", found.path.join(".")),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(
            models,
            [
                "stock.picking.move_ids_without_package",
                "res.partner.mobile",
                "stock.move.name",
            ]
        );
    }
}
