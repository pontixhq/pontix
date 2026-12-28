//! Odoo versions and the rules that differ between them.
//!
//! Every rule that depends on the Odoo version lives here, matched
//! exhaustively, so supporting a new version means the compiler points at
//! each rule to decide. Each rule cites the core source it follows.

/// Odoo versions whose rules Pontix knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum OdooVersion {
    /// Odoo 18.0.
    V18,
    /// Odoo 19.0.
    V19,
    /// Odoo 20.0.
    V20,
}

impl OdooVersion {
    /// The version written as a series, `18.0`, or as its major number,
    /// `18`. `None` for a version Pontix does not know.
    pub fn parse(written: &str) -> Option<Self> {
        let written = written.trim();
        let major = written.strip_suffix(".0").unwrap_or(written);
        match major {
            "18" => Some(Self::V18),
            "19" => Some(Self::V19),
            "20" => Some(Self::V20),
            _ => None,
        }
    }

    /// The version of Odoo's `version_info[:2]`, as `odoo/release.py`
    /// writes it.
    pub fn from_release(major: u32, minor: u32) -> Option<Self> {
        match (major, minor) {
            (18, 0) => Some(Self::V18),
            (19, 0) => Some(Self::V19),
            (20, 0) => Some(Self::V20),
            _ => None,
        }
    }

    /// The version that follows: the only one Pontix upgrades to.
    pub fn next(self) -> Option<Self> {
        match self {
            Self::V18 => Some(Self::V19),
            Self::V19 => Some(Self::V20),
            Self::V20 => None,
        }
    }

    /// Whether a new database gets demo data unless told otherwise. Odoo 19
    /// replaced `--without-demo` with `--with-demo`, off by default; 20.0
    /// keeps it (`odoo/tools/config.py:261`).
    pub fn demo_by_default(self) -> bool {
        match self {
            Self::V18 => true,
            Self::V19 | Self::V20 => false,
        }
    }

    /// Whether the ORM normalizes a condition before it calls a field's
    /// `search=` method: `'='` arrives as `'in'`, `'!='` as `'not in'`, and a
    /// boolean condition as `'in'`/`'not in'` `[True]`. New in Odoo 19, kept
    /// in 20.0 (`odoo/orm/domains.py`, `_optimize_field_search_method`).
    pub fn normalizes_search_operators(self) -> bool {
        match self {
            Self::V18 => false,
            Self::V19 | Self::V20 => true,
        }
    }

    /// Whether `@api.model` on `create` makes it take a list of dictionaries,
    /// as `@api.model_create_multi` does, rather than one at a time. New in
    /// Odoo 19, kept in 20.0 (`odoo/orm/decorators.py`, `model`).
    pub fn api_model_create_takes_list(self) -> bool {
        match self {
            Self::V18 => false,
            Self::V19 | Self::V20 => true,
        }
    }

    /// Whether OWL's `Component` refuses static `props` and `defaultProps`:
    /// the Owl 3 compatibility layer of 20.0 throws when it creates such a
    /// component (`web/static/src/owl2/owl3_compatibility_layer.js`).
    pub fn owl_refuses_static_props(self) -> bool {
        matches!(self, Self::V20)
    }

    /// OWL template directives the version's OWL no longer compiles and
    /// Odoo's `upgrade_code` does not rewrite. Owl 3 (20.0) removed `t-raw`,
    /// `t-slot` and `t-portal` (`REMOVED_DIRECTIVES` in
    /// `web/static/lib/owl/owl.js`); `upgrade_code` rewrites the last two.
    pub fn owl_removed_directives(self) -> &'static [&'static str] {
        match self {
            Self::V18 | Self::V19 => &[],
            Self::V20 => &["t-raw"],
        }
    }

    /// Whether binary fields hold a `BinaryValue` of the raw content rather
    /// than base64: 20.0 reads them so and refuses bytes when writing
    /// (`odoo/orm/fields_binary.py`, `Binary.convert_to_cache`).
    pub fn binary_values(self) -> bool {
        matches!(self, Self::V20)
    }

    /// Whether `@http.route(type='json')` is a deprecated alias of
    /// `type='jsonrpc'` (`route()` in `odoo/http.py`; 20.0:
    /// `odoo/http/routing_map.py`).
    pub fn json_route_deprecated(self) -> bool {
        matches!(self, Self::V19 | Self::V20)
    }

    /// The series string, as in `odoo/release.py`: `18.0`, `19.0`.
    pub fn series(self) -> &'static str {
        match self {
            Self::V18 => "18.0",
            Self::V19 => "19.0",
            Self::V20 => "20.0",
        }
    }

    /// Manifest file names this version looks for in a module directory, in
    /// the order it tries them (`MANIFEST_NAMES`). Odoo 19 dropped
    /// `__openerp__.py` (20.0: `odoo/modules/module.py:57`).
    pub fn manifest_file_names(self) -> &'static [&'static str] {
        match self {
            Self::V18 => &["__manifest__.py", "__openerp__.py"],
            Self::V19 | Self::V20 => &["__manifest__.py"],
        }
    }

    /// Whether an empty `depends` means `['base']` (every module but `base`
    /// itself). Odoo 19 added this rule to `_load_manifest` (20.0:
    /// `odoo/modules/module.py:472-475`).
    pub fn empty_depends_means_base(self) -> bool {
        match self {
            Self::V18 => false,
            Self::V19 | Self::V20 => true,
        }
    }

    /// Whether a `test_` module loads right after its deepest dependency
    /// instead of in name order (`ModuleNode.order_name`, Odoo 19 and 20).
    pub fn test_modules_follow_dependency(self) -> bool {
        match self {
            Self::V18 => false,
            Self::V19 | Self::V20 => true,
        }
    }

    /// Odoo's `adapt_version`: the canonical `<series>.x.y[.z]` form of a
    /// manifest version, or `None` where Odoo raises `ValueError`.
    ///
    /// Odoo 18 prefixes anything not already in the series and then requires
    /// `x.y` or `x.y.z` after the prefix, so another series is invalid. Odoo 19
    /// and 20 accept two to five integer parts and prefix only short versions,
    /// so another series stays as written and fails [`Self::is_own_series`].
    pub fn adapt_module_version(self, written: &str) -> Option<String> {
        let series = self.series();
        match self {
            Self::V18 => {
                let (adapted, rest) = match written.strip_prefix(&format!("{series}.")) {
                    Some(rest) => (written.to_string(), rest),
                    None => (format!("{series}.{written}"), written),
                };
                let parts: Vec<&str> = rest.split('.').collect();
                let well_formed = (2..=3).contains(&parts.len())
                    && parts
                        .iter()
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
                well_formed.then_some(adapted)
            }
            Self::V19 | Self::V20 => {
                let parts: Vec<&str> = written.split('.').collect();
                if !(2..=5).contains(&parts.len()) || !parts.iter().all(|part| is_python_int(part))
                {
                    return None;
                }
                Some(if parts.len() <= 3 && !written.starts_with(series) {
                    format!("{series}.{written}")
                } else {
                    written.to_string()
                })
            }
        }
    }

    /// Whether an adapted module version belongs to this series
    /// (`check_version`).
    pub fn is_own_series(self, adapted: &str) -> bool {
        adapted
            .strip_prefix(self.series())
            .is_some_and(|rest| rest.starts_with('.'))
    }
}

/// Whether Python's `int()` accepts `text`: optional surrounding whitespace,
/// an optional sign, and digits that may be grouped with single underscores.
fn is_python_int(text: &str) -> bool {
    let trimmed = text.trim();
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    !digits.is_empty()
        && !digits.starts_with('_')
        && !digits.ends_with('_')
        && !digits.contains("__")
        && digits.chars().all(|c| c.is_ascii_digit() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_read_as_written_and_follow_each_other() {
        assert_eq!(OdooVersion::parse("18.0"), Some(OdooVersion::V18));
        assert_eq!(OdooVersion::parse(" 19 "), Some(OdooVersion::V19));
        assert_eq!(OdooVersion::parse("17.0"), None);
        assert_eq!(OdooVersion::parse("saas~18.2"), None);
        assert_eq!(OdooVersion::from_release(19, 0), Some(OdooVersion::V19));
        assert_eq!(OdooVersion::from_release(18, 2), None);
        assert_eq!(OdooVersion::V18.next(), Some(OdooVersion::V19));
        assert_eq!(OdooVersion::V19.next(), Some(OdooVersion::V20));
        assert_eq!(OdooVersion::V20.next(), None);
    }

    #[test]
    fn short_and_own_series_versions_are_adapted() {
        for (version, written, adapted) in [
            (OdooVersion::V19, "19.0.1.0.0", "19.0.1.0.0"),
            (OdooVersion::V19, "1.0", "19.0.1.0"),
            (OdooVersion::V19, "1.2.3", "19.0.1.2.3"),
            (OdooVersion::V18, "18.0.1.0.0", "18.0.1.0.0"),
            (OdooVersion::V18, "1.0", "18.0.1.0"),
        ] {
            assert_eq!(
                version.adapt_module_version(written).as_deref(),
                Some(adapted),
                "{version:?} {written}"
            );
            assert!(version.is_own_series(adapted));
        }
    }

    #[test]
    fn another_series_is_kept_by_19_and_rejected_by_18() {
        let kept = OdooVersion::V19.adapt_module_version("18.0.1.0.0");
        assert_eq!(kept.as_deref(), Some("18.0.1.0.0"));
        assert!(!OdooVersion::V19.is_own_series("18.0.1.0.0"));
        assert_eq!(OdooVersion::V18.adapt_module_version("17.0.1.0.0"), None);
    }

    #[test]
    fn malformed_versions_are_rejected() {
        for (version, written) in [
            (OdooVersion::V19, "1"),
            (OdooVersion::V19, "1.0.0.0.0.0"),
            (OdooVersion::V19, "1.x"),
            (OdooVersion::V18, "1.0.0.0"),
            (OdooVersion::V18, "v1.0"),
        ] {
            assert_eq!(
                version.adapt_module_version(written),
                None,
                "{version:?} {written}"
            );
        }
    }

    #[test]
    fn python_int_accepts_what_python_accepts() {
        for text in ["0", "10", " 1 ", "+1", "-1", "1_000"] {
            assert!(is_python_int(text), "{text}");
        }
        for text in ["", "x", "1.0", "_1", "1_", "1__0", "+"] {
            assert!(!is_python_int(text), "{text}");
        }
    }
}
