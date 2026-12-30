//! Issues turned into findings: one per module, PTX code and subject, with
//! every place it shows up, a severity and the basis it is reported on.

use std::collections::{BTreeMap, BTreeSet};

use pontix_core::{
    Basis, Category, CodeUse, Confidence, CoreBasis, FieldName, Finding, ModelName, ModuleName,
    OdooVersion, PtxCode, RefKind, Severity, Storage, Suggestion,
};

use crate::check::JSON_ROUTE;
use crate::{
    ApiUse, ConfigKindChange, ConfigRead, FieldClash, Issue, KeyUse, ModelUse, PathUse, PortLoss,
    Problem, Scan, Since,
};

/// What Pontix does not check yet. A report always lists them, so that no
/// finding never reads as safe.
pub const NOT_COVERED: &[&str] = &[
    // What web client code does: method bodies, services, props, legacy
    // `odoo.define` modules. Imports, patched members and inherited OWL
    // templates are checked.
    "js_logic",
    // QWeb outside reports (website pages, mail templates, portal), and
    // report variables Pontix cannot type.
    "qweb_outside_reports",
    // Python code whose model Pontix cannot tell, such as a method
    // parameter.
    "untyped_python",
];

/// The findings of a scan, ready for people and tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The version upgraded from.
    pub source: OdooVersion,
    /// The version upgraded to.
    pub target: OdooVersion,
    /// Findings by module, then severity, code and subject.
    pub findings: Vec<Finding>,
    /// What Pontix did not check: [`NOT_COVERED`].
    pub not_covered: &'static [&'static str],
}

/// What to do instead of a model that is gone, where the target replaced it
/// in a way its name alone does not say.
fn model_note(target: OdooVersion, model: &str) -> Option<&'static str> {
    match (target, model) {
        // 20.0, odoo/addons/base/models/ir_access.py: one row per group and
        // model, with the operations it allows and an optional domain; core
        // modules ship security/ir.access.csv (upgrade_code/19.4-00-ir-access.py).
        (OdooVersion::V20, "ir.model.access" | "ir.rule") => Some(
            "20.0 replaces ir.model.access and ir.rule with ir.access: one row per group and model in security/ir.access.csv (id,name,model_id,group_id/id,operation,domain), where operation lists the letters c, r, u, d it allows and domain holds what was a record rule.",
        ),
        _ => None,
    }
}

/// What to use instead of a framework name that is gone, or how the module
/// reaches it, where the name alone does not say.
fn api_note(target: OdooVersion, api: &str) -> Option<&'static str> {
    if api == JSON_ROUTE {
        return Some("Write type='jsonrpc'.");
    }
    // 20.0: odoo/orm/environments.py, Environment.website.
    if (target, api) == (OdooVersion::V20, "website.get_current_website") {
        return Some(
            "20.0 gives the current website as self.env.website, from the website_id of the context.",
        );
    }
    // 20.0: odoo/addons/test_lint/tests/test_model_attributes.py,
    // DEPRECATED_MODEL_ATTRIBUTES.
    if (target, api) == (OdooVersion::V20, "BaseModel._table_query") {
        return Some(
            "20.0 reads a model's rows from the SQL that _table_sql() returns: override that.",
        );
    }
    // What core's own warnings say: odoo/http.py, odoo/sql_db.py and
    // odoo/orm/environments.py (19.0, and 20.0 for `clear`).
    match api {
        "odoo.http.request.uid" => return Some("Write request.env.uid."),
        "odoo.http.request.context" => return Some("Write request.env.context."),
        "odoo.http.request.cr" | "odoo.http.request._cr" => return Some("Write request.env.cr."),
        "odoo.api.Environment.reset" => return Some("Write env.transaction.reset()."),
        "odoo.api.Environment.clear" => return Some("Write env.transaction.clear()."),
        "odoo.sql_db.Cursor.split_for_in_conditions" => {
            return Some("Write odoo.tools.split_every(cr.IN_MAX, ids).");
        }
        _ => {}
    }
    if let Some(member) = api.strip_prefix("odoo.modules.registry.Registry.") {
        return Some(match (target, member) {
            // 20.0: odoo/orm/environments.py, Transaction.invalidate_ormcache
            // (upgrade_code/19.4-00-ormcache-on-transaction.py).
            (OdooVersion::V20, "clear_cache") => {
                "Reached through env.registry or a model's pool; 20.0 clears caches with env.transaction.invalidate_ormcache(cache_name)."
            }
            _ => "Reached through env.registry or a model's pool.",
        });
    }
    None
}

/// Groups the issues of a scan into findings.
pub fn report(scan: &Scan) -> Report {
    let version = scan.changes.target;
    let target = version.series();
    let mut grouped: BTreeMap<(ModuleName, Severity, PtxCode, String), Finding> = BTreeMap::new();
    let mut demo: BTreeMap<ModuleName, BTreeSet<&str>> = BTreeMap::new();
    for issue in &scan.issues {
        if let Problem::DemoRecord { xmlid } = &issue.problem {
            demo.entry(issue.module.clone()).or_default().insert(xmlid);
        }
        let classified = classify(issue, version);
        let severity = match issue.since {
            Since::Before => Severity::Info,
            Since::Upgrade => classified.severity.unwrap_or(classified.code.severity()),
        };
        let key = (
            issue.module.clone(),
            severity,
            classified.code,
            classified.subject.clone(),
        );
        let finding = grouped.entry(key).or_insert_with(|| Finding {
            code: classified.code,
            severity,
            category: match classified.code.category() {
                // Raised to an error, because here it does not run at all.
                Category::Behavior
                    if severity == Severity::Error
                        && classified.code.severity() != Severity::Error =>
                {
                    Category::CodeBreak
                }
                category => category,
            },
            module: issue.module.clone(),
            subject: classified.subject,
            message: classified.message,
            locations: Vec::new(),
            basis: basis(issue),
            suggestion: classified.suggestion,
        });
        if !finding.locations.contains(&issue.at) {
            finding.locations.push(issue.at.clone());
        }
    }
    let mut findings: Vec<Finding> = grouped.into_values().collect();
    for finding in &mut findings {
        if finding.code == PtxCode::T802
            && let Some(records) = demo.get(&finding.module)
        {
            finding.message = demo_message(records, target);
        }
        finding
            .locations
            .sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    }
    Report {
        source: scan.changes.source,
        target: scan.changes.target,
        findings,
        not_covered: NOT_COVERED,
    }
}

fn basis(issue: &Issue) -> Basis {
    if let Some(rule) = issue.evidence.rule {
        return Basis::Rule(rule);
    }
    CoreBasis::new(issue.evidence.before.clone(), issue.evidence.after.clone())
        .map_or(Basis::NotInCore, Basis::Core)
}

struct Classified {
    code: PtxCode,
    /// A severity other than the code's own.
    severity: Option<Severity>,
    subject: String,
    message: String,
    suggestion: Option<Suggestion>,
}

fn classify(issue: &Issue, version: OdooVersion) -> Classified {
    let target = version.series();
    let plain = |code, subject: String, message: String| Classified {
        code,
        severity: None,
        subject,
        message,
        suggestion: None,
    };
    match &issue.problem {
        Problem::DependencyGone {
            dependency,
            renamed,
            missing,
        } => Classified {
            suggestion: renamed.as_ref().map(|renamed| Suggestion {
                rename_to: renamed.to.to_string(),
                confidence: renamed.confidence,
            }),
            ..plain(
                PtxCode::M001,
                dependency.to_string(),
                if missing.is_empty() {
                    format!("Dependency {dependency} cannot be installed in {target}.")
                } else {
                    format!(
                        "Dependency {dependency} cannot be installed in {target}: it needs {}, which no {target} folder holds.",
                        missing
                            .iter()
                            .map(ModuleName::as_str)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                },
            )
        },
        Problem::ManifestVersion { written } => plain(
            PtxCode::M002,
            issue.module.to_string(),
            format!(
                "Manifest version {written} is not a {target} version: Odoo skips the module without an error."
            ),
        ),
        Problem::AssetTargetGone {
            bundle,
            directive,
            path,
        } => plain(
            PtxCode::J401,
            format!("{bundle} {path}"),
            format!(
                "The {directive} entry of bundle {bundle} points to {path}, which {target} no longer has: Odoo stops building the bundle (file not found in bundle), and what loads it fails."
            ),
        ),
        Problem::AssetFileGone { bundle, path } => plain(
            PtxCode::J402,
            format!("{bundle} {path}"),
            format!(
                "Bundle {bundle} gets {path}, which {target} no longer has: the file is missing from the bundle."
            ),
        ),
        Problem::AssetBundleGone { bundle, included } => plain(
            PtxCode::J402,
            bundle.clone(),
            if *included {
                format!(
                    "The included bundle {bundle} is no longer declared in {target}: nothing is included."
                )
            } else {
                format!(
                    "Bundle {bundle} is no longer declared in {target}: nothing loads what the module adds to it."
                )
            },
        ),
        Problem::StaleMigration { versions, may_run } => {
            let folders = versions.join(", ");
            if *may_run {
                plain(
                    PtxCode::M003,
                    issue.module.to_string(),
                    format!(
                        "Scripts in migrations/ for {folders}: on the way to {target}, Odoo runs them only where the installed version of the module is older. Keep them while such databases exist, and check that they work in {target}."
                    ),
                )
            } else {
                plain(
                    PtxCode::M003,
                    format!("{} (earlier series)", issue.module),
                    format!(
                        "Scripts in migrations/ for {folders}: older than the series upgraded from, so Odoo does not run them."
                    ),
                )
            }
        }
        Problem::SelectionValueGone {
            model,
            field,
            value,
            how,
            accepted,
        } => {
            // Enough to pick from; longer lists are in core.
            const NAMED: usize = 8;
            let keys = if accepted.len() <= NAMED {
                format!(" It accepts: {}.", accepted.join(", "))
            } else {
                String::new()
            };
            let (tests, use_) = match how {
                KeyUse::Test(inner) => (" in tests", inner.as_ref()),
                how => ("", how),
            };
            let by = match use_ {
                KeyUse::Record(id) if id.is_empty() => {
                    ": Odoo raises ValueError when it loads the file".to_string()
                }
                KeyUse::Record(id) => {
                    format!(", set by record {id}: Odoo raises ValueError when it loads the file")
                }
                KeyUse::Set | KeyUse::Test(_) => {
                    format!(", written in Python code{tests}: Odoo raises ValueError")
                }
                KeyUse::Compared => format!(
                    ", compared in Python code{tests}: no record has it any more, so the test always gives the same answer"
                ),
                KeyUse::View(id, attribute) => format!(
                    ", compared in {attribute} of view {id}: no record has it any more, so the test always gives the same answer"
                ),
            };
            Classified {
                severity: matches!(how, KeyUse::Compared | KeyUse::View(..) | KeyUse::Test(_))
                    .then_some(Severity::Warning),
                ..plain(
                    PtxCode::F208,
                    format!("{model}.{field} '{value}'"),
                    format!(
                        "Selection field {model}.{field} no longer accepts '{value}' in {target}{by}.{keys}"
                    ),
                )
            }
        }
        Problem::ApiGone { api, how } => Classified {
            // What a class sets and Odoo no longer reads is ignored: how much
            // that matters depends on the attribute.
            severity: matches!(how, ApiUse::Test(_) | ApiUse::Define(_))
                .then_some(Severity::Warning),
            ..plain(
                PtxCode::A101,
                api.clone(),
                format!(
                    "{api} does not exist in {target} ({}).{}",
                    api_use(how),
                    api_note(version, api)
                        .map(|note| format!(" {note}"))
                        .unwrap_or_default()
                ),
            )
        },
        Problem::ApiDeprecated { api, how } => plain(
            PtxCode::A102,
            api.clone(),
            format!(
                "{api} is deprecated in {target} ({}): it still works, but core warns that it will go.{}",
                api_use(how),
                api_note(version, api)
                    .map(|note| format!(" {note}"))
                    .unwrap_or_default()
            ),
        ),
        Problem::ConfigKeyGone { key, how, in_tests } => {
            let tests = if *in_tests { " in tests" } else { "" };
            let (severity, message) = match how {
                ConfigRead::Item => (
                    in_tests.then_some(Severity::Warning),
                    format!(
                        "{target} no longer declares the configuration key '{key}': config['{key}']{tests} raises KeyError unless the configuration file sets it."
                    ),
                ),
                ConfigRead::Get => (
                    Some(Severity::Warning),
                    format!(
                        "{target} no longer declares the configuration key '{key}': config.get('{key}'){tests} gives its default unless the configuration file sets it, whatever Odoo is started with."
                    ),
                ),
            };
            Classified {
                severity,
                ..plain(PtxCode::A104, format!("config['{key}']"), message)
            }
        }
        Problem::ConfigKeyKind { change, in_tests } => {
            let ConfigKindChange { key, from, to } = change;
            let tests = if *in_tests { " in tests" } else { "" };
            plain(
                PtxCode::A105,
                format!("config['{key}']"),
                format!(
                    "The configuration key '{key}' holds {to} in {target}, not {from}: code{tests} that reads it as {from} breaks or behaves differently.",
                    from = from.as_str(),
                    to = to.as_str(),
                ),
            )
        }
        Problem::IdsOfGoneModel {
            model,
            field,
            comodel,
            renamed,
        } => {
            let holds = format!(
                "{model}.{field} holds ids of {comodel} records, a model {target} no longer has."
            );
            // Pontix does not read the upgrade scripts, which may map the
            // column.
            let message = match renamed {
                Some(renamed) => format!(
                    "{holds} {to} probably continues it, and an upgrade that renames the table keeps the ids: check that they fit before the field points at {to}, and map them for any other model.",
                    to = renamed.to,
                ),
                None => format!(
                    "{holds} In any other model the same ids stand for other records or none: map them in a migration script, or check that the upgrade did."
                ),
            };
            Classified {
                severity: renamed.is_some().then_some(Severity::Info),
                suggestion: renamed.as_ref().map(|renamed| Suggestion {
                    rename_to: renamed.to.to_string(),
                    confidence: renamed.confidence,
                }),
                ..plain(PtxCode::D905, format!("{model}.{field}"), message)
            }
        }
        Problem::ModelNameChanges { class, from, to } => plain(
            PtxCode::M004,
            class.clone(),
            format!("Class {class} defines model {to} in {target}, not {from}."),
        ),
        Problem::PrecisionGone { name, renamed } => plain(
            PtxCode::D904,
            name.clone(),
            match renamed {
                Some((id, now)) => format!(
                    "Decimal precision '{name}' does not exist in {target}: Odoo rounds with 2 digits instead, without a warning. Record {id}, which has the same id, is named '{now}' there."
                ),
                None => format!(
                    "Decimal precision '{name}' does not exist in {target}: Odoo rounds with 2 digits instead, without a warning."
                ),
            },
        ),
        Problem::SqlConstraintsIgnored { class } => plain(
            PtxCode::M104,
            class.clone(),
            format!(
                "Class {class} sets _sql_constraints, which {target} no longer reads: Odoo logs a warning and sets up none of these constraints. Declare each as models.Constraint."
            ),
        ),
        Problem::ManifestUnreadable => plain(
            PtxCode::M005,
            issue.module.to_string(),
            "The manifest is not one literal expression: Odoo ignores the module.".to_string(),
        ),
        Problem::ManifestFileIgnored => plain(
            PtxCode::M006,
            issue.module.to_string(),
            format!("{target} no longer reads __openerp__.py: the module disappears."),
        ),
        Problem::ImportBroken { import } => plain(
            PtxCode::M007,
            import.clone(),
            format!("Import {import} points to nothing: the module fails to load."),
        ),
        Problem::ImportGone {
            import,
            addon,
            path,
            addon_gone,
            in_tests,
        } => Classified {
            severity: in_tests.then_some(Severity::Warning),
            ..plain(
                PtxCode::M007,
                import.clone(),
                if *addon_gone {
                    format!(
                        "Import of {import} points to nothing in {target}: addon {addon} is not there."
                    )
                } else {
                    format!(
                        "Import of {import} points to nothing in {target}: addon {addon} no longer has {path}."
                    )
                },
            )
        },
        Problem::ImportedNameGone {
            import,
            name,
            in_tests,
        } => Classified {
            severity: in_tests.then_some(Severity::Warning),
            ..plain(
                PtxCode::M007,
                format!("{import} {name}"),
                format!(
                    "{import} no longer has {name} in {target}: importing it fails with an ImportError."
                ),
            )
        },
        Problem::ModelGone {
            model,
            how,
            renamed,
            elsewhere,
        } => Classified {
            suggestion: renamed.as_ref().map(|renamed| Suggestion {
                rename_to: renamed.to.to_string(),
                confidence: renamed.confidence,
            }),
            // Broken tests fail CI, not the database.
            severity: (*how == ModelUse::Test).then_some(Severity::Warning),
            ..plain(
                if renamed.is_some() {
                    PtxCode::M102
                } else {
                    PtxCode::M101
                },
                model.to_string(),
                if elsewhere.is_empty() {
                    format!(
                        "Model {model} does not exist in {target} ({}).{}",
                        model_use(how),
                        model_note(version, model.as_str())
                            .map(|note| format!(" {note}"))
                            .unwrap_or_default()
                    )
                } else {
                    format!(
                        "Model {model} is defined by {} in {target}, which is not installed with this module ({}): add it to depends, or see why it cannot be installed.",
                        either(elsewhere),
                        model_use(how),
                    )
                },
            )
        },
        Problem::ModelNameTaken { model } => plain(
            PtxCode::M103,
            model.to_string(),
            format!("Model {model}, defined by this module, now also exists in {target} core."),
        ),
        Problem::FieldGone {
            model,
            field,
            path,
            how,
            renamed,
        } => Classified {
            suggestion: renamed.as_ref().map(|renamed| Suggestion {
                rename_to: format!("{}.{}", renamed.to.0, renamed.to.1),
                confidence: renamed.confidence,
            }),
            // A key only tested for is never there: that branch goes silent.
            severity: matches!(how, PathUse::Test(_) | PathUse::Code(CodeUse::ValuesRead))
                .then_some(Severity::Warning),
            // A low rename is a hint, not a rename: the field is reported
            // as gone, with the hint attached.
            ..plain(
                if renamed
                    .as_ref()
                    .is_some_and(|renamed| renamed.confidence > Confidence::Low)
                {
                    PtxCode::F202
                } else {
                    PtxCode::F201
                },
                format!("{model}.{field}"),
                format!(
                    "Field {model}.{field} does not exist in {target} (path {path} in {}).",
                    path_use(how)
                ),
            )
        },
        Problem::RedeclaredFieldType {
            model,
            field,
            from,
            to,
        } => plain(
            PtxCode::F203,
            format!("{model}.{field}"),
            format!(
                "Core field {model}.{field}, declared again here, changes type from {from} to {to}."
            ),
        ),
        Problem::FieldNameTaken {
            model,
            field,
            by,
            installed,
            clash,
        } => {
            let new = format!("Module {by} of {target} has a field {model}.{field} of its own");
            let new = if *installed {
                new
            } else {
                format!("{new}, which clashes with this one where both are installed")
            };
            let message = match clash {
                FieldClash::Differs { own, other, column } => {
                    let (harm, fix) = if *column {
                        (
                            format!(
                                " The upgrade first turns the column into {other}, which can change its values or stop the upgrade."
                            ),
                            "Rename the field, and its column before the upgrade: a migration script of this module runs too late.",
                        )
                    } else {
                        (
                            String::new(),
                            "Rename the field, and move its data in a migration script.",
                        )
                    };
                    format!(
                        "{new}: {other}, where this one is {own}. Odoo keeps the one that loads last, so code that expects the other breaks.{harm} {fix}"
                    )
                }
                FieldClash::NotStored => format!(
                    "{new}, which is not stored. Odoo merges the two, so neither is this one any more: its old values are no longer read. Use the new field, or rename this one and move its data in a migration script."
                ),
                FieldClash::Alike => format!(
                    "{new}, of the same type: {by} may now do what this module adds. Check whether you still need the field, or the module."
                ),
            };
            Classified {
                severity: match clash {
                    FieldClash::Differs { column: true, .. } => Some(Severity::Error),
                    FieldClash::Alike => Some(Severity::Info),
                    _ => None,
                },
                ..plain(PtxCode::F207, format!("{model}.{field}"), message)
            }
        }
        Problem::RedeclaredFieldGone { model, field } => plain(
            PtxCode::F205,
            format!("{model}.{field}"),
            format!(
                "Core field {model}.{field}, declared again here, is gone from {target} core: this declaration now makes a field of its own."
            ),
        ),
        Problem::OverriddenMethodGone {
            model,
            method,
            calls_super,
        } => plain(
            if *calls_super {
                PtxCode::P401
            } else {
                PtxCode::P404
            },
            format!("{model}.{method}"),
            if *calls_super {
                format!(
                    "Overridden method {model}.{method} is gone from {target} core: super() fails."
                )
            } else {
                format!(
                    "Overridden method {model}.{method} is gone from {target} core: nothing calls this override any more."
                )
            },
        ),
        Problem::OverriddenMethodParams {
            model,
            method,
            from,
            to,
            passed_gone,
            called_missing,
            body_changed,
        } => {
            let mut message = format!(
                "Overridden method {model}.{method} takes ({}) in {target} core, not ({})",
                to.join(", "),
                from.join(", ")
            );
            if !passed_gone.is_empty() {
                message += &format!(
                    ": super() is passed {} by keyword and raises TypeError",
                    passed_gone.join(", ")
                );
            }
            if !called_missing.is_empty() {
                message += &format!(
                    "{} {target} core calls it with {} by keyword, which the override does not take: TypeError",
                    if passed_gone.is_empty() { ":" } else { ";" },
                    called_missing.join(", ")
                );
            }
            message.push('.');
            match body_changed {
                Some(true) => {
                    message += " The core logic it extends changed too: check its behavior once it is fixed."
                }
                Some(false) => {
                    message += " The core code it replaces changed too: the override may be an outdated copy."
                }
                None => {}
            }
            Classified {
                severity: if passed_gone.is_empty() && called_missing.is_empty() {
                    only_renamed(from, to).then_some(Severity::Info)
                } else {
                    Some(Severity::Error)
                },
                ..plain(PtxCode::P402, format!("{model}.{method}"), message)
            }
        }
        Problem::OverriddenMethodBody {
            model,
            method,
            calls_super,
            renamed_params,
        } => Classified {
            // Core methods that overrides extend change in most releases:
            // measured on 10 OCA repositories, an override calling super()
            // rarely needed a change, so it is only a hint. An override
            // that replaces core logic may be an outdated copy of it.
            severity: calls_super.then_some(Severity::Info),
            ..plain(PtxCode::P403, format!("{model}.{method}"), {
                let renamed = renamed_params
                    .as_ref()
                    .map(|(from, to)| {
                        format!(
                            ", and its parameters are now ({}), not ({})",
                            to.join(", "),
                            from.join(", ")
                        )
                    })
                    .unwrap_or_default();
                if *calls_super {
                    format!(
                        "Core logic this override of {model}.{method} extends changed in {target}{renamed}: check its behavior."
                    )
                } else {
                    format!(
                        "Core code this override of {model}.{method} replaces changed in {target}{renamed}: the override may be an outdated copy."
                    )
                }
            })
        },
        Problem::RecordGone { xmlid, how } => Classified {
            severity: (how.in_tests() || *how == RefKind::ViewGroups).then_some(Severity::Warning),
            ..plain(
                PtxCode::R601,
                xmlid.clone(),
                if *how == RefKind::ViewGroups {
                    format!(
                        "Group {xmlid} does not exist in {target} (groups= in a view): Odoo logs a warning and hides the element from every user."
                    )
                } else {
                    format!(
                        "Record {xmlid} does not exist in {target} ({}).",
                        ref_kind(*how)
                    )
                },
            )
        },
        Problem::FieldParameterGone {
            model,
            field,
            field_type,
            parameter,
        } => plain(
            PtxCode::F206,
            format!("{model}.{field}.{parameter}"),
            format!(
                "Field {model}.{field} is declared with {parameter}=, which {field_type} fields no longer take in {target}: Odoo ignores it, with a warning."
            ),
        ),
        Problem::ViewTargetGone { view, spec, xpath } => plain(
            PtxCode::X301,
            format!("{view} {spec}"),
            format!(
                "{} {spec} finds nothing in view {view} as {target} has it.",
                if *xpath { "XPath" } else { "Locator" }
            ),
        ),
        Problem::ViewAttributeGone {
            view_type,
            element,
            attributes,
        } => plain(
            PtxCode::X305,
            format!("{view_type} {element} {}", attributes.join(" ")),
            match attributes.as_slice() {
                [attribute] => format!(
                    "<{element} {attribute}> is no longer allowed in a {view_type} view by the {target} view schema: Odoo refuses the view and the module does not install."
                ),
                _ => format!(
                    "Attributes {} of <{element}> are no longer allowed in a {view_type} view by the {target} view schema: Odoo refuses the view and the module does not install.",
                    attributes.join(", ")
                ),
            },
        ),
        Problem::QwebDirectiveGone { directive } => plain(
            PtxCode::X306,
            format!("t-{directive}"),
            format!(
                "t-{directive} is no longer a QWeb directive in {target}: Odoo logs it as unknown and renders nothing for it, without an error.{}",
                // 19.0 compiled t-esc and t-raw as t-out (ir_qweb.py,
                // _compile_directive_esc and _compile_directive_raw).
                if matches!(directive.as_str(), "esc" | "raw") {
                    " Use t-out."
                } else {
                    ""
                }
            ),
        ),
        Problem::DemoRecordInData { xmlid } => plain(
            PtxCode::R602,
            xmlid.clone(),
            format!(
                "Data file refers to record {xmlid}, which only demo data creates: installing on a {target} database without demo data fails."
            ),
        ),
        Problem::JsModuleGone {
            specifier,
            in_tests,
        } => Classified {
            severity: in_tests.then_some(Severity::Warning),
            ..plain(
                PtxCode::J101,
                specifier.clone(),
                if *in_tests {
                    format!(
                        "Web client module {specifier} does not exist in {target}: the module's JavaScript tests fail to load."
                    )
                } else {
                    format!(
                        "Web client module {specifier} does not exist in {target}: the module's JavaScript fails to load."
                    )
                },
            )
        },
        Problem::JsExportGone {
            specifier,
            name,
            in_tests,
        } => Classified {
            severity: in_tests.then_some(Severity::Warning),
            ..plain(
                PtxCode::J102,
                format!("{specifier} {name}"),
                format!(
                    "{specifier} no longer exports {name} in {target}: the import{} is undefined.",
                    if *in_tests { " in the tests" } else { "" }
                ),
            )
        },
        Problem::TemplateGone { template } => plain(
            PtxCode::J201,
            template.clone(),
            format!(
                "OWL template {template} does not exist in {target}: the web client cannot build the templates inheriting it."
            ),
        ),
        Problem::TemplateTargetGone {
            template,
            spec,
            xpath,
        } => plain(
            PtxCode::J202,
            format!("{template} {spec}"),
            format!(
                "{} {spec} finds nothing in OWL template {template} as {target} has it: the web client cannot build the inheriting template.",
                if *xpath { "XPath" } else { "Locator" }
            ),
        ),
        Problem::BinaryAsBase64 {
            model,
            field,
            write: true,
        } => plain(
            PtxCode::A106,
            format!("{model}.{field} written"),
            format!(
                "{model}.{field} is a binary field, and {target} refuses the bytes base64.b64encode() returns: writing them raises TypeError. Write the raw content as odoo.tools.binary.BinaryBytes(content), or a base64 string with .decode()."
            ),
        ),
        Problem::BinaryAsBase64 {
            model,
            field,
            write: false,
        } => plain(
            PtxCode::A106,
            format!("{model}.{field} decoded"),
            format!(
                "{model}.{field} is a binary field, and in {target} reading it gives the raw content, not base64: base64.b64decode() then fails or returns wrong data. Use the value's .content bytes."
            ),
        ),
        Problem::OwlDirectiveGone { directive } => plain(
            PtxCode::J203,
            directive.clone(),
            format!(
                "OWL in {target} no longer has the {directive} directive: the template does not compile and the web client fails when it renders it. Use t-out, with the value wrapped in markup() if it is HTML."
            ),
        ),
        Problem::OwlStaticProps { class, members } => plain(
            PtxCode::J302,
            format!("{class} {}", members.join(" ")),
            format!(
                "{class} declares static {}: the {target} web client throws when it creates the component (Owl 3 ignores them). Declare the props with useProps() in the component instead.",
                members.join(" and ")
            ),
        ),
        Problem::PatchedMemberGone {
            class,
            member,
            prototype,
        } => {
            let owner = if *prototype {
                format!("{class}.prototype")
            } else {
                class.clone()
            };
            plain(
                PtxCode::J301,
                format!("{owner}.{member}"),
                format!(
                    "The patch of {owner} overrides {member}, which {class} no longer has in {target}: the patch adds it, and the web client never calls it."
                ),
            )
        }
        Problem::SearchOperator {
            model,
            field,
            method,
        } => plain(
            PtxCode::A103,
            format!("{model}.{field}"),
            format!(
                "{method}, the search method of {model}.{field}, waits for '=', '!=' or '<>' and never for 'in'/'not in': the {target} ORM passes '=' as 'in' and '!=' as 'not in', and retries with the old form only after return NotImplemented, so searching on the field takes another branch or fails."
            ),
        ),
        Problem::SingleCreate { model, param } => plain(
            PtxCode::A107,
            format!("{model}.create"),
            format!(
                "create of {model} uses {param} as one dictionary, but under @api.model {target} always passes it a list of them: creating a record fails or skips this code. Use @api.model_create_multi and loop over the list."
            ),
        ),
        Problem::SingleCreated { model, path } => Classified {
            severity: Some(Severity::Warning),
            ..plain(
                PtxCode::A107,
                format!("{model}.create"),
                format!(
                    "create of {model} reads {path} of what super().create() returns as if it were one record, but under @api.model {target} creates several in one call: making two at once, such as two One2many lines, raises \"Expected singleton\". Use @api.model_create_multi and loop over the records."
                ),
            )
        },
        // One finding per module: the fix is one choice for all its tests.
        // The message, naming the records, is written once they are known.
        Problem::DemoRecord { xmlid } => plain(
            PtxCode::T802,
            issue.module.to_string(),
            demo_message(&BTreeSet::from([xmlid.as_str()]), target),
        ),
        Problem::DataGone {
            model,
            field,
            storage,
            renamed,
            elsewhere,
        } => {
            let subject = match field {
                Some(field) => format!("{model}.{field}"),
                None => model.to_string(),
            };
            let what = match field {
                Some(_) => {
                    let kept = match storage {
                        Storage::Column => " (column)",
                        Storage::RelationTable => " (relation table)",
                        Storage::Attachment => " (attachments)",
                        Storage::NotStored | Storage::Unknown => "",
                    };
                    format!("Stored field {subject}{kept}")
                }
                None => format!("The table of model {subject}"),
            };
            let successor = renamed.as_ref().map(|renamed| match &renamed.to.1 {
                Some(field) => format!("{}.{field}", renamed.to.0),
                None => renamed.to.0.to_string(),
            });
            // A schema change seen in the source, not data seen lost: Pontix
            // does not read the upgrade scripts that may move the data.
            let message = match &successor {
                _ if !elsewhere.is_empty() => format!(
                    "{what} goes away in {target} unless {} is installed, which has it there: otherwise its data is lost unless an upgrade script moves it.",
                    either(elsewhere),
                ),
                Some(successor) => format!(
                    "{what} goes away in {target}; {successor} probably takes its place, and Odoo's upgrade scripts usually move the data: check that they do."
                ),
                None => format!(
                    "{what} goes away in {target}, and Pontix finds nothing that takes its place: its data is lost unless an upgrade script moves it."
                ),
            };
            Classified {
                severity: successor.is_some().then_some(Severity::Info),
                suggestion: renamed.as_ref().zip(successor).map(|(renamed, rename_to)| {
                    Suggestion {
                        rename_to,
                        confidence: renamed.confidence,
                    }
                }),
                ..plain(PtxCode::D901, subject, message)
            }
        }
        Problem::PortLosesData {
            model,
            field,
            loss,
            renamed,
            elsewhere,
            idle_script,
        } => {
            let named = |model: &ModelName, field: &Option<FieldName>| match field {
                Some(field) => format!("{model}.{field}"),
                None => model.to_string(),
            };
            let subject = named(model, field);
            let (code, what, then) = match loss {
                PortLoss::ColumnDropped => (
                    PtxCode::D901,
                    format!("no longer has stored field {subject}"),
                    "Odoo drops the column with its values when it updates the module",
                ),
                PortLoss::LeftBehind => (
                    PtxCode::D901,
                    format!("no longer has stored field {subject}"),
                    "its values stay in the database, where nothing reads them",
                ),
                PortLoss::NotStored => (
                    PtxCode::D901,
                    format!("no longer stores field {subject}"),
                    "its old values stay in the database, where nothing reads them",
                ),
                PortLoss::Model => (
                    PtxCode::D901,
                    format!("no longer has model {subject}"),
                    "its table stays in the database, where nothing reads it",
                ),
                PortLoss::Retyped { from, to } => (
                    PtxCode::D903,
                    format!("changes stored field {subject} from {from} to {to}"),
                    "the old values may not fit, and Odoo does not check them",
                ),
                PortLoss::Repointed {
                    from,
                    to,
                    many,
                    continued,
                } => (
                    PtxCode::D905,
                    format!("points {subject} to {to} instead of {from}"),
                    if *many {
                        "the field starts empty, or its old ids stand for other records"
                    } else if *continued {
                        "it is probably the same model renamed, and the old ids only fit if the upgrade renames its table"
                    } else {
                        "the old ids stand for other records there, or for none, which stops the update"
                    },
                ),
                PortLoss::Keys(keys) => (
                    PtxCode::D902,
                    format!(
                        "no longer accepts {} in selection field {subject}",
                        keys.join(", ")
                    ),
                    "Odoo leaves the old value in the rows that hold it",
                ),
            };
            let unless = if elsewhere.is_empty() {
                String::new()
            } else {
                format!(", unless {} is installed, which has it", either(elsewhere))
            };
            let script = match idle_script {
                Some(path) => format!(
                    "{path} names it, but Odoo does not run that script: it runs pre-*.py, post-*.py and end-*.py, in folders up to the module's version."
                ),
                None => "No migration script of the port names it.".to_string(),
            };
            Classified {
                severity: matches!(
                    loss,
                    PortLoss::Repointed {
                        continued: true,
                        ..
                    }
                )
                .then_some(Severity::Info),
                suggestion: renamed.as_ref().map(|renamed| Suggestion {
                    rename_to: named(&renamed.to.0, &renamed.to.1),
                    confidence: renamed.confidence,
                }),
                ..plain(
                    code,
                    subject,
                    format!("The port {what}: {then}{unless}. {script}"),
                )
            }
        }
        Problem::SelectionKeysGone { model, field, keys } => plain(
            PtxCode::D902,
            format!("{model}.{field}"),
            format!(
                "Selection field {model}.{field} no longer accepts {} in {target}: stored rows may hold them.",
                keys.join(", ")
            ),
        ),
        Problem::StoredTypeChanged {
            model,
            field,
            from,
            to,
        } => plain(
            PtxCode::D903,
            format!("{model}.{field}"),
            format!(
                "Stored field {model}.{field} changes type from {from} to {to}: its values must be converted."
            ),
        ),
    }
}

/// Only the names differ: same count and the same `*`/`**` parameters. A
/// positional call keeps working.
pub(crate) fn only_renamed(from: &[String], to: &[String]) -> bool {
    let stars = |name: &String| name.chars().take_while(|c| *c == '*').count();
    from.len() == to.len() && from.iter().zip(to).all(|(a, b)| stars(a) == stars(b))
}

/// `module a`, or `module a or b`.
fn either(modules: &[ModuleName]) -> String {
    let names: Vec<&str> = modules.iter().map(ModuleName::as_str).collect();
    format!("module {}", names.join(" or "))
}

fn model_use(how: &ModelUse) -> String {
    match how {
        ModelUse::Inherit => "inherited".to_string(),
        ModelUse::Delegate => "delegated to".to_string(),
        ModelUse::Comodel(field) => format!("comodel of field {field}"),
        ModelUse::Record => "model of a record in a data file".to_string(),
        ModelUse::Code => "opened through env in Python code".to_string(),
        ModelUse::Test => "opened through env in tests".to_string(),
        ModelUse::WebClient => "named in an ORM call in web client code".to_string(),
    }
}

fn path_use(how: &PathUse) -> String {
    match how {
        PathUse::Related(field) => format!("related= of field {field}"),
        PathUse::Domain(field) => format!("domain= of field {field}"),
        PathUse::Depends(method) => format!("@api.depends of {method}"),
        PathUse::Onchange(method) => format!("@api.onchange of {method}"),
        PathUse::Constrains(method) => format!("@api.constrains of {method}"),
        PathUse::View(view) => format!("view {view}"),
        PathUse::ViewExpression(view, attribute) => format!("{attribute}= in view {view}"),
        PathUse::Qweb(template, directive) => format!("{directive}= in template {template}"),
        PathUse::RecordValue(record) => format!("a value of record {record}"),
        PathUse::Code(
            how @ (CodeUse::OrmCall | CodeUse::OrmRead | CodeUse::OrmValues | CodeUse::OrmDomain),
        ) => format!("web client code, {}", code_use(*how)),
        PathUse::Code(how) => format!("Python code, {}", code_use(*how)),
        PathUse::Test(how) => format!("tests, {}", code_use(*how)),
    }
}

fn api_use(how: &ApiUse) -> String {
    match how {
        ApiUse::Import => "imported".to_string(),
        ApiUse::Attribute => "used through an imported module".to_string(),
        ApiUse::Decorator => "used as a decorator".to_string(),
        ApiUse::Call(model) => format!("called on {model} records"),
        ApiUse::Read(model) => format!("used on {model} records"),
        ApiUse::OrmCall(model) => {
            format!("called on {model} through the ORM in web client code")
        }
        ApiUse::Button(model) => format!("called by a view button on {model}"),
        ApiUse::Define(model) => format!("defined on {model}; Odoo no longer reads it"),
        ApiUse::Test(inner) => format!("{} in tests", api_use(inner)),
    }
}

fn code_use(how: CodeUse) -> &'static str {
    match how {
        CodeUse::Attribute => "attribute",
        CodeUse::Values => "values written",
        CodeUse::ValuesRead | CodeUse::ValuesItem => "values read",
        CodeUse::KeySet => "selection key written",
        CodeUse::KeyCompared => "selection key compared",
        CodeUse::Domain => "domain",
        CodeUse::FieldString => "field name in a string",
        CodeUse::Call | CodeUse::OrmCall => "method call",
        CodeUse::OrmRead => "field read through the ORM",
        CodeUse::OrmValues => "values written through the ORM",
        CodeUse::OrmDomain => "domain sent through the ORM",
        CodeUse::Base64Bytes => "written as base64 bytes",
        CodeUse::Base64Decoded => "decoded from base64",
        CodeUse::Import => "import",
        CodeUse::JsonRoute => "route type",
        CodeUse::ConfigItem
        | CodeUse::ConfigGet
        | CodeUse::ConfigSet
        | CodeUse::ConfigItemTested
        | CodeUse::ConfigGetTested => "configuration key",
    }
}

/// The message of a T802 finding: how many demo records the tests use, and
/// the first few.
fn demo_message(records: &BTreeSet<&str>, target: &str) -> String {
    // Four names fit as well as three and an ellipsis.
    const NAMED: usize = 3;
    let mut named: Vec<&str> = records.iter().copied().collect();
    if named.len() > NAMED + 1 {
        named.truncate(NAMED);
        named.push("...");
    }
    let records = match records.len() {
        1 => format!("record {}", named.join(", ")),
        count => format!("{count} records ({})", named.join(", ")),
    };
    format!(
        "Tests use {records} that only demo data creates: {target} makes databases without demo data unless run with --with-demo."
    )
}

fn ref_kind(how: RefKind) -> &'static str {
    match how {
        RefKind::Ref => "ref=",
        RefKind::Eval => "ref() in eval",
        RefKind::Groups => "groups=",
        RefKind::ViewGroups => "groups= in a view",
        RefKind::Action => "action",
        RefKind::Parent => "menu parent",
        RefKind::InheritId => "inherited view",
        RefKind::Python => "env.ref() in Python",
        RefKind::Test => "env.ref() in tests",
        RefKind::ReportName => "a report found by report_name in Python",
        RefKind::TestReportName => "a report found by report_name in tests",
        RefKind::ReportRef => "a report rendered by name in Python",
        RefKind::TestReportRef => "a report rendered by name in tests",
    }
}

#[cfg(test)]
mod tests {
    use pontix_core::{Location, ModelName};

    use super::*;
    use crate::Evidence;

    #[test]
    fn names_gone_in_20_say_what_replaces_them() {
        let gone = |model: &str| Issue {
            module: ModuleName::new("custom"),
            at: Location::new(
                "custom/security/ir.model.access.csv",
                std::num::NonZeroU32::MIN,
            ),
            problem: Problem::ModelGone {
                model: ModelName::new(model),
                how: ModelUse::Record,
                renamed: None,
                elsewhere: vec![],
            },
            since: Since::Upgrade,
            evidence: Evidence::default(),
        };
        let message = |model, version| classify(&gone(model), version).message;
        assert!(message("ir.model.access", OdooVersion::V20).contains("security/ir.access.csv"));
        assert!(
            message("ir.rule", OdooVersion::V20).contains("domain holds what was a record rule")
        );
        let registry = Issue {
            problem: Problem::ApiGone {
                api: "odoo.modules.registry.Registry.clear_cache".to_string(),
                how: ApiUse::Attribute,
            },
            ..gone("ir.rule")
        };
        assert!(
            classify(&registry, OdooVersion::V20).message.ends_with(
                "20.0 clears caches with env.transaction.invalidate_ormcache(cache_name)."
            )
        );
        let website = Issue {
            problem: Problem::ApiGone {
                api: "website.get_current_website".to_string(),
                how: ApiUse::Call(ModelName::new("website")),
            },
            ..gone("ir.rule")
        };
        assert!(
            classify(&website, OdooVersion::V20)
                .message
                .contains("self.env.website")
        );
        assert_eq!(
            message("ir.model.access", OdooVersion::V19),
            "Model ir.model.access does not exist in 19.0 (model of a record in a data file)."
        );
    }
}
