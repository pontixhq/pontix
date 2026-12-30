//! The RelaxNG schemas Odoo checks some view types against
//! (`odoo/addons/base/rng/<type>_view.rng`): which attributes each element
//! of such a view may carry.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::path::Path;

use pontix_core::Location;
use roxmltree::{Document, Node};

const RNG: &str = "http://relaxng.org/ns/structure/1.0";
/// Includes and references are followed this deep at most.
const MAX_DEPTH: usize = 64;

/// The attributes the schema of one view type lets each element carry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewSchema {
    /// Each element the schema names, by tag.
    pub elements: BTreeMap<String, Allowed>,
}

/// What one element of a view may carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Allowed {
    /// The attributes it may carry, each where the schema names it first.
    pub attributes: BTreeMap<String, Location>,
    /// Whether it may carry any attribute at all, or ones the schema does
    /// not name: nothing it carries can then be said to be refused.
    pub any: bool,
    /// Where the schema names the element.
    pub location: Location,
}

/// The schema of `<view_type>_view.rng` among `files` (file name, text),
/// with the files it includes. `dir` is the folder the files are in, as
/// locations give it. `None` when the file is not there or cannot be read.
pub fn read_view_schema(
    files: &BTreeMap<String, String>,
    dir: &Path,
    view_type: &str,
) -> Option<ViewSchema> {
    let mut documents = Vec::new();
    let mut pending = vec![format!("{view_type}_view.rng")];
    let mut seen = BTreeSet::new();
    while let Some(name) = pending.pop() {
        if !seen.insert(name.clone()) || seen.len() > MAX_DEPTH {
            continue;
        }
        let document = Document::parse(files.get(&name)?).ok()?;
        pending.extend(
            document
                .descendants()
                .filter(|node| is(*node, "include"))
                .filter_map(|node| node.attribute("href").map(str::to_string)),
        );
        documents.push((name, document));
    }
    let at = |file: &str, document: &Document<'_>, node: Node<'_, '_>| {
        let row = document.text_pos_at(node.range().start).row;
        Location::new(
            dir.join(file),
            NonZeroU32::new(row).unwrap_or(NonZeroU32::MIN),
        )
    };
    let mut defines: BTreeMap<&str, Vec<(&str, &Document<'_>, Node<'_, '_>)>> = BTreeMap::new();
    for (file, document) in &documents {
        for node in document.descendants().filter(|node| is(*node, "define")) {
            if let Some(name) = node.attribute("name") {
                defines
                    .entry(name)
                    .or_default()
                    .push((file, document, node));
            }
        }
    }
    let mut schema = ViewSchema::default();
    for (file, document) in &documents {
        for node in document.descendants().filter(|node| is(*node, "element")) {
            let Some(tag) = node.attribute("name") else {
                continue;
            };
            let allowed = schema
                .elements
                .entry(tag.to_string())
                .or_insert_with(|| Allowed {
                    attributes: BTreeMap::new(),
                    any: false,
                    location: at(file, document, node),
                });
            let mut walk = Walk {
                defines: &defines,
                at: &at,
                allowed,
            };
            walk.children(file, document, node, &mut BTreeSet::new(), 0);
        }
    }
    Some(schema)
}

fn is(node: Node<'_, '_>, name: &str) -> bool {
    node.is_element() && node.tag_name().name() == name && node.tag_name().namespace() == Some(RNG)
}

type Defines<'d, 'i> = BTreeMap<&'d str, Vec<(&'d str, &'d Document<'i>, Node<'d, 'i>)>>;

struct Walk<'w, 'd, 'i, F> {
    defines: &'w Defines<'d, 'i>,
    at: &'w F,
    allowed: &'w mut Allowed,
}

impl<'d, 'i, F> Walk<'_, 'd, 'i, F>
where
    F: Fn(&str, &Document<'i>, Node<'d, 'i>) -> Location,
{
    /// The attributes under `node`, through references, without going into
    /// the elements it holds.
    fn children(
        &mut self,
        file: &str,
        document: &'d Document<'i>,
        node: Node<'d, 'i>,
        followed: &mut BTreeSet<&'d str>,
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            self.allowed.any = true;
            return;
        }
        for child in node.children().filter(|child| child.is_element()) {
            if is(child, "element") {
                continue;
            }
            if is(child, "attribute") {
                match child.attribute("name") {
                    Some(name) => {
                        let location = (self.at)(file, document, child);
                        self.allowed
                            .attributes
                            .entry(name.to_string())
                            .or_insert(location);
                    }
                    // `<rng:anyName/>` or a name class Pontix does not read.
                    None => self.allowed.any = true,
                }
                continue;
            }
            if is(child, "ref") {
                let Some(name) = child.attribute("name") else {
                    continue;
                };
                if !followed.insert(name) {
                    continue;
                }
                let Some(found) = self.defines.get(name) else {
                    self.allowed.any = true;
                    continue;
                };
                for &(file, document, define) in found {
                    self.children(file, document, define, followed, depth + 1);
                }
                continue;
            }
            self.children(file, document, child, followed, depth + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attributes_are_followed_through_references_and_includes() {
        let common = r#"<rng:grammar xmlns:rng="http://relaxng.org/ns/structure/1.0">
  <rng:define name="access">
    <rng:optional><rng:attribute name="groups"/></rng:optional>
  </rng:define>
  <rng:define name="group">
    <rng:element name="group">
      <rng:ref name="access"/>
      <rng:optional><rng:attribute name="name"/></rng:optional>
      <rng:zeroOrMore><rng:element name="filter"><rng:attribute name="string"/></rng:element></rng:zeroOrMore>
    </rng:element>
  </rng:define>
</rng:grammar>"#;
        let search = r#"<rng:grammar xmlns:rng="http://relaxng.org/ns/structure/1.0">
  <rng:include href="common.rng"/>
  <rng:start>
    <rng:element name="search">
      <rng:zeroOrMore><rng:ref name="group"/></rng:zeroOrMore>
      <rng:zeroOrMore><rng:attribute><rng:anyName/></rng:attribute></rng:zeroOrMore>
    </rng:element>
  </rng:start>
</rng:grammar>"#;
        let files = BTreeMap::from([
            ("common.rng".to_string(), common.to_string()),
            ("search_view.rng".to_string(), search.to_string()),
        ]);
        let schema = read_view_schema(&files, Path::new("odoo/addons/base/rng"), "search")
            .expect("a schema");
        let group = &schema.elements["group"];
        assert_eq!(
            group.attributes.keys().collect::<Vec<_>>(),
            ["groups", "name"],
            "the filter's attribute stays with the filter"
        );
        assert!(!group.any);
        assert_eq!(group.attributes["groups"].line.get(), 3);
        assert_eq!(
            *group.attributes["groups"].file,
            *Path::new("odoo/addons/base/rng/common.rng")
        );
        assert!(schema.elements["search"].any);
        assert_eq!(
            schema.elements["filter"]
                .attributes
                .keys()
                .collect::<Vec<_>>(),
            ["string"]
        );
        assert!(read_view_schema(&files, Path::new("rng"), "list").is_none());
    }
}
