//! What Pontix reads from a module's web client code: the ES modules under
//! `static/src` (imports, exports, classes and `patch()` calls) and the
//! OWL templates in its static XML files.

use std::collections::BTreeMap;

use crate::{CodeRef, Element, Location};

/// One ES module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JsFile {
    /// Every binding the module imports from another module, in order.
    pub imports: Vec<JsImport>,
    /// What the module exports.
    pub exports: JsExports,
    /// What `export ... from` takes from another module, as imports bound
    /// to the exported names: Odoo's loader needs that module and name too.
    pub reexports: Vec<JsImport>,
    /// Top-level classes, by local name.
    pub classes: BTreeMap<String, JsClass>,
    /// Top-level `X.member = ...` where `X` is no class of the module, such
    /// as an imported one: `ProductRow.props = {...}`. The local name, the
    /// member, and where.
    pub foreign_statics: Vec<(String, String, Location)>,
    /// `patch(...)` calls, with `patch` imported from `@web/core/utils/patch`.
    pub patches: Vec<JsPatch>,
    /// What the module asks the server for through the ORM service:
    /// models, methods and fields written as literals in
    /// `orm.call("res.partner", "method")`, `orm.searchRead(model, domain,
    /// ["name"])` and the like, in source order.
    pub orm_refs: Vec<CodeRef>,
    /// The server methods it calls with keywords, and those keywords, on
    /// any model: `orm.call(relation, "name_search", [], { domain })` gives
    /// `("name_search", "domain")`.
    pub orm_keywords: Vec<(String, String)>,
    /// False when the file does not parse: nothing else in it is read.
    pub parsed: bool,
}

/// A binding an `import` declaration creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsImport {
    /// The module it comes from, as written: `@web/core/utils/hooks`.
    pub source: String,
    /// What is imported.
    pub imported: Imported,
    /// The local name it is bound to.
    pub local: String,
    /// Where the binding is written.
    pub location: Location,
}

/// What an import binding takes from its module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Imported {
    /// `import { useService } from ...`: an export by name.
    Name(String),
    /// `import Foo from ...`.
    Default,
    /// `import * as foo from ...`: the whole module.
    Namespace,
}

/// The names a module exports.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JsExports {
    /// Exported names of the module's own bindings, to their local name:
    /// `export class A {}` is `A -> A`, `export { A as B }` is `B -> A`,
    /// `export default` is `default -> default` unless it names a binding.
    pub local: BTreeMap<String, String>,
    /// Names exported from another module, to that module and the name it
    /// exports: `export { A as B } from "./x"` is `B -> ("./x", A)`.
    pub reexports: BTreeMap<String, (String, String)>,
    /// Modules every name of which is exported too (`export * from`): the
    /// names this module exports are not all known without them.
    pub star: Vec<String>,
}

impl JsExports {
    /// Whether the module exports `name`; `None` when that cannot be told
    /// because of an `export *`.
    pub fn has(&self, name: &str) -> Option<bool> {
        if self.local.contains_key(name) || self.reexports.contains_key(name) {
            Some(true)
        } else if self.star.is_empty() {
            Some(false)
        } else {
            None
        }
    }
}

/// A class defined at the top level of a module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsClass {
    /// What it extends, when it extends a plain identifier: `Component`.
    pub extends: Option<String>,
    /// Whether it extends something that is no identifier, such as
    /// `Base.Mixin(X)`: its inherited members are unknown.
    pub extends_unknown: bool,
    /// Methods, getters and setters on its prototype, with where each is.
    pub prototype: BTreeMap<String, Location>,
    /// Static members: methods, fields, and `Class.name = ...` assignments
    /// at the top level of the module.
    pub statics: BTreeMap<String, Location>,
    /// Where the class is defined.
    pub location: Location,
}

/// A `patch(target, { ... })` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsPatch {
    /// The local name of what is patched: `FormController` in
    /// `patch(FormController.prototype, ...)`.
    pub target: String,
    /// Whether it patches the prototype rather than the object itself.
    pub prototype: bool,
    /// The members the patch defines, with where each is.
    pub members: Vec<(String, Location)>,
    /// Where the call is.
    pub location: Location,
}

/// A template in a static XML file, as the web client loads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwlTemplate {
    /// `t-name`; an extension needs none.
    pub name: Option<String>,
    /// `t-inherit`: the template it inherits from.
    pub inherit: Option<String>,
    /// Whether it extends the template it inherits in place
    /// (`t-inherit-mode="extension"`) rather than being a new template made
    /// from it, which is the default.
    pub extension: bool,
    /// The `<t t-name>` element itself, with what is inside it.
    pub arch: Element,
    /// Where the template is defined.
    pub location: Location,
}
