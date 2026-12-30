//! Odoo XML data files, read as Odoo's `convert.py` would see them: records
//! with their external ids, view architectures, and references to records by
//! external id.
//!
//! Inputs are untrusted. A DTD is refused, so no entity is ever expanded or
//! fetched; the number of nodes and the depth Pontix follows are capped.

use std::path::Path;

use pontix_core::{
    ArchField, DataFile, Diagnostic, DiagnosticKind, Element, FieldName, KeyValue, Location,
    ModelName, OwlTemplate, Precision, Record, RefKind, Report, ServerCode, View, XmlRef,
};
use roxmltree::{Document, Node, ParsingOptions};
use ruff_python_ast::visitor::{Visitor, walk_expr};
use ruff_python_ast::{CmpOp, Expr};
use ruff_python_parser::parse_expression;
use ruff_text_size::TextSize;

use crate::python::code::{domain_key, elements, literal, plain};
use crate::source::SourceFile;

/// Most nodes Pontix reads from one file. Odoo's largest data files hold a
/// few hundred thousand.
const NODES_LIMIT: u32 = 2_000_000;

/// Deepest nesting Pontix follows. Real views nest a few dozen levels.
const MAX_DEPTH: usize = 256;

/// Elements that open an embedded view inside an x2many field.
const SUBVIEWS: [&str; 12] = [
    "list",
    "tree",
    "form",
    "kanban",
    "graph",
    "pivot",
    "calendar",
    "search",
    "activity",
    "gantt",
    "map",
    "hierarchy",
];

/// What one XML data file declares, and what could not be read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlFile {
    /// Records, views and references.
    pub data: DataFile,
    /// What could not be read.
    pub diagnostics: Vec<Diagnostic>,
}

/// Reads an XML data file. A file that is not well-formed is reported and
/// yields nothing, as Odoo would refuse to load it.
pub fn parse_xml(file: &Path, text: &str) -> XmlFile {
    let source = SourceFile::new(file, text);
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: NODES_LIMIT,
        ..ParsingOptions::default()
    };
    let document = match Document::parse_with_options(text, options) {
        Ok(document) => document,
        Err(error) => {
            let line =
                std::num::NonZeroU32::new(error.pos().row).unwrap_or(std::num::NonZeroU32::MIN);
            return XmlFile {
                data: DataFile::default(),
                diagnostics: vec![Diagnostic {
                    kind: DiagnosticKind::InvalidXml,
                    location: Location::new(file, line),
                    snippet: error.to_string(),
                }],
            };
        }
    };
    let mut reader = Reader {
        source: &source,
        out: XmlFile::default(),
        too_deep: false,
    };
    let root = document.root_element();
    // Odoo's `convert` takes any of these roots (`DATA_ROOTS`).
    if matches!(root.tag_name().name(), "odoo" | "openerp" | "data") {
        reader.refs(root);
        reader.container(root, 0);
    }
    reader.out
}

/// The templates of a static XML file of the web client.
#[derive(Debug, Default)]
pub struct TemplatesFile {
    /// Every template directly under the root, in order: an element with a
    /// `t-name` or a `t-inherit`, as Odoo's asset bundle reads them.
    pub templates: Vec<OwlTemplate>,
    /// What could not be read.
    pub diagnostics: Vec<Diagnostic>,
}

/// Reads a static XML file (`static/src/**/*.xml`): the templates directly
/// under its root, as the web client loads them. A file that is not
/// well-formed is reported and yields nothing.
pub fn parse_templates(file: &Path, text: &str) -> TemplatesFile {
    let source = SourceFile::new(file, text);
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: NODES_LIMIT,
        ..ParsingOptions::default()
    };
    let document = match Document::parse_with_options(text, options) {
        Ok(document) => document,
        Err(error) => {
            let line =
                std::num::NonZeroU32::new(error.pos().row).unwrap_or(std::num::NonZeroU32::MIN);
            return TemplatesFile {
                templates: Vec::new(),
                diagnostics: vec![Diagnostic {
                    kind: DiagnosticKind::InvalidXml,
                    location: Location::new(file, line),
                    snippet: error.to_string(),
                }],
            };
        }
    };
    let reader = Reader {
        source: &source,
        out: XmlFile::default(),
        too_deep: false,
    };
    let templates = document
        .root_element()
        .children()
        .filter(Node::is_element)
        .filter_map(|node| {
            let name = node.attribute("t-name").map(str::to_string);
            let inherit = node.attribute("t-inherit").map(str::to_string);
            if name.is_none() && inherit.is_none() {
                return None;
            }
            Some(OwlTemplate {
                extension: inherit.is_some()
                    && node.attribute("t-inherit-mode") == Some("extension"),
                name,
                inherit,
                arch: reader.element(node, 1),
                location: reader.location(node),
            })
        })
        .collect();
    TemplatesFile {
        templates,
        diagnostics: Vec::new(),
    }
}

struct Reader<'s> {
    source: &'s SourceFile<'s>,
    out: XmlFile,
    too_deep: bool,
}

impl Reader<'_> {
    fn location(&self, node: Node<'_, '_>) -> Location {
        // Offsets past u32::MAX cannot happen: files over 10 MiB are not read.
        let offset = u32::try_from(node.range().start).unwrap_or(u32::MAX);
        self.source.location(TextSize::new(offset))
    }

    fn deep(&mut self, node: Node<'_, '_>, depth: usize) -> bool {
        if depth <= MAX_DEPTH {
            return false;
        }
        if !self.too_deep {
            self.too_deep = true;
            self.out.diagnostics.push(Diagnostic {
                kind: DiagnosticKind::XmlTooDeep,
                location: self.location(node),
                snippet: node.tag_name().name().to_string(),
            });
        }
        true
    }

    /// `<odoo>`, `<openerp>` or `<data>`: the elements Odoo loads.
    fn container(&mut self, node: Node<'_, '_>, depth: usize) {
        if self.deep(node, depth) {
            return;
        }
        for child in node.children().filter(Node::is_element) {
            match child.tag_name().name() {
                "data" => self.container(child, depth + 1),
                "record" => self.record(child, depth + 1),
                "template" => {
                    let id = child.attribute("id").map(str::to_string);
                    let inherit_id = child.attribute("inherit_id");
                    // As Odoo's `_tag_template` stores it: `<t t-name>`
                    // around the content, or `<data>` around the specs of
                    // an inheriting template.
                    let mut arch = self.element(child, depth + 1);
                    arch.text = None;
                    if inherit_id.is_some() {
                        arch.tag = "data".to_string();
                        arch.attributes.clear();
                    } else {
                        arch.tag = "t".to_string();
                        arch.attributes = id
                            .iter()
                            .map(|id| ("t-name".to_string(), id.clone()))
                            .collect();
                    }
                    self.out.data.records.push(Record {
                        id,
                        model: ModelName::new("ir.ui.view"),
                        fields: Vec::new(),
                        view: Some(Box::new(View {
                            model: None,
                            inherit_id: inherit_id.map(str::to_string),
                            fields: Vec::new(),
                            arch: Some(arch),
                            primary: child
                                .attribute("primary")
                                .is_some_and(|primary| primary.eq_ignore_ascii_case("true")),
                            priority: child
                                .attribute("priority")
                                .and_then(|priority| priority.trim().parse().ok()),
                        })),
                        location: self.location(child),
                    });
                }
                "menuitem" => self.menuitem(child, depth + 1),
                "function" | "delete" => {
                    if let Some(model) = child.attribute("model") {
                        let location = self.location(child);
                        self.out.data.models.push((ModelName::new(model), location));
                    }
                    if child.has_tag_name("function")
                        && child.attribute("model") == Some("ir.model.data")
                        && child.attribute("name") == Some("_update_xmlids")
                    {
                        self.update_xmlids(child);
                    }
                }
                _ => {}
            }
        }
    }

    /// `<function model="ir.model.data" name="_update_xmlids">`: each
    /// `<value eval="[{'xml_id': ..., 'record': ...}]">` names external ids
    /// for records made elsewhere, such as a warehouse's locations.
    fn update_xmlids(&mut self, node: Node<'_, '_>) {
        for value in node.children().filter(|child| child.has_tag_name("value")) {
            let Some(eval) = value.attribute("eval") else {
                continue;
            };
            let location = self.location(value);
            for xmlid in eval_xmlids(eval) {
                self.out.data.xmlids.push((xmlid, location.clone()));
            }
        }
    }

    fn menuitem(&mut self, node: Node<'_, '_>, depth: usize) {
        if self.deep(node, depth) {
            return;
        }
        self.out.data.records.push(Record {
            id: node.attribute("id").map(str::to_string),
            model: ModelName::new("ir.ui.menu"),
            fields: Vec::new(),
            view: None,
            location: self.location(node),
        });
        // A menu written inside another has it as parent.
        for child in node
            .children()
            .filter(|child| child.has_tag_name("menuitem"))
        {
            self.menuitem(child, depth + 1);
        }
    }

    fn record(&mut self, node: Node<'_, '_>, depth: usize) {
        let Some(model) = node.attribute("model") else {
            return;
        };
        let model = ModelName::new(model);
        let mut fields = Vec::new();
        let mut view = (model.as_str() == "ir.ui.view").then(Box::<View>::default);
        let mut report: (Option<ModelName>, Option<String>) = (None, None);
        let mut precision = None;
        let runs_code = matches!(
            model.as_str(),
            "ir.actions.server" | "ir.cron" | "base.automation"
        );
        let mut server: (Option<String>, Option<(String, Location)>) = (None, None);
        for field in node.children().filter(|child| child.has_tag_name("field")) {
            let Some(name) = field.attribute("name") else {
                continue;
            };
            fields.push((FieldName::new(name), self.location(field)));
            if let Some(value) = key_value(field) {
                self.out.data.keys.push(KeyValue {
                    id: node.attribute("id").map(str::to_string),
                    model: model.clone(),
                    field: FieldName::new(name),
                    value: value.to_string(),
                    location: self.location(field),
                });
            }
            if runs_code {
                match name {
                    "model_id" => server.0 = field.attribute("ref").map(str::to_string),
                    "code" => {
                        server.1 = field
                            .first_child()
                            .filter(|text| text.is_text())
                            .and_then(|text| Some((text.text()?.to_string(), self.location(text))));
                    }
                    _ => {}
                }
            }
            if model.as_str() == "decimal.precision" && name == "name" {
                precision = field
                    .text()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_string);
            }
            if model.as_str() == "ir.actions.report" {
                let text = field.text().map(str::trim).filter(|text| !text.is_empty());
                match name {
                    "model" => report.0 = text.map(ModelName::new),
                    "report_name" => report.1 = text.map(str::to_string),
                    _ => {}
                }
            }
            let Some(view) = view.as_mut() else {
                continue;
            };
            match name {
                "model" => view.model = field.text().map(|text| ModelName::new(text.trim())),
                "inherit_id" => view.inherit_id = field.attribute("ref").map(str::to_string),
                "arch" => {
                    view.fields = self.arch(field, depth + 1);
                    view.arch = self.arch_root(field, depth + 1);
                }
                "mode" => view.primary = field.text().is_some_and(|mode| mode.trim() == "primary"),
                "priority" => {
                    let written = field.text().or_else(|| field.attribute("eval"));
                    view.priority = written.and_then(|priority| priority.trim().parse().ok());
                }
                _ => {}
            }
        }
        if let (Some(report_model), Some(template)) = report {
            self.out.data.reports.push(Report {
                id: node.attribute("id").map(str::to_string),
                model: report_model,
                template,
                location: self.location(node),
            });
        }
        if let (model, Some((code, location))) = server
            && !code.trim().is_empty()
        {
            self.out.data.server_code.push(ServerCode {
                model,
                code,
                location,
            });
        }
        if let Some(name) = precision {
            self.out.data.precisions.push(Precision {
                id: node.attribute("id").map(str::to_string),
                name,
                location: self.location(node),
            });
        }
        self.out.data.records.push(Record {
            id: node.attribute("id").map(str::to_string),
            model,
            fields,
            view,
            location: self.location(node),
        });
    }

    /// The root of an architecture. Several elements in `<field
    /// name="arch">` are wrapped in `<data>`, as Odoo's
    /// `_fix_multiple_roots` does.
    fn arch_root(&self, field: Node<'_, '_>, depth: usize) -> Option<Element> {
        let roots: Vec<Node<'_, '_>> = field.children().filter(Node::is_element).collect();
        match roots.as_slice() {
            [] => None,
            [root] => Some(self.element(*root, depth + 1)),
            _ => {
                let mut data = self.element(field, depth);
                data.tag = "data".to_string();
                data.attributes.clear();
                data.text = None;
                Some(data)
            }
        }
    }

    /// An element and the elements inside it, down to the deepest level
    /// Pontix follows. Text and comments are left out.
    fn element(&self, node: Node<'_, '_>, depth: usize) -> Element {
        let children = if depth < MAX_DEPTH {
            node.children()
                .filter(Node::is_element)
                .map(|child| self.element(child, depth + 1))
                .collect()
        } else {
            Vec::new()
        };
        Element {
            tag: node.tag_name().name().to_string(),
            attributes: node
                .attributes()
                .map(|attribute| (attribute.name().to_string(), attribute.value().to_string()))
                .collect(),
            children,
            text: node
                .text()
                .filter(|text| !text.trim().is_empty())
                .map(str::to_string),
            location: self.location(node),
        }
    }

    /// The `<field>` elements of a view architecture, each with the x2many
    /// fields whose embedded views hold it.
    fn arch(&mut self, arch: Node<'_, '_>, depth: usize) -> Vec<ArchField> {
        let mut found = Vec::new();
        let mut pending: Vec<(Node<'_, '_>, Vec<FieldName>, usize)> = arch
            .children()
            .filter(Node::is_element)
            .map(|child| (child, Vec::new(), depth + 1))
            .rev()
            .collect();
        while let Some((node, within, depth)) = pending.pop() {
            if self.deep(node, depth) {
                continue;
            }
            self.expressions(node, &within, &mut found);
            let inner = match node.tag_name().name() {
                "field" => match node.attribute("name") {
                    Some(name) => {
                        let name = FieldName::new(name);
                        let position = node.attribute("position");
                        found.push(ArchField {
                            name: name.clone(),
                            within: within.clone(),
                            locator: position.is_some(),
                            attribute: None,
                            compared: None,
                            location: self.location(node),
                        });
                        // Elements inside a field are its embedded views,
                        // unless the field only locates where they go.
                        if position.is_none() || position == Some("inside") {
                            let mut inner = within.clone();
                            inner.push(name);
                            inner
                        } else {
                            within.clone()
                        }
                    }
                    None => within.clone(),
                },
                "xpath" => {
                    let mut inner = within.clone();
                    inner.extend(xpath_within(node.attribute("expr").unwrap_or_default()));
                    inner
                }
                "attribute" => continue,
                _ => within.clone(),
            };
            let children: Vec<_> = node.children().filter(Node::is_element).collect();
            for child in children.into_iter().rev() {
                pending.push((child, inner.clone(), depth + 1));
            }
        }
        found
    }

    /// The fields the expressions of an element name, as Odoo's view
    /// validation reads them: the names in `invisible`, `readonly`,
    /// `required`, `column_invisible` and `context`, and in a domain both
    /// the fields it filters on (of the field's comodel, for a `<field
    /// domain>`) and the names its values use. An `<attribute>` of an
    /// inheriting view counts for the attribute it sets. Expressions that
    /// do not parse are left alone.
    fn expressions(&self, node: Node<'_, '_>, within: &[FieldName], found: &mut Vec<ArchField>) {
        let location = self.location(node);
        let mut push =
            |names: Vec<(String, Option<String>)>, comodel: Option<&FieldName>, attribute: &str| {
                for (name, compared) in names {
                    // `parent.x` is a field of the record holding this one.
                    let (within, name) = match name.strip_prefix("parent.") {
                        Some(rest) => match within.split_last() {
                            Some((_, outer)) => (outer.to_vec(), rest.to_string()),
                            None => continue,
                        },
                        None => {
                            let mut path = within.to_vec();
                            path.extend(comodel.cloned());
                            (path, name)
                        }
                    };
                    found.push(ArchField {
                        name: FieldName::new(name),
                        within,
                        locator: false,
                        attribute: Some(attribute.to_string()),
                        compared,
                        location: location.clone(),
                    });
                }
            };
        let written: Vec<(&str, &str)> = if node.has_tag_name("attribute") {
            match (node.attribute("name"), node.text()) {
                (Some(name), Some(text)) => vec![(name, text)],
                _ => Vec::new(),
            }
        } else {
            node.attributes()
                .map(|attribute| (attribute.name(), attribute.value()))
                .collect()
        };
        let field = node
            .has_tag_name("field")
            .then(|| node.attribute("name").map(FieldName::new))
            .flatten();
        for (attribute, expression) in written {
            match attribute {
                "invisible" | "readonly" | "required" | "column_invisible" | "context" => {
                    push(names_only(expression_names(expression)), None, attribute);
                    push(expression_keys(expression), None, attribute);
                }
                "domain" | "filter_domain" => {
                    let (fields, mut names) = domain_names(expression);
                    // A search field's domain gets the searched value.
                    if attribute == "filter_domain" {
                        names.retain(|name| name != "raw_value");
                    }
                    // A field's domain filters its comodel; any other
                    // element's, the view's model.
                    let comodel = (attribute == "domain" && !node.has_tag_name("attribute"))
                        .then_some(field.as_ref())
                        .flatten();
                    if comodel.is_some() || !node.has_tag_name("attribute") {
                        push(names_only(fields), comodel, attribute);
                        push(domain_keys(expression), comodel, attribute);
                    }
                    push(names_only(names), None, attribute);
                }
                _ => {}
            }
        }
    }

    /// Every reference by external id in the file, wherever it is.
    fn refs(&mut self, root: Node<'_, '_>) {
        let mut pending = vec![(root, 0)];
        while let Some((node, depth)) = pending.pop() {
            if self.deep(node, depth) {
                continue;
            }
            let location = self.location(node);
            let mut add = |xmlid: &str, kind| {
                let xmlid = xmlid.trim();
                if !xmlid.is_empty() {
                    self.out.data.refs.push(XmlRef {
                        xmlid: xmlid.to_string(),
                        kind,
                        location: location.clone(),
                    });
                }
            };
            let tag = node.tag_name().name();
            for attribute in node.attributes() {
                let value = attribute.value();
                match (tag, attribute.name()) {
                    ("field", "ref") if node.attribute("name") == Some("inherit_id") => {
                        add(value, RefKind::InheritId);
                    }
                    ("field", "ref") => add(value, RefKind::Ref),
                    ("template", "inherit_id") => add(value, RefKind::InheritId),
                    ("menuitem", "action") => add(value, RefKind::Action),
                    ("menuitem", "parent") => add(value, RefKind::Parent),
                    (_, "groups") => {
                        let kind = if matches!(tag, "menuitem" | "template") {
                            RefKind::Groups
                        } else {
                            RefKind::ViewGroups
                        };
                        for group in value.split(',') {
                            add(group.trim().trim_start_matches(['!', '-']), kind);
                        }
                    }
                    (_, "eval") => {
                        for xmlid in eval_refs(value) {
                            add(xmlid, RefKind::Eval);
                        }
                    }
                    _ => {
                        for xmlid in percent_refs(value) {
                            add(xmlid, RefKind::Action);
                        }
                    }
                }
            }
            let children: Vec<_> = node.children().filter(Node::is_element).collect();
            for child in children.into_iter().rev() {
                pending.push((child, depth + 1));
            }
        }
    }
}

/// The value of a `<field>` when it may be the key of a selection: its text
/// as Odoo takes it, spaces included, or a quoted `eval`.
fn key_value<'a>(field: Node<'a, '_>) -> Option<&'a str> {
    let given = |name| field.attribute(name).is_some();
    if given("ref") || given("search") || given("file") || given("type") {
        return None;
    }
    let value = match field.attribute("eval") {
        Some(eval) => {
            let eval = eval.trim();
            let quote = eval.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
            eval.strip_prefix(quote)?.strip_suffix(quote)?
        }
        None => field.text()?,
    };
    crate::source::is_key(value).then_some(value)
}

/// The x2many fields an XPath expression goes into, outermost first:
/// `//field[@name='order_line']/list/field[@name='name']` goes into the
/// embedded list of `order_line`.
fn xpath_within(expr: &str) -> Vec<FieldName> {
    let mut within = Vec::new();
    let mut last = None;
    for step in expr
        .split('/')
        .map(str::trim)
        .filter(|step| !step.is_empty())
    {
        if let Some(name) = field_step(step) {
            last = Some(name);
            continue;
        }
        let tag = step.split(['[', '(']).next().unwrap_or_default();
        if SUBVIEWS.contains(&tag)
            && let Some(field) = last.take()
        {
            within.push(field);
        }
    }
    within
}

/// The name in a step such as `field[@name='order_line']`.
fn field_step(step: &str) -> Option<FieldName> {
    let rest = step.strip_prefix("field[")?;
    let start = rest.find("@name=")? + "@name=".len();
    let quoted = &rest[start..];
    let quote = quoted.chars().next().filter(|c| *c == '\'' || *c == '"')?;
    let inner = &quoted[1..];
    let end = inner.find(quote)?;
    Some(FieldName::new(&inner[..end]))
}

/// The external ids of `ref('...')` calls in an `eval` expression.
fn eval_refs(expr: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = expr;
    while let Some(at) = rest.find("ref(") {
        let preceded = rest[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.');
        let after = rest[at + 4..].trim_start();
        rest = &rest[at + 4..];
        if preceded {
            continue;
        }
        let Some(quote) = after.chars().next().filter(|c| *c == '\'' || *c == '"') else {
            continue;
        };
        if let Some(end) = after[1..].find(quote) {
            found.push(&after[1..=end]);
        }
    }
    found
}

/// Names an expression gives Odoo's view validation to check, as its
/// `get_expression_field_names` does: the first name of each dotted
/// name, or the whole `parent.x`, leaving out what the evaluation context
/// provides (`context`, `uid`, `today`, ...).
fn expression_names(expression: &str) -> Vec<String> {
    let Ok(parsed) = parse_expression(expression.trim()) else {
        return Vec::new();
    };
    let mut dotted = Vec::new();
    contextual_values(&parsed.syntax().body, &mut dotted);
    field_names(dotted)
}

/// The names of dotted names Odoo checks: the first name, or `parent.x`.
fn field_names(dotted: Vec<String>) -> Vec<String> {
    let mut names = Vec::new();
    for name in dotted {
        if name == "parent" {
            continue;
        }
        let root = name.split('.').next().unwrap_or_default();
        let kept = if root == "parent" {
            // `parent.x.y` checks `x` on the parent.
            name.splitn(3, '.').take(2).collect::<Vec<_>>().join(".")
        } else {
            root.to_string()
        };
        if !IGNORED_IN_EXPRESSION.contains(&root) && !names.contains(&kept) {
            names.push(kept);
        }
    }
    names
}

fn names_only(names: Vec<String>) -> Vec<(String, Option<String>)> {
    names.into_iter().map(|name| (name, None)).collect()
}

/// The fields an expression compares with one plain string only, and that
/// string: `state != 'done'`, but not `state in ('sale', 'done')`.
fn expression_keys(expression: &str) -> Vec<(String, Option<String>)> {
    struct Keys(Vec<(String, Option<String>)>);
    impl Visitor<'_> for Keys {
        fn visit_expr(&mut self, expr: &Expr) {
            if let Expr::Compare(compare) = expr {
                for (index, op) in compare.ops.iter().enumerate() {
                    let (left, right) = (&compare.operands[index], &compare.operands[index + 1]);
                    let value = match op {
                        CmpOp::Eq | CmpOp::NotEq => plain(right),
                        CmpOp::In | CmpOp::NotIn => match elements(right).as_slice() {
                            [one] => plain(one),
                            _ => None,
                        },
                        _ => None,
                    };
                    let mut dotted = Vec::new();
                    contextual_values(left, &mut dotted);
                    if let (Some(value), [name]) = (value, field_names(dotted).as_slice()) {
                        self.0.push((name.clone(), Some(value.to_string())));
                    }
                }
            }
            walk_expr(self, expr);
        }
    }
    let mut keys = Keys(Vec::new());
    if expression.contains(['\'', '"'])
        && let Ok(parsed) = parse_expression(expression.trim())
    {
        keys.visit_expr(&parsed.syntax().body);
    }
    keys.0
}

/// The same for the conditions of a domain: `('state', '=', 'done')`.
fn domain_keys(domain: &str) -> Vec<(String, Option<String>)> {
    let Ok(parsed) = parse_expression(domain.trim()) else {
        return Vec::new();
    };
    elements(&parsed.syntax().body)
        .into_iter()
        .filter_map(|condition| {
            let parts = elements(condition);
            let value = domain_key(&parts)?;
            Some((literal(parts[0])?.to_string(), Some(value.to_string())))
        })
        .collect()
}

/// The fields a domain filters on (the first element of each leaf, when a
/// string) and the names its values use.
fn domain_names(domain: &str) -> (Vec<String>, Vec<String>) {
    let Ok(parsed) = parse_expression(domain.trim()) else {
        return (Vec::new(), Vec::new());
    };
    let Expr::List(list) = &*parsed.syntax().body else {
        return (Vec::new(), expression_names(domain));
    };
    let mut fields = Vec::new();
    let mut values = Vec::new();
    for leaf in &list.elts {
        match leaf {
            Expr::Tuple(tuple) if tuple.elts.len() == 3 => {
                if let Expr::StringLiteral(field) = &tuple.elts[0] {
                    let field = field.value.to_str().to_string();
                    if !fields.contains(&field) {
                        fields.push(field);
                    }
                }
                contextual_values(&tuple.elts[2], &mut values);
            }
            Expr::StringLiteral(_) | Expr::BooleanLiteral(_) => {}
            other => contextual_values(other, &mut values),
        }
    }
    (fields, field_names(values))
}

/// Every dotted name an expression reads, as Odoo's
/// `_get_expression_contextual_values` collects them.
fn contextual_values(expr: &Expr, found: &mut Vec<String>) {
    match expr {
        Expr::Name(name) => found.push(name.id.as_str().to_string()),
        Expr::Attribute(attribute) => {
            let mut inner = Vec::new();
            contextual_values(&attribute.value, &mut inner);
            match inner.as_slice() {
                [one] => found.push(format!("{one}.{}", attribute.attr.as_str())),
                _ => found.extend(inner),
            }
        }
        Expr::List(list) => list
            .elts
            .iter()
            .for_each(|item| contextual_values(item, found)),
        Expr::Tuple(tuple) => tuple
            .elts
            .iter()
            .for_each(|item| contextual_values(item, found)),
        Expr::Subscript(subscript) => {
            contextual_values(&subscript.value, found);
            contextual_values(&subscript.slice, found);
        }
        Expr::Compare(compare) => {
            compare
                .operands
                .iter()
                .for_each(|item| contextual_values(item, found));
        }
        Expr::BinOp(binary) => {
            contextual_values(&binary.left, found);
            contextual_values(&binary.right, found);
        }
        Expr::BoolOp(boolean) => boolean
            .values
            .iter()
            .for_each(|item| contextual_values(item, found)),
        Expr::UnaryOp(unary) => contextual_values(&unary.operand, found),
        Expr::Call(call) => {
            contextual_values(&call.func, found);
            call.arguments
                .args
                .iter()
                .for_each(|item| contextual_values(item, found));
        }
        Expr::If(conditional) => {
            contextual_values(&conditional.test, found);
            contextual_values(&conditional.body, found);
            contextual_values(&conditional.orelse, found);
        }
        Expr::Dict(dict) => {
            for item in &dict.items {
                if let Some(key) = &item.key {
                    contextual_values(key, found);
                }
                contextual_values(&item.value, found);
            }
        }
        _ => {}
    }
}

/// Names the evaluation context of a view expression provides, from Odoo's
/// `IGNORED_IN_EXPRESSION` (the same in 18.0, 19.0 and 20.0).
const IGNORED_IN_EXPRESSION: [&str; 22] = [
    "True",
    "False",
    "None",
    "self",
    "uid",
    "context",
    "context_today",
    "allowed_company_ids",
    "current_company_id",
    "time",
    "datetime",
    "relativedelta",
    "current_date",
    "today",
    "now",
    "abs",
    "len",
    "bool",
    "float",
    "str",
    "unicode",
    "set",
];

/// The literal `'xml_id'` values of the dictionaries in an `eval` list,
/// as `_update_xmlids` takes them. Anything else, or Python that does not
/// parse, yields nothing.
fn eval_xmlids(expr: &str) -> Vec<String> {
    let Ok(parsed) = parse_expression(expr.trim()) else {
        return Vec::new();
    };
    let Expr::List(list) = &*parsed.syntax().body else {
        return Vec::new();
    };
    list.elts
        .iter()
        .filter_map(|element| match element {
            Expr::Dict(dict) => dict.items.iter().find_map(|item| {
                let key = match &item.key {
                    Some(Expr::StringLiteral(key)) => key.value.to_str(),
                    _ => return None,
                };
                match &item.value {
                    Expr::StringLiteral(value) if key == "xml_id" => {
                        Some(value.value.to_str().trim().to_string())
                    }
                    _ => None,
                }
            }),
            _ => None,
        })
        .filter(|xmlid| !xmlid.is_empty())
        .collect()
}

/// The external ids of `%(...)d` and `%(...)s` in an attribute, as in a
/// button's `name="%(sale.action_view_sale_advance_payment_inv)d"`.
fn percent_refs(value: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut rest = value;
    while let Some(start) = rest.find("%(") {
        let after = &rest[start + 2..];
        let Some(end) = after.find(')') else {
            break;
        };
        if after[end + 1..].starts_with(['d', 's']) {
            found.push(&after[..end]);
        }
        rest = &after[end..];
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(lines: &[&str]) -> XmlFile {
        parse_xml(Path::new("views/test.xml"), &lines.join("\n"))
    }

    fn names(fields: &[ArchField]) -> Vec<(String, Vec<String>, bool)> {
        fields
            .iter()
            .map(|field| {
                (
                    field.name.to_string(),
                    field.within.iter().map(ToString::to_string).collect(),
                    field.locator,
                )
            })
            .collect()
    }

    #[test]
    fn decimal_precision_records_keep_their_names() {
        let file = parse(&[
            "<odoo>",
            "  <record id=\"decimal_uom\" model=\"decimal.precision\">",
            "    <field name=\"name\"> Product Unit </field>",
            "    <field name=\"digits\" eval=\"3\"/>",
            "  </record>",
            "  <record id=\"other\" model=\"res.partner\">",
            "    <field name=\"name\">Not a precision</field>",
            "  </record>",
            "</odoo>",
        ]);
        let found: Vec<(Option<&str>, &str, u32)> = file
            .data
            .precisions
            .iter()
            .map(|p| (p.id.as_deref(), p.name.as_str(), p.location.line.get()))
            .collect();
        assert_eq!(found, [(Some("decimal_uom"), "Product Unit", 2)]);
    }

    #[test]
    fn reads_records_views_and_their_fields() {
        let file = parse(&[
            "<?xml version='1.0' encoding='utf-8'?>",
            "<odoo>",
            "  <data noupdate='1'>",
            "    <record id='view_order_form' model='ir.ui.view'>",
            "      <field name='name'>sale.order.form</field>",
            "      <field name='model'>sale.order</field>",
            "      <field name='arch' type='xml'>",
            "        <form>",
            "          <field name='partner_id'/>",
            "          <field name='order_line'>",
            "            <list><field name='product_id'/></list>",
            "          </field>",
            "        </form>",
            "      </field>",
            "    </record>",
            "  </data>",
            "  <record id='tag_vip' model='res.partner.category'>",
            "    <field name='name'>VIP</field>",
            "  </record>",
            "</odoo>",
        ]);
        assert!(file.diagnostics.is_empty(), "{:?}", file.diagnostics);
        let records = &file.data.records;
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].id.as_deref(), Some("view_order_form"));
        assert_eq!(records[0].location.line.get(), 4);
        let view = records[0].view.as_ref().expect("a view record");
        assert_eq!(view.model, Some(ModelName::new("sale.order")));
        assert_eq!(
            names(&view.fields),
            [
                ("partner_id".to_string(), vec![], false),
                ("order_line".to_string(), vec![], false),
                (
                    "product_id".to_string(),
                    vec!["order_line".to_string()],
                    false
                ),
            ]
        );
        assert_eq!(records[1].model, ModelName::new("res.partner.category"));
        assert_eq!(records[1].fields[0].0, FieldName::new("name"));
        let arch = view.arch.as_ref().expect("the architecture");
        assert_eq!(arch.tag, "form");
        assert_eq!(arch.location.line.get(), 8);
        let line = arch.at(&[1, 0, 0]).expect("the embedded field");
        assert_eq!(
            (line.tag.as_str(), line.attribute("name")),
            ("field", Some("product_id"))
        );
        assert!(!view.primary);
        assert_eq!(view.priority, None);
    }

    #[test]
    fn views_keep_their_mode_priority_and_template_content() {
        let file = parse(&[
            "<odoo>",
            "  <record id='view_form_mine' model='ir.ui.view'>",
            "    <field name='inherit_id' ref='sale.view_order_form'/>",
            "    <field name='mode'>primary</field>",
            "    <field name='priority' eval='20'/>",
            "    <field name='arch' type='xml'>",
            "      <!-- a comment -->",
            "      <xpath expr=\"//field[@name='partner_id']\" position='after'>text</xpath>",
            "    </field>",
            "  </record>",
            "  <template id='report_mine' inherit_id='sale.report' primary='True' priority='5'>",
            "    <xpath expr='//div' position='inside'><span t-field='doc.name'/></xpath>",
            "  </template>",
            "  <template id='report_base'><div class='page'>Hello</div></template>",
            "  <record id='two_specs' model='ir.ui.view'>",
            "    <field name='arch' type='xml'>",
            "      <field name='a' position='after'/>",
            "      <field name='b' position='after'/>",
            "    </field>",
            "  </record>",
            "</odoo>",
        ]);
        let views: Vec<&View> = file
            .data
            .records
            .iter()
            .filter_map(|record| record.view.as_deref())
            .collect();
        let record = views[0];
        assert!(record.primary);
        assert_eq!(record.priority, Some(20));
        let arch = record.arch.as_ref().expect("the architecture");
        assert_eq!(arch.tag, "xpath");
        assert!(arch.children.is_empty());
        let template = views[1];
        assert!(template.primary);
        assert_eq!(template.priority, Some(5));
        let arch = template.arch.as_ref().expect("the template's specs");
        assert_eq!((arch.tag.as_str(), arch.attributes.len()), ("data", 0));
        assert_eq!(arch.at(&[0, 0]).map(|span| span.tag.as_str()), Some("span"));
        let arch = views[2].arch.as_ref().expect("the template's content");
        assert_eq!(
            (arch.tag.as_str(), arch.attribute("t-name")),
            ("t", Some("report_base"))
        );
        assert_eq!(arch.children[0].text.as_deref(), Some("Hello"));
        let arch = views[3].arch.as_ref().expect("both specs");
        assert_eq!(arch.tag, "data");
        let names: Vec<_> = arch
            .children
            .iter()
            .map(|spec| spec.attribute("name"))
            .collect();
        assert_eq!(names, [Some("a"), Some("b")]);
    }

    #[test]
    fn inherited_views_locate_fields_by_xpath_and_by_field() {
        let file = parse(&[
            "<odoo>",
            "  <record id='view_order_form_custom' model='ir.ui.view'>",
            "    <field name='model'>sale.order</field>",
            "    <field name='inherit_id' ref='sale.view_order_form'/>",
            "    <field name='arch' type='xml'>",
            "      <field name='partner_id' position='after'>",
            "        <field name='customer_ref'/>",
            "      </field>",
            "      <xpath expr=\"//field[@name='order_line']/list/field[@name='name']\" position='after'>",
            "        <field name='line_ref'/>",
            "        <attribute name='invisible'>1</attribute>",
            "      </xpath>",
            "    </field>",
            "  </record>",
            "</odoo>",
        ]);
        let view = file.data.records[0].view.as_ref().expect("a view record");
        assert_eq!(view.inherit_id.as_deref(), Some("sale.view_order_form"));
        assert_eq!(
            names(&view.fields),
            [
                ("partner_id".to_string(), vec![], true),
                ("customer_ref".to_string(), vec![], false),
                (
                    "line_ref".to_string(),
                    vec!["order_line".to_string()],
                    false
                ),
            ]
        );
        let refs: Vec<(&str, RefKind)> = file
            .data
            .refs
            .iter()
            .map(|r| (r.xmlid.as_str(), r.kind))
            .collect();
        assert_eq!(refs, [("sale.view_order_form", RefKind::InheritId)]);
    }

    #[test]
    fn keeps_the_code_of_server_actions_and_its_model() {
        let file = parse(&[
            "<odoo>",
            "  <record id='action_x' model='ir.actions.server'>",
            "    <field name='model_id' ref='stock.model_stock_move'/>",
            "    <field name='code'>",
            "records.write({'name': 'x'})",
            "    </field>",
            "  </record>",
            "  <record id='cron_x' model='ir.cron'>",
            "    <field name='model_id' ref='model_res_partner'/>",
            "    <field name='code'>model._cron_x()</field>",
            "  </record>",
            "  <record id='plain' model='ir.actions.server'>",
            "    <field name='code'>   </field>",
            "  </record>",
            "</odoo>",
        ]);
        let found: Vec<(Option<&str>, &str, u32)> = file
            .data
            .server_code
            .iter()
            .map(|code| {
                (
                    code.model.as_deref(),
                    code.code.trim(),
                    code.location.line.get(),
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (
                    Some("stock.model_stock_move"),
                    "records.write({'name': 'x'})",
                    4
                ),
                (Some("model_res_partner"), "model._cron_x()", 10),
            ]
        );
    }

    #[test]
    fn finds_every_kind_of_reference() {
        let file = parse(&[
            "<odoo>",
            "  <record id='action_rule' model='base.automation'>",
            "    <field name='model_id' ref='sale.model_sale_order'/>",
            "    <field name='group_ids' eval=\"[(4, ref('base.group_user')), (4, ref(&quot;sales_team.group_sale_manager&quot;))]\"/>",
            "  </record>",
            "  <menuitem id='menu_custom' action='action_custom' parent='sale.sale_menu_root' groups='base.group_user,!base.group_portal'>",
            "    <menuitem id='menu_child' action='sale.action_orders'/>",
            "  </menuitem>",
            "  <template id='report_custom' inherit_id='sale.report_saleorder_document'>",
            "    <button name='%(sale.action_view_sale_advance_payment_inv)d' type='action' groups='sale.group_rating'/>",
            "  </template>",
            "  <function model='res.partner' name='_install_hook'/>",
            "</odoo>",
        ]);
        let refs: Vec<(&str, RefKind)> = file
            .data
            .refs
            .iter()
            .map(|r| (r.xmlid.as_str(), r.kind))
            .collect();
        assert_eq!(
            refs,
            [
                ("sale.model_sale_order", RefKind::Ref),
                ("base.group_user", RefKind::Eval),
                ("sales_team.group_sale_manager", RefKind::Eval),
                ("action_custom", RefKind::Action),
                ("sale.sale_menu_root", RefKind::Parent),
                ("base.group_user", RefKind::Groups),
                ("base.group_portal", RefKind::Groups),
                ("sale.action_orders", RefKind::Action),
                ("sale.report_saleorder_document", RefKind::InheritId),
                ("sale.action_view_sale_advance_payment_inv", RefKind::Action),
                ("sale.group_rating", RefKind::ViewGroups),
            ]
        );
        let menus: Vec<&str> = file
            .data
            .records
            .iter()
            .filter_map(|record| record.id.as_deref())
            .collect();
        assert_eq!(
            menus,
            ["action_rule", "menu_custom", "menu_child", "report_custom"]
        );
        assert_eq!(file.data.models[0].0, ModelName::new("res.partner"));
    }

    #[test]
    fn a_dtd_is_refused_so_no_entity_is_expanded() {
        let file = parse(&[
            "<?xml version='1.0'?>",
            "<!DOCTYPE odoo [",
            "  <!ENTITY a 'aaaaaaaaaa'>",
            "  <!ENTITY b '&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;'>",
            "  <!ENTITY c '&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;'>",
            "]>",
            "<odoo><record id='x' model='res.partner'><field name='name'>&c;</field></record></odoo>",
        ]);
        assert!(file.data.records.is_empty());
        assert_eq!(file.diagnostics.len(), 1);
        assert_eq!(file.diagnostics[0].kind, DiagnosticKind::InvalidXml);
    }

    #[test]
    fn broken_and_too_deep_files_are_reported() {
        let broken = parse(&["<odoo>", "  <record id='x' model='res.partner'>", "</odoo>"]);
        assert_eq!(broken.diagnostics[0].kind, DiagnosticKind::InvalidXml);

        let deep = format!(
            "<odoo><record id='v' model='ir.ui.view'><field name='arch'>{}{}</field></record></odoo>",
            "<div>".repeat(MAX_DEPTH + 10),
            "</div>".repeat(MAX_DEPTH + 10)
        );
        let file = parse_xml(Path::new("views/deep.xml"), &deep);
        assert_eq!(file.diagnostics.len(), 1);
        assert_eq!(file.diagnostics[0].kind, DiagnosticKind::XmlTooDeep);
        assert_eq!(file.data.records.len(), 1);
    }

    #[test]
    fn a_data_root_holds_records_as_odoo_does() {
        let file = parse(&["<data><record id='a' model='res.partner'/></data>"]);
        assert_eq!(file.data.records.len(), 1);
    }

    #[test]
    fn other_root_elements_are_not_odoo_data() {
        let file = parse(&["<templates><t t-name='x'><field name='y'/></t></templates>"]);
        assert_eq!(file, XmlFile::default());
    }

    #[test]
    fn update_xmlids_names_records_made_elsewhere() {
        let file = parse(&[
            "<odoo>",
            "  <function model='ir.model.data' name='_update_xmlids'>",
            "    <value model='base' eval=\"[{",
            "        'xml_id': 'stock.stock_location_stock',",
            "        'record': obj().env.ref('stock.warehouse0').lot_stock_id,",
            "    }, {'record': obj(), 'xml_id': 'stock.picking_type_in'}, {'xml_id': name}]\"/>",
            "  </function>",
            "  <function model='ir.model.data' name='_update_xmlids'>",
            "    <value eval='not python ['/>",
            "  </function>",
            "  <function model='res.partner' name='_update_xmlids'>",
            "    <value eval=\"[{'xml_id': 'base.not_this'}]\"/>",
            "  </function>",
            "</odoo>",
        ]);
        let ids: Vec<(&str, u32)> = file
            .data
            .xmlids
            .iter()
            .map(|(xmlid, at)| (xmlid.as_str(), at.line.get()))
            .collect();
        assert_eq!(
            ids,
            [
                ("stock.stock_location_stock", 3),
                ("stock.picking_type_in", 3)
            ]
        );
    }

    #[test]
    fn view_expressions_name_the_fields_odoo_checks() {
        let file = parse(&[
            "<odoo><record id='v' model='ir.ui.view'><field name='arch' type='xml'>",
            "<form>",
            "  <field name='partner_id' invisible=\"not state or context.get('x') or uid\"",
            "         domain=\"[('country_id.code', '=', company_id.country_code), '|', ('active', '=', True)]\"/>",
            "  <field name='line_ids' readonly=\"locked\">",
            "    <list><field name='qty' column_invisible=\"parent.hide_qty\" required=\"parent and product_id\"/></list>",
            "  </field>",
            "  <button name='go' invisible='today &gt; date_deadline' context=\"{'default_user_id': user_id}\"/>",
            "  <div invisible='not ( broken'/>",
            "</form>",
            "</field></record>",
            "<record id='s' model='ir.ui.view'><field name='arch' type='xml'>",
            "<search><field name='name' filter_domain=\"[('ref', 'ilike', raw_value)]\"/></search>",
            "</field></record>",
            "<record id='i' model='ir.ui.view'><field name='arch' type='xml'>",
            "<field name='date' position='attributes'><attribute name='invisible'>not posted</attribute></field>",
            "</field></record></odoo>",
        ]);
        let expressions = |index: usize| -> Vec<(String, Vec<String>, String)> {
            file.data.records[index]
                .view
                .as_ref()
                .expect("a view")
                .fields
                .iter()
                .filter_map(|field| {
                    let attribute = field.attribute.clone()?;
                    let within = field
                        .within
                        .iter()
                        .map(|name| name.as_str().to_string())
                        .collect();
                    Some((field.name.as_str().to_string(), within, attribute))
                })
                .collect()
        };
        let named = |name: &str, within: &[&str], attribute: &str| {
            (
                name.to_string(),
                within.iter().map(|name| name.to_string()).collect(),
                attribute.to_string(),
            )
        };
        assert_eq!(
            expressions(0),
            [
                named("state", &[], "invisible"),
                named("country_id.code", &["partner_id"], "domain"),
                named("active", &["partner_id"], "domain"),
                named("company_id", &[], "domain"),
                named("locked", &[], "readonly"),
                named("hide_qty", &[], "column_invisible"),
                named("product_id", &["line_ids"], "required"),
                named("date_deadline", &[], "invisible"),
                named("user_id", &[], "context"),
            ]
        );
        assert_eq!(expressions(1), [named("ref", &[], "filter_domain")]);
        assert_eq!(expressions(2), [named("posted", &[], "invisible")]);
    }
}

#[cfg(test)]
mod template_tests {
    use super::*;

    #[test]
    fn static_templates_are_read_as_the_asset_bundle_reads_them() {
        let file = parse_templates(
            Path::new("static/src/form.xml"),
            "<templates xml:space=\"preserve\">\n\
             <t t-name=\"web.Base\"><div class=\"o_base\"/></t>\n\
             <t t-name=\"my.Primary\" t-inherit=\"web.Base\"><xpath expr=\"//div\" position=\"inside\"><span/></xpath></t>\n\
             <t t-inherit=\"web.Base\" t-inherit-mode=\"extension\"><xpath expr=\"//div\" position=\"after\"/></t>\n\
             <div>no template</div>\n\
             </templates>",
        );
        assert!(file.diagnostics.is_empty());
        let read: Vec<(Option<&str>, Option<&str>, bool, usize)> = file
            .templates
            .iter()
            .map(|template| {
                (
                    template.name.as_deref(),
                    template.inherit.as_deref(),
                    template.extension,
                    template.location.line.get() as usize,
                )
            })
            .collect();
        assert_eq!(
            read,
            [
                (Some("web.Base"), None, false, 2),
                (Some("my.Primary"), Some("web.Base"), false, 3),
                (None, Some("web.Base"), true, 4),
            ]
        );
        assert_eq!(
            file.templates[0].arch.children[0].attribute("class"),
            Some("o_base")
        );
        assert!(
            !parse_templates(Path::new("x.xml"), "<templates>")
                .diagnostics
                .is_empty()
        );
    }
}
