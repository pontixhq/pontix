use std::num::NonZeroU32;
use std::path::PathBuf;

use pontix_core::{
    ApiDecorator, CodeRef, CodeRoot, CodeUse, FieldAttrs, FieldDef, FieldPaths, FieldType, Inherit,
    Manifest, MethodDef, ModelBase, ModelDef, OdooVersion, RefKind, Severity, Storage, Written,
};
use pontix_index::{AddonImport, Module};

use super::*;

fn at(file: &str, line: u32) -> Location {
    Location::new(file, NonZeroU32::new(line).expect("lines start at 1"))
}

fn name(value: &str) -> ModelName {
    ModelName::new(value)
}

fn field(
    file: &str,
    field: &str,
    field_type: FieldType,
    comodel: Option<&str>,
    line: u32,
) -> FieldDef {
    FieldDef {
        name: FieldName::new(field),
        field_type,
        comodel: comodel.map(ModelName::new),
        attrs: FieldAttrs::default(),
        params: Vec::new(),
        location: at(file, line),
    }
}

fn related(file: &str, field_name: &str, path: &str, line: u32) -> FieldDef {
    FieldDef {
        attrs: FieldAttrs {
            related: Written::Value(path.to_string()),
            ..FieldAttrs::default()
        },
        ..field(file, field_name, FieldType::Char, None, line)
    }
}

fn method(file: &str, name: &str, params: &[&str], fingerprint: u64, line: u32) -> MethodDef {
    MethodDef {
        name: name.to_string(),
        params: params.iter().map(|p| p.to_string()).collect(),
        calls_super: false,
        super_keywords: Vec::new(),
        keyword_calls: Vec::new(),
        field_paths: Vec::new(),
        code_refs: Vec::new(),
        first_param_compared: Vec::new(),
        signals_unsupported: false,
        single_vals: None,
        created_reads: Vec::new(),
        returns: None,
        values: Vec::new(),
        fingerprint,
        location: at(file, line),
    }
}

fn overriding(file: &str, name: &str, line: u32) -> MethodDef {
    MethodDef {
        calls_super: true,
        ..method(file, name, &[], 1000 + u64::from(line), line)
    }
}

fn model(
    file: &str,
    model: &str,
    inherit: Inherit,
    fields: Vec<FieldDef>,
    methods: Vec<MethodDef>,
) -> ModelDef {
    ModelDef {
        class_name: "Class".to_string(),
        name: (inherit == Inherit::Absent).then(|| ModelName::new(model)),
        inherit,
        inherits: Vec::new(),
        base: ModelBase::Model,
        auto: Written::Absent,
        table_query: false,
        sql_constraints: None,
        attributes: Vec::new(),
        fields,
        methods,
        location: at(file, 1),
    }
}

fn extends(model: &str) -> Inherit {
    Inherit::Single(ModelName::new(model))
}

fn module(name: &str, depends: &[&str], version: Option<&str>, models: Vec<ModelDef>) -> Module {
    Module {
        name: ModuleName::new(name),
        path: PathBuf::from(name),
        manifest_path: PathBuf::from(format!("{name}/__manifest__.py")),
        manifest: Manifest {
            depends: depends.iter().copied().map(ModuleName::new).collect(),
            version: version.map(str::to_string),
            ..Manifest::default()
        },
        python_files: Vec::new(),
        models,
        xmlid_refs: Vec::new(),
        code_refs: Vec::new(),
        precision_refs: Vec::new(),
        test_refs: Vec::new(),
        data: Vec::new(),
        addon_imports: Vec::new(),
    }
}

fn addons(version: OdooVersion, modules: Vec<Module>) -> Addons {
    Addons {
        version,
        modules,
        diagnostics: Vec::new(),
        framework: Default::default(),
    }
}

/// The module being upgraded, the same in both versions.
fn custom() -> Module {
    const FILE: &str = "custom_sale/models.py";
    let mut compute = method(FILE, "_compute_summary", &[], 7, 40);
    compute.field_paths = vec![FieldPaths {
        decorator: ApiDecorator::Depends,
        paths: vec![
            "note".to_string(),
            "partner_id.name".to_string(),
            "ghost".to_string(),
        ],
        location: at(FILE, 39),
    }];
    module(
        "custom_sale",
        &["sale", "sale_legacy"],
        Some("18.0.1.0.0"),
        vec![
            model(
                FILE,
                "sale.order",
                extends("sale.order"),
                vec![
                    field(FILE, "amount", FieldType::Monetary, None, 10),
                    field(FILE, "legacy_state", FieldType::Char, None, 11),
                    related(FILE, "partner_fax", "partner_id.fax", 12),
                    field(
                        FILE,
                        "legacy_id",
                        FieldType::Many2one,
                        Some("sale.legacy"),
                        13,
                    ),
                ],
                vec![
                    overriding(FILE, "action_confirm", 20),
                    overriding(FILE, "_prepare_invoice", 25),
                    overriding(FILE, "_old_hook", 30),
                    compute,
                ],
            ),
            ModelDef {
                location: at(FILE, 50),
                ..model(FILE, "custom.thing", Inherit::Absent, vec![], vec![])
            },
            ModelDef {
                location: at(FILE, 60),
                ..model(FILE, "sale.legacy", extends("sale.legacy"), vec![], vec![])
            },
        ],
    )
}

fn source() -> Addons {
    const FILE: &str = "sale/models.py";
    addons(
        OdooVersion::V18,
        vec![
            module(
                "base",
                &[],
                None,
                vec![model(
                    "base/models.py",
                    "res.partner",
                    Inherit::Absent,
                    vec![
                        field("base/models.py", "name", FieldType::Char, None, 3),
                        field("base/models.py", "fax", FieldType::Char, None, 4),
                    ],
                    vec![],
                )],
            ),
            module(
                "sale",
                &["base"],
                None,
                vec![
                    model(
                        FILE,
                        "sale.order",
                        Inherit::Absent,
                        vec![
                            field(
                                FILE,
                                "partner_id",
                                FieldType::Many2one,
                                Some("res.partner"),
                                5,
                            ),
                            field(FILE, "amount", FieldType::Monetary, None, 6),
                            field(FILE, "note", FieldType::Text, None, 7),
                            field(FILE, "legacy_state", FieldType::Char, None, 8),
                        ],
                        vec![
                            method(FILE, "action_confirm", &[], 1, 20),
                            method(FILE, "_prepare_invoice", &[], 2, 25),
                            method(FILE, "_old_hook", &[], 3, 30),
                        ],
                    ),
                    model(FILE, "sale.legacy", Inherit::Absent, vec![], vec![]),
                ],
            ),
            module("sale_legacy", &["sale"], None, vec![]),
            custom(),
        ],
    )
}

fn target() -> Addons {
    const FILE: &str = "sale/models.py";
    addons(
        OdooVersion::V19,
        vec![
            module(
                "base",
                &[],
                None,
                vec![model(
                    "base/models.py",
                    "res.partner",
                    Inherit::Absent,
                    vec![field("base/models.py", "name", FieldType::Char, None, 3)],
                    vec![],
                )],
            ),
            module(
                "sale",
                &["base"],
                None,
                vec![
                    model(
                        FILE,
                        "sale.order",
                        Inherit::Absent,
                        vec![
                            field(
                                FILE,
                                "partner_id",
                                FieldType::Many2one,
                                Some("res.partner"),
                                5,
                            ),
                            field(FILE, "amount", FieldType::Float, None, 6),
                        ],
                        vec![
                            method(FILE, "action_confirm", &["force"], 1, 20),
                            method(FILE, "_prepare_invoice", &[], 99, 25),
                        ],
                    ),
                    model(FILE, "custom.thing", Inherit::Absent, vec![], vec![]),
                ],
            ),
            custom(),
        ],
    )
}

fn scanned() -> Scan {
    scan(&source(), &target(), &[ModuleName::new("custom_sale")], &[])
}

/// What a scan finds in the custom code itself: not its manifest version,
/// and not what core does to data.
fn in_code(issues: Vec<Issue>) -> Vec<Issue> {
    issues
        .into_iter()
        .filter(|issue| issue.module.as_str().starts_with("custom"))
        .filter(|issue| !matches!(issue.problem, Problem::ManifestVersion { .. }))
        .collect()
}

#[test]
fn overrides_reach_base_and_the_core_models_a_new_model_inherits() {
    const FILE: &str = "sale/models.py";
    let (_old, old) = framework_of(&[
        ("odoo/__init__.py", ""),
        (
            "odoo/models.py",
            "class BaseModel:\n    def init(self): pass\n",
        ),
    ]);
    let (_new, new) = framework_of(&[
        ("odoo/__init__.py", ""),
        (
            "odoo/orm/models.py",
            "class BaseModel:\n    def init(self): pass\n",
        ),
    ]);
    let (mut before, mut after) = (source(), target());
    before.framework = old;
    after.framework = new;
    // 18.0: sale.order has `_moved` and `init`; 19.0 moves `_moved` to
    // `base` and leaves `init` to BaseModel.
    before.modules[1].models[0].methods.extend([
        method(FILE, "_moved", &[], 41, 41),
        method(FILE, "init", &[], 42, 42),
    ]);
    after.modules[0].models.push(model(
        "base/models.py",
        "base",
        Inherit::Absent,
        vec![],
        vec![method("base/models.py", "_moved", &[], 41, 5)],
    ));
    for addons in [&mut before, &mut after] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.models[0].methods.extend([
            overriding("custom_sale/models.py", "_moved", 70),
            overriding("custom_sale/models.py", "init", 71),
        ]);
        // `_name` of its own built on sale.order.
        custom.models.push(ModelDef {
            name: Some(name("custom.copy")),
            ..model(
                "custom_sale/models.py",
                "sale.order",
                extends("sale.order"),
                vec![],
                vec![
                    overriding("custom_sale/models.py", "_old_hook", 80),
                    overriding("custom_sale/models.py", "_prepare_invoice", 81),
                ],
            )
        });
    }
    let scan = scan(&before, &after, &[ModuleName::new("custom_sale")], &[]);
    let found: Vec<(u32, &Problem)> = scan
        .issues
        .iter()
        .filter(|issue| issue.at.line.get() >= 70)
        .filter(|issue| {
            matches!(
                issue.problem,
                Problem::OverriddenMethodGone { .. }
                    | Problem::OverriddenMethodParams { .. }
                    | Problem::OverriddenMethodBody { .. }
            )
        })
        .map(|issue| (issue.at.line.get(), &issue.problem))
        .collect();
    // `_moved` and `init` still reach a definition, `_moved` one that
    // another module now gives; the copy's `_prepare_invoice` changed logic
    // is not said for a model of its own.
    assert_eq!(
        found,
        [
            (
                70,
                &Problem::OverriddenMethodBody {
                    model: name("sale.order"),
                    method: "_moved".to_string(),
                    calls_super: true,
                    renamed_params: None,
                }
            ),
            (
                80,
                &Problem::OverriddenMethodGone {
                    model: name("sale.order"),
                    method: "_old_hook".to_string(),
                    calls_super: true,
                }
            ),
        ]
    );
}

#[test]
fn finds_each_kind_of_breakage_with_its_evidence() {
    let found: Vec<(u32, Problem, Since)> = in_code(scanned().issues)
        .into_iter()
        .map(|issue| (issue.at.line.get(), issue.problem, issue.since))
        .collect();
    let gone = |field: &str, path: &str, how: PathUse, model: &str| Problem::FieldGone {
        model: name(model),
        field: FieldName::new(field),
        path: path.to_string(),
        how,
        renamed: None,
    };
    let depends = || PathUse::Depends("_compute_summary".to_string());
    assert_eq!(
        found,
        [
            (
                1,
                Problem::DependencyGone {
                    dependency: ModuleName::new("sale_legacy"),
                    renamed: None,
                    missing: vec![],
                },
                Since::Upgrade,
            ),
            (
                10,
                Problem::RedeclaredFieldType {
                    model: name("sale.order"),
                    field: FieldName::new("amount"),
                    from: FieldType::Monetary,
                    to: FieldType::Float,
                },
                Since::Upgrade,
            ),
            (
                11,
                Problem::RedeclaredFieldGone {
                    model: name("sale.order"),
                    field: FieldName::new("legacy_state"),
                },
                Since::Upgrade,
            ),
            (
                12,
                gone(
                    "fax",
                    "partner_id.fax",
                    PathUse::Related(FieldName::new("partner_fax")),
                    "res.partner"
                ),
                Since::Upgrade,
            ),
            (
                13,
                Problem::ModelGone {
                    model: name("sale.legacy"),
                    how: ModelUse::Comodel(FieldName::new("legacy_id")),
                    renamed: None,
                    elsewhere: vec![],
                },
                Since::Upgrade,
            ),
            (
                13,
                Problem::IdsOfGoneModel {
                    model: name("sale.order"),
                    field: FieldName::new("legacy_id"),
                    comodel: name("sale.legacy"),
                    renamed: None,
                },
                Since::Upgrade,
            ),
            (
                20,
                Problem::OverriddenMethodParams {
                    model: name("sale.order"),
                    method: "action_confirm".to_string(),
                    from: vec![],
                    to: vec!["force".to_string()],
                    passed_gone: vec![],
                    called_missing: vec![],
                    body_changed: None,
                },
                Since::Upgrade,
            ),
            (
                25,
                Problem::OverriddenMethodBody {
                    model: name("sale.order"),
                    method: "_prepare_invoice".to_string(),
                    calls_super: true,
                    renamed_params: None,
                },
                Since::Upgrade,
            ),
            (
                30,
                Problem::OverriddenMethodGone {
                    model: name("sale.order"),
                    method: "_old_hook".to_string(),
                    calls_super: true,
                },
                Since::Upgrade,
            ),
            (
                39,
                gone("note", "note", depends(), "sale.order"),
                Since::Upgrade
            ),
            // Missing in both versions: not the upgrade's doing.
            (
                39,
                gone("ghost", "ghost", depends(), "sale.order"),
                Since::Before
            ),
            (
                50,
                Problem::ModelNameTaken {
                    model: name("custom.thing"),
                },
                Since::Upgrade,
            ),
            (
                60,
                Problem::ModelGone {
                    model: name("sale.legacy"),
                    how: ModelUse::Inherit,
                    renamed: None,
                    elsewhere: vec![],
                },
                Since::Upgrade,
            ),
        ]
    );
}

#[test]
fn evidence_points_at_core_in_each_version() {
    let issues = scanned().issues;
    let evidence = |line: u32| {
        issues
            .iter()
            .find(|issue| issue.at.line.get() == line)
            .map(|issue| issue.evidence.clone())
            .expect("an issue on that line")
    };
    assert_eq!(
        evidence(12),
        Evidence {
            before: Some(at("base/models.py", 4)),
            after: None,
            rule: None,
        }
    );
    assert_eq!(
        evidence(20),
        Evidence {
            before: Some(at("sale/models.py", 20)),
            after: Some(at("sale/models.py", 20)),
            rule: None,
        }
    );
    assert_eq!(
        evidence(1),
        Evidence {
            before: Some(at("sale_legacy/__manifest__.py", 1)),
            after: None,
            rule: None,
        }
    );
}

#[test]
fn an_unchanged_core_gives_no_issues() {
    let mut target = source();
    target.version = OdooVersion::V19;
    let issues: Vec<Issue> =
        in_code(scan(&source(), &target, &[ModuleName::new("custom_sale")], &[]).issues)
            .into_iter()
            .filter(|issue| issue.since == Since::Upgrade)
            .collect();
    assert_eq!(issues, []);
}

#[test]
fn a_class_that_names_another_model_in_the_target_is_reported() {
    let class = ModelDef {
        class_name: "SaleOrderCustom".to_string(),
        inherit: Inherit::List(vec![name("sale.order")]),
        ..model(
            "custom/models.py",
            "sale.order",
            extends("sale.order"),
            vec![],
            vec![],
        )
    };
    let mut source = source();
    let mut target = target();
    for addons in [&mut source, &mut target] {
        addons
            .modules
            .push(module("custom_list", &["sale"], None, vec![class.clone()]));
    }
    let problems: Vec<Problem> =
        in_code(scan(&source, &target, &[ModuleName::new("custom_list")], &[]).issues)
            .into_iter()
            .map(|issue| issue.problem)
            .collect();
    assert_eq!(
        problems,
        // In 18 a one-item `_inherit` list names the model; in 19 only a
        // string does, and the class name gives the name instead.
        [Problem::ModelNameChanges {
            class: "SaleOrderCustom".to_string(),
            from: name("sale.order"),
            to: name("sale.order.custom"),
        }]
    );
}

#[test]
fn imports_of_other_addons_that_find_nothing_in_the_target_are_reported() {
    let dirs = tempfile::tempdir().expect("a temporary directory");
    let root = dirs.path();
    for dir in [
        "18/sale/models",
        "18/sale/tests",
        "18/sale_legacy/tests",
        "19/sale/models",
        "19/sale/tests",
    ] {
        std::fs::create_dir_all(root.join(dir)).expect("a directory");
    }
    for (file, text) in [
        ("18/sale/models/sale_order.py", ""),
        (
            "18/sale/tests/common.py",
            "class TestCommon:\n    pass\nHELPER = 1\n",
        ),
        ("19/sale/tests/common.py", "class TestCommon:\n    pass\n"),
    ] {
        std::fs::write(root.join(file), text).expect("a file");
    }
    let place = |addons: &mut Addons, version: &str| {
        for module in &mut addons.modules {
            module.path = root.join(version).join(module.name.as_str());
        }
    };
    let import = |addon: &str, path: &[&str], in_tests: bool, line: u32| AddonImport {
        addon: ModuleName::new(addon),
        path: path.iter().map(|part| part.to_string()).collect(),
        names: Vec::new(),
        in_tests,
        statement: String::new(),
        location: at("custom_sale/models.py", line),
    };
    let mut source = source();
    let mut target = target();
    place(&mut source, "18");
    place(&mut target, "19");
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.addon_imports = vec![
            // A file gone from an addon still there.
            import("sale", &["models", "sale_order"], false, 1),
            // Still there, but one of the names it gave is gone.
            AddonImport {
                names: vec!["TestCommon".to_string(), "HELPER".to_string()],
                ..import("sale", &["tests", "common"], true, 2)
            },
            // A module of the package, still there.
            AddonImport {
                names: vec!["common".to_string()],
                ..import("sale", &["tests"], true, 6)
            },
            import("sale", &[], false, 3),
            // The whole addon gone, from tests.
            import("sale_legacy", &["tests"], true, 4),
            // Broken before too: not the upgrade's doing.
            import("nowhere", &[], false, 5),
        ];
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let found: Vec<(u32, Problem)> = scan
        .issues
        .iter()
        .filter(|issue| {
            matches!(
                issue.problem,
                Problem::ImportGone { .. } | Problem::ImportedNameGone { .. }
            )
        })
        .map(|issue| (issue.at.line.get(), issue.problem.clone()))
        .collect();
    assert_eq!(
        found,
        [
            (
                1,
                Problem::ImportGone {
                    import: "odoo.addons.sale.models.sale_order".to_string(),
                    addon: ModuleName::new("sale"),
                    path: "models.sale_order".to_string(),
                    addon_gone: false,
                    in_tests: false,
                }
            ),
            (
                2,
                Problem::ImportedNameGone {
                    import: "odoo.addons.sale.tests.common".to_string(),
                    name: "HELPER".to_string(),
                    in_tests: true,
                }
            ),
            (
                4,
                Problem::ImportGone {
                    import: "odoo.addons.sale_legacy.tests".to_string(),
                    addon: ModuleName::new("sale_legacy"),
                    path: "tests".to_string(),
                    addon_gone: true,
                    in_tests: true,
                }
            ),
        ]
    );
    let report = report(&scan);
    let severities: Vec<(&str, pontix_core::Severity)> = report
        .findings
        .iter()
        .filter(|finding| finding.code == pontix_core::PtxCode::M007)
        .map(|finding| (finding.subject.as_str(), finding.severity))
        .collect();
    assert_eq!(
        severities,
        [
            (
                "odoo.addons.sale.models.sale_order",
                pontix_core::Severity::Error
            ),
            (
                "odoo.addons.sale.tests.common HELPER",
                pontix_core::Severity::Warning
            ),
            (
                "odoo.addons.sale_legacy.tests",
                pontix_core::Severity::Warning
            ),
        ]
    );
    let gone = report
        .findings
        .iter()
        .find(|finding| finding.subject == "odoo.addons.sale.tests.common HELPER")
        .expect("the name gone");
    assert_eq!(
        gone.message,
        "odoo.addons.sale.tests.common no longer has HELPER in 19.0: importing it fails with an ImportError."
    );
}

#[test]
fn sql_constraints_the_target_no_longer_reads_are_reported() {
    let class = ModelDef {
        sql_constraints: Some(at("custom/models.py", 4)),
        ..model(
            "custom/models.py",
            "custom.thing",
            Inherit::Absent,
            vec![],
            vec![],
        )
    };
    let mut source = source();
    let mut target = target();
    for addons in [&mut source, &mut target] {
        addons
            .modules
            .push(module("custom_thing", &["base"], None, vec![class.clone()]));
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_thing")], &[]);
    let found: Vec<(u32, Problem)> = in_code(scan.issues.clone())
        .into_iter()
        .map(|issue| (issue.at.line.get(), issue.problem))
        .collect();
    assert_eq!(
        found,
        [(
            4,
            Problem::SqlConstraintsIgnored {
                class: "Class".to_string(),
            }
        )]
    );
    let finding = report(&scan)
        .findings
        .into_iter()
        .find(|finding| finding.code == pontix_core::PtxCode::M104)
        .expect("an M104 finding");
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(finding.category, pontix_core::Category::DataRisk);
}

fn data(
    file: &str,
    records: Vec<pontix_core::Record>,
    refs: Vec<pontix_core::XmlRef>,
) -> (PathBuf, pontix_core::DataFile) {
    (
        PathBuf::from(file),
        pontix_core::DataFile {
            records,
            models: Vec::new(),
            refs,
            xmlids: Vec::new(),
            reports: Vec::new(),
            precisions: Vec::new(),
            server_code: Vec::new(),
            keys: Vec::new(),
        },
    )
}

fn view(
    file: &str,
    id: &str,
    model: Option<&str>,
    inherit: Option<&str>,
    fields: &[(&str, u32)],
    line: u32,
) -> pontix_core::Record {
    pontix_core::Record {
        id: Some(id.to_string()),
        model: name("ir.ui.view"),
        fields: Vec::new(),
        view: Some(Box::new(pontix_core::View {
            model: model.map(ModelName::new),
            inherit_id: inherit.map(str::to_string),
            fields: fields
                .iter()
                .map(|(field, at_line)| pontix_core::ArchField {
                    name: FieldName::new(*field),
                    within: Vec::new(),
                    locator: false,
                    attribute: None,
                    compared: None,
                    location: at(file, *at_line),
                })
                .collect(),
            ..pontix_core::View::default()
        })),
        location: at(file, line),
    }
}

fn reference(file: &str, xmlid: &str, kind: RefKind, line: u32) -> pontix_core::XmlRef {
    pontix_core::XmlRef {
        xmlid: xmlid.to_string(),
        kind,
        location: at(file, line),
    }
}

#[test]
fn checks_views_records_and_external_ids_in_data_files() {
    const CORE: &str = "sale/views/sale.xml";
    const MINE: &str = "custom_sale/views/sale.xml";
    let mut source = source();
    let mut target = target();
    let core_view = || {
        view(
            CORE,
            "view_order_form",
            Some("sale.order"),
            None,
            &[("note", 5)],
            3,
        )
    };
    let old_action = pontix_core::Record {
        id: Some("action_old".to_string()),
        model: name("ir.actions.act_window"),
        fields: Vec::new(),
        view: None,
        location: at(CORE, 20),
    };
    let records = || {
        [
            model(
                "base/models.py",
                "ir.ui.view",
                Inherit::Absent,
                vec![],
                vec![],
            ),
            model(
                "base/models.py",
                "ir.actions.act_window",
                Inherit::Absent,
                vec![],
                vec![],
            ),
        ]
    };
    source.modules[0].models.extend(records());
    target.modules[0].models.extend(records());
    source.modules[1].data = vec![data(CORE, vec![core_view(), old_action], vec![])];
    target.modules[1].data = vec![data(CORE, vec![core_view()], vec![])];
    let mut mine = data(
        MINE,
        vec![
            view(
                MINE,
                "view_order_form_custom",
                None,
                Some("sale.view_order_form"),
                &[("partner_id", 6), ("note", 7)],
                2,
            ),
            pontix_core::Record {
                id: Some("legacy_demo".to_string()),
                model: name("sale.legacy"),
                fields: Vec::new(),
                view: None,
                location: at(MINE, 10),
            },
        ],
        vec![
            reference(MINE, "sale.view_order_form", RefKind::InheritId, 4),
            reference(MINE, "sale.action_old", RefKind::Action, 12),
            reference(MINE, "sale.model_sale_order", RefKind::Ref, 13),
            reference(MINE, "view_order_form_custom", RefKind::Ref, 14),
        ],
    );
    // Locators: `qty` was never on sale.order, so Odoo matched it in an
    // embedded view of another model; `note` was, and is gone.
    let locators = &mut mine.1.records[0].view.as_mut().expect("a view").fields;
    for (field, line) in [("qty", 8), ("note", 9)] {
        locators.push(pontix_core::ArchField {
            name: FieldName::new(field),
            within: Vec::new(),
            locator: true,
            attribute: None,
            compared: None,
            location: at(MINE, line),
        });
    }
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.data = vec![mine.clone()];
        custom.xmlid_refs = vec![reference(
            "custom_sale/models.py",
            "sale.action_old",
            RefKind::Python,
            70,
        )];
    }
    let found: Vec<(String, u32, Problem)> =
        scan(&source, &target, &[ModuleName::new("custom_sale")], &[])
            .issues
            .into_iter()
            .filter(|issue| {
                issue.at.file.extension().is_some_and(|ext| ext == "xml")
                    || issue.at.line.get() == 70
            })
            .map(|issue| {
                (
                    issue.at.file.display().to_string(),
                    issue.at.line.get(),
                    issue.problem,
                )
            })
            .collect();
    let gone = |file: &str, line| {
        (
            file.to_string(),
            line,
            Problem::RecordGone {
                xmlid: "sale.action_old".to_string(),
                how: if line == 70 {
                    RefKind::Python
                } else {
                    RefKind::Action
                },
            },
        )
    };
    assert_eq!(
        found,
        [
            gone("custom_sale/models.py", 70),
            (
                MINE.to_string(),
                7,
                Problem::FieldGone {
                    model: name("sale.order"),
                    field: FieldName::new("note"),
                    path: "note".to_string(),
                    how: PathUse::View("custom_sale.view_order_form_custom".to_string()),
                    renamed: None,
                },
            ),
            (
                MINE.to_string(),
                9,
                Problem::FieldGone {
                    model: name("sale.order"),
                    field: FieldName::new("note"),
                    path: "note".to_string(),
                    how: PathUse::View("custom_sale.view_order_form_custom".to_string()),
                    renamed: None,
                },
            ),
            (
                MINE.to_string(),
                10,
                Problem::ModelGone {
                    model: name("sale.legacy"),
                    how: ModelUse::Record,
                    renamed: None,
                    elsewhere: vec![],
                },
            ),
            gone(MINE, 12),
        ]
    );
}

#[test]
fn reports_manifest_versions_and_what_core_does_to_data() {
    let issues = scanned().issues;
    let manifest: Vec<&Problem> = issues
        .iter()
        .filter(|issue| issue.module.as_str() == "custom_sale" && issue.at.line.get() == 1)
        .map(|issue| &issue.problem)
        .collect();
    assert!(manifest.contains(&&Problem::ManifestVersion {
        written: "18.0.1.0.0".to_string()
    }));
    let data: Vec<(&str, &Problem)> = issues
        .iter()
        .filter(|issue| !issue.module.as_str().starts_with("custom"))
        .map(|issue| (issue.module.as_str(), &issue.problem))
        .collect();
    let gone = |model: &str, field: Option<&str>| Problem::DataGone {
        model: name(model),
        field: field.map(FieldName::new),
        storage: Storage::Column,
        renamed: None,
        elsewhere: vec![],
    };
    assert_eq!(
        data,
        [
            ("base", &gone("res.partner", Some("fax"))),
            ("sale", &gone("sale.legacy", None)),
            (
                "sale",
                &Problem::StoredTypeChanged {
                    model: name("sale.order"),
                    field: FieldName::new("amount"),
                    from: FieldType::Monetary,
                    to: FieldType::Float,
                }
            ),
            ("sale", &gone("sale.order", Some("note"))),
            ("sale", &gone("sale.order", Some("legacy_state"))),
        ]
    );
}

#[test]
fn findings_group_issues_with_a_code_severity_and_basis() {
    use pontix_core::{Basis, PtxCode, Severity};

    let report = report(&scanned());
    assert_eq!(report.not_covered, NOT_COVERED);
    let mine: Vec<(PtxCode, Severity, &str, usize)> = report
        .findings
        .iter()
        .filter(|finding| finding.module.as_str() == "custom_sale")
        .map(|finding| {
            (
                finding.code,
                finding.severity,
                finding.subject.as_str(),
                finding.locations.len(),
            )
        })
        .collect();
    assert_eq!(
        mine,
        [
            (PtxCode::M001, Severity::Error, "sale_legacy", 1),
            (PtxCode::M002, Severity::Error, "custom_sale", 1),
            // Used twice: as a comodel and as an inherited model.
            (PtxCode::M101, Severity::Error, "sale.legacy", 2),
            (PtxCode::M103, Severity::Error, "custom.thing", 1),
            (PtxCode::F201, Severity::Error, "res.partner.fax", 1),
            (PtxCode::F201, Severity::Error, "sale.order.note", 1),
            (PtxCode::F203, Severity::Error, "sale.order.amount", 1),
            (PtxCode::P401, Severity::Error, "sale.order._old_hook", 1),
            (
                PtxCode::F205,
                Severity::Warning,
                "sale.order.legacy_state",
                1
            ),
            (
                PtxCode::P402,
                Severity::Warning,
                "sale.order.action_confirm",
                1
            ),
            (PtxCode::D905, Severity::Warning, "sale.order.legacy_id", 1),
            (PtxCode::F201, Severity::Info, "sale.order.ghost", 1),
            // An override calling super() is only a hint.
            (
                PtxCode::P403,
                Severity::Info,
                "sale.order._prepare_invoice",
                1
            ),
        ]
    );
    let manifest = report
        .findings
        .iter()
        .find(|finding| finding.code == PtxCode::M002)
        .expect("the manifest finding");
    assert!(matches!(manifest.basis, Basis::Rule(_)));
    let ghost = report
        .findings
        .iter()
        .find(|finding| finding.subject == "sale.order.ghost")
        .expect("the finding broken before the upgrade");
    assert_eq!(ghost.basis, Basis::NotInCore);
    let data = report
        .findings
        .iter()
        .find(|finding| finding.code == PtxCode::D901 && finding.subject == "sale.order.note")
        .expect("the data finding");
    assert_eq!(data.module.as_str(), "sale");
    assert!(matches!(&data.basis, Basis::Core(core) if core.after().is_none()));
    // A column dropped with nothing found in its place: worth a look, not
    // proof of lost data.
    assert_eq!(data.severity, pontix_core::Severity::Warning);
    assert!(data.message.contains("finds nothing that takes its place"));
}

#[test]
fn only_renamed_parameters_are_info() {
    use pontix_core::{PtxCode, Severity};

    let mut target = target();
    let sale = &mut target.modules[1].models[0];
    sale.methods[0].params = vec!["force".to_string()];
    let mut source = source();
    source.modules[1].models[0].methods[0].params = vec!["forced".to_string()];
    let report = report(&scan(
        &source,
        &target,
        &[ModuleName::new("custom_sale")],
        &[],
    ));
    let params = report
        .findings
        .iter()
        .find(|finding| finding.code == PtxCode::P402)
        .expect("the parameters finding");
    assert_eq!(params.severity, Severity::Info);
    assert_eq!(params.category, pontix_core::Category::Behavior);
}

fn code_ref(root: CodeRoot, path: &[&str], how: CodeUse, line: u32) -> CodeRef {
    CodeRef {
        root,
        path: path.iter().map(|segment| segment.to_string()).collect(),
        how,
        location: at("custom_sale/code.py", line),
        written_from: 0,
    }
}

/// Adds the same Python code to the module being upgraded in `addons`.
fn with_code(mut addons: Addons) -> Addons {
    let custom = addons
        .modules
        .iter_mut()
        .find(|module| module.name.as_str() == "custom_sale")
        .expect("the custom module");
    let sale_order = &mut custom.models[0];
    sale_order.methods[0].code_refs = vec![
        code_ref(
            CodeRoot::Own,
            &["partner_id", "fax"],
            CodeUse::Attribute,
            70,
        ),
        // Not a field before either: a Python attribute Pontix cannot see.
        code_ref(CodeRoot::Own, &["helper", "fax"], CodeUse::Attribute, 71),
        // The module's own field is there as long as its class applies.
        code_ref(CodeRoot::Own, &["legacy_id"], CodeUse::Attribute, 72),
    ];
    custom.code_refs = vec![
        code_ref(
            CodeRoot::Model(name("sale.legacy")),
            &[],
            CodeUse::Attribute,
            80,
        ),
        // A model that never existed is most likely an optional module.
        code_ref(
            CodeRoot::Model(name("never.there")),
            &[],
            CodeUse::Attribute,
            81,
        ),
        code_ref(
            CodeRoot::Model(name("sale.order")),
            &["note"],
            CodeUse::Domain,
            82,
        ),
    ];
    custom.test_refs = vec![code_ref(
        CodeRoot::Model(name("sale.order")),
        &["partner_id", "fax"],
        CodeUse::Values,
        90,
    )];
    addons
}

#[test]
fn code_and_tests_report_only_what_existed_before() {
    let scan = scan(
        &with_code(source()),
        &with_code(target()),
        &[ModuleName::new("custom_sale")],
        &[],
    );
    let found: Vec<(u32, Problem)> = in_code(scan.issues.clone())
        .into_iter()
        .filter(|issue| issue.at.file.ends_with("code.py"))
        .map(|issue| (issue.at.line.get(), issue.problem))
        .collect();
    let gone = |field: &str, path: &str, how: PathUse, model: &str| Problem::FieldGone {
        model: name(model),
        field: FieldName::new(field),
        path: path.to_string(),
        how,
        renamed: None,
    };
    assert_eq!(
        found,
        [
            (
                70,
                gone(
                    "fax",
                    "partner_id.fax",
                    PathUse::Code(CodeUse::Attribute),
                    "res.partner"
                )
            ),
            (
                80,
                Problem::ModelGone {
                    model: name("sale.legacy"),
                    how: ModelUse::Code,
                    renamed: None,
                    elsewhere: vec![],
                }
            ),
            (
                82,
                gone("note", "note", PathUse::Code(CodeUse::Domain), "sale.order")
            ),
            (
                90,
                gone(
                    "fax",
                    "partner_id.fax",
                    PathUse::Test(CodeUse::Values),
                    "res.partner"
                )
            ),
        ]
    );
    let severities: Vec<(String, Severity)> = report(&scan)
        .findings
        .into_iter()
        .filter(|finding| {
            finding
                .locations
                .iter()
                .any(|at| at.file.ends_with("code.py"))
        })
        .map(|finding| (finding.message, finding.severity))
        .collect();
    assert!(severities.contains(&(
        "Field res.partner.fax does not exist in 19.0 (path partner_id.fax in tests, values written)."
            .to_string(),
        Severity::Warning
    )));
    assert!(severities.contains(&(
        "Field res.partner.fax does not exist in 19.0 (path partner_id.fax in Python code, attribute)."
            .to_string(),
        Severity::Error
    )));
}

/// A framework tree of `files`, read as [`pontix_index::framework`] does.
fn framework_of(files: &[(&str, &str)]) -> (tempfile::TempDir, pontix_index::Framework) {
    let dir = tempfile::tempdir().expect("a temporary directory");
    for (relative, content) in files {
        let path = dir.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
        std::fs::write(path, content).expect("a file");
    }
    let framework = pontix_index::framework(dir.path());
    (dir, framework)
}

#[test]
fn framework_names_and_model_methods_report_what_changed() {
    let (_old, old) = framework_of(&[
        ("odoo/__init__.py", ""),
        (
            "odoo/fields.py",
            "def first(records):\n    return records[:1]\n",
        ),
        (
            "odoo/tools/__init__.py",
            "class ormcache_context:\n    pass\n",
        ),
        (
            "odoo/models.py",
            "class BaseModel:\n    def read_group(self): pass\n    def _where_calc(self): pass\n    def search(self): pass\n    _cr = property(lambda self: self.env.cr)\n",
        ),
    ]);
    let (_new, new) = framework_of(&[
        (
            "odoo/fields/__init__.py",
            "from odoo.orm.domains import Domain\n",
        ),
        ("odoo/orm/domains.py", "class Domain: pass\n"),
        (
            "odoo/tools/__init__.py",
            "import warnings\nclass ormcache_context:\n    def __init__(self):\n        warnings.warn('x', DeprecationWarning)\n",
        ),
        (
            "odoo/orm/models.py",
            "class BaseModel:\n    def read_group(self):\n        \"\"\"Deprecated - use _read_group\"\"\"\n    def search(self): pass\n    @property\n    @api.deprecated('use self.env.cr')\n    def _cr(self):\n        return self.env.cr\n",
        ),
    ]);
    let code = |mut addons: Addons, framework: pontix_index::Framework| {
        addons.framework = framework;
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.models[0].methods[0].code_refs = vec![
            code_ref(CodeRoot::Own, &["read_group"], CodeUse::Call, 70),
            code_ref(
                CodeRoot::Own,
                &["partner_id", "_where_calc"],
                CodeUse::Call,
                71,
            ),
            code_ref(CodeRoot::Own, &["search"], CodeUse::Call, 72),
            // Neither a model method nor a BaseModel one before.
            code_ref(CodeRoot::Own, &["helper"], CodeUse::Call, 73),
            // res.partner overrode it before; in the target calls reach BaseModel's.
            code_ref(
                CodeRoot::Own,
                &["partner_id", "read_group"],
                CodeUse::Call,
                74,
            ),
            // Read, not called: `self._cr.execute(...)`.
            code_ref(CodeRoot::Own, &["_cr", "execute"], CodeUse::Call, 75),
            // `note` comes from a name bound earlier, reported there.
            CodeRef {
                written_from: 1,
                ..code_ref(CodeRoot::Own, &["note", "name"], CodeUse::Attribute, 76)
            },
        ];
        custom.code_refs = vec![
            code_ref(
                CodeRoot::Framework("odoo.tools.ormcache_context".to_string()),
                &[],
                CodeUse::Import,
                80,
            ),
            code_ref(
                CodeRoot::Framework("odoo.fields.first".to_string()),
                &[],
                CodeUse::Attribute,
                81,
            ),
        ];
        custom.test_refs = vec![code_ref(
            CodeRoot::Framework("odoo.fields.first".to_string()),
            &[],
            CodeUse::Import,
            90,
        )];
        addons
    };
    let mut before = code(source(), old);
    before.modules[0].models[0]
        .methods
        .push(method("base/models.py", "read_group", &[], 9, 9));
    let scan = scan(
        &before,
        &code(target(), new),
        &[ModuleName::new("custom_sale")],
        &[],
    );
    let found: Vec<(u32, Problem)> = in_code(scan.issues.clone())
        .into_iter()
        .filter(|issue| issue.at.file.ends_with("code.py"))
        .map(|issue| (issue.at.line.get(), issue.problem))
        .collect();
    let api = |name: &str| name.to_string();
    assert_eq!(
        found,
        [
            (
                70,
                Problem::ApiDeprecated {
                    api: api("BaseModel.read_group"),
                    how: ApiUse::Call(name("sale.order")),
                }
            ),
            (
                71,
                Problem::ApiGone {
                    api: api("BaseModel._where_calc"),
                    how: ApiUse::Call(name("res.partner")),
                }
            ),
            (
                74,
                Problem::ApiDeprecated {
                    api: api("BaseModel.read_group"),
                    how: ApiUse::Call(name("res.partner")),
                }
            ),
            (
                75,
                Problem::ApiDeprecated {
                    api: api("BaseModel._cr"),
                    how: ApiUse::Read(name("sale.order")),
                }
            ),
            (
                80,
                Problem::ApiDeprecated {
                    api: api("odoo.tools.ormcache_context"),
                    how: ApiUse::Import,
                }
            ),
            (
                81,
                Problem::ApiGone {
                    api: api("odoo.fields.first"),
                    how: ApiUse::Attribute,
                }
            ),
            (
                90,
                Problem::ApiGone {
                    api: api("odoo.fields.first"),
                    how: ApiUse::Test(Box::new(ApiUse::Import)),
                }
            ),
        ]
    );
    let findings = report(&scan).findings;
    let first: Vec<Severity> = findings
        .iter()
        .filter(|finding| finding.subject == "odoo.fields.first")
        .map(|finding| finding.severity)
        .collect();
    assert_eq!(first, [Severity::Error, Severity::Warning]);
}

#[test]
fn a_field_only_another_module_declares_is_not_there_for_this_one() {
    // Another module being upgraded declares `fax` again, but custom_sale
    // does not depend on it: for custom_sale the field is still gone.
    let with_other = |mut addons: Addons| {
        addons.modules.push(module(
            "partner_fax",
            &["base"],
            Some("18.0.1.0.0"),
            vec![model(
                "partner_fax/models.py",
                "res.partner",
                extends("res.partner"),
                vec![field(
                    "partner_fax/models.py",
                    "fax",
                    FieldType::Char,
                    None,
                    5,
                )],
                vec![],
            )],
        ));
        addons
    };
    let upgrading = [
        ModuleName::new("custom_sale"),
        ModuleName::new("partner_fax"),
    ];
    let scan = scan(
        &with_other(source()),
        &with_other(target()),
        &upgrading,
        &[],
    );
    let fax: Vec<(&str, &Problem)> = scan
        .issues
        .iter()
        .filter(|issue| matches!(&issue.problem, Problem::FieldGone { field, .. } if field.as_str() == "fax"))
        .map(|issue| (issue.module.as_str(), &issue.problem))
        .collect();
    assert_eq!(fax.len(), 1, "{fax:?}");
    assert_eq!(fax[0].0, "custom_sale");
}

#[test]
fn tests_that_need_gone_or_demo_records_are_warnings() {
    use pontix_core::PtxCode;

    const DATA: &str = "sale/data/sale_data.xml";
    const DEMO: &str = "sale/data/sale_demo.xml";
    const MINE: &str = "custom_sale/demo/demo.xml";
    const TEST: &str = "custom_sale/tests/test_sale.py";
    let record = |file: &str, id: &str, line| pontix_core::Record {
        id: Some(id.to_string()),
        model: name("sale.order"),
        fields: Vec::new(),
        view: None,
        location: at(file, line),
    };
    let sale = |module: &mut Module, gone: bool| {
        module.manifest.demo = vec!["data/sale_demo.xml".to_string()];
        let mut data_file = data(DATA, vec![], vec![]);
        if gone {
            data_file.1.records.push(record(DATA, "action_old", 3));
        }
        // A record that Python makes and `_update_xmlids` names, which demo
        // data then updates: it is there without demo data.
        data_file.1.xmlids = vec![("sale.warehouse_order".to_string(), at(DATA, 5))];
        let mut demo = data(
            DEMO,
            vec![
                record(DEMO, "order_demo", 2),
                record(DEMO, "warehouse_order", 4),
                record(DEMO, "action_report_demo", 6),
            ],
            vec![],
        );
        // Tests find a report by its `report_name`, not its external id.
        demo.1.reports.push(pontix_core::Report {
            id: Some("action_report_demo".to_string()),
            model: name("sale.order"),
            template: "sale.report_demo".to_string(),
            location: at(DEMO, 6),
        });
        module.data = vec![data_file, demo];
    };
    let (mut source, mut target) = (source(), target());
    sale(&mut source.modules[1], true);
    sale(&mut target.modules[1], false);
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.manifest.demo = vec!["demo/demo.xml".to_string()];
        custom.data = vec![data(MINE, vec![record(MINE, "custom_demo", 2)], vec![])];
        custom.xmlid_refs = [
            ("sale.action_old", 10),
            ("sale.order_demo", 11),
            ("sale.warehouse_order", 12),
            ("custom_demo", 13),
            ("sale.never_seen", 14),
            ("sale.order_demo", 15),
        ]
        .into_iter()
        .map(|(xmlid, line)| reference(TEST, xmlid, RefKind::Test, line))
        .chain(
            [("sale.report_demo", 16), ("sale.report_never_seen", 17)]
                .map(|(name, line)| reference(TEST, name, RefKind::TestReportName, line)),
        )
        .collect();
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let found: Vec<(u32, &Problem)> = scan
        .issues
        .iter()
        .filter(|issue| issue.at.file.ends_with("test_sale.py"))
        .map(|issue| (issue.at.line.get(), &issue.problem))
        .collect();
    let demo = |xmlid: &str| Problem::DemoRecord {
        xmlid: xmlid.to_string(),
    };
    assert_eq!(
        found,
        [
            (
                10,
                &Problem::RecordGone {
                    xmlid: "sale.action_old".to_string(),
                    how: RefKind::Test,
                }
            ),
            (11, &demo("sale.order_demo")),
            (13, &demo("custom_sale.custom_demo")),
            (15, &demo("sale.order_demo")),
            (16, &demo("sale.report_demo")),
        ]
    );
    // The module's own demo record is still there in the target: its
    // evidence says where, not that it is gone.
    let own = scan
        .issues
        .iter()
        .find(|issue| issue.problem == demo("custom_sale.custom_demo"))
        .expect("the module's own demo record");
    assert!(own.evidence.before.is_none() && own.evidence.after.is_some());
    let findings: Vec<(PtxCode, Severity, String, usize)> = report(&scan)
        .findings
        .into_iter()
        .filter(|finding| matches!(finding.code, PtxCode::R601 | PtxCode::T802))
        .map(|finding| {
            (
                finding.code,
                finding.severity,
                finding.message,
                finding.locations.len(),
            )
        })
        .collect();
    assert_eq!(
        findings,
        [
            (
                PtxCode::R601,
                Severity::Warning,
                "Record sale.action_old does not exist in 19.0 (env.ref() in tests).".to_string(),
                1
            ),
            (
                PtxCode::T802,
                Severity::Warning,
                "Tests use 3 records (custom_sale.custom_demo, sale.order_demo, sale.report_demo) that only demo data creates: 19.0 makes databases without demo data unless run with --with-demo.".to_string(),
                4
            ),
        ]
    );
}

#[test]
fn xpaths_and_locators_that_find_nothing_in_the_target_view_are_errors() {
    use pontix_core::PtxCode;

    let xml = |file: &str, body: &str| {
        let parsed = pontix_parsers::parse_xml(file.as_ref(), &format!("<odoo>{body}</odoo>"));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        (PathBuf::from(file), parsed.data)
    };
    let form = |fields: &str| {
        format!(
            "<record id='view_order_form' model='ir.ui.view'><field name='model'>sale.order</field><field name='arch' type='xml'><form><group>{fields}</group></form></field></record>"
        )
    };
    let (mut source, mut target) = (source(), target());
    source.modules[1].data = vec![xml(
        "sale/views.xml",
        &form(
            "<field name='partner_id'/><field name='date_order'/><field name='note'/><button name='action_confirm'/>",
        ),
    )];
    target.modules[1].data = vec![xml("sale/views.xml", &form("<field name='partner_id'/>"))];
    // Views are records of `ir.ui.view`, which base defines.
    for addons in [&mut source, &mut target] {
        addons.modules[0].models.push(model(
            "base/models.py",
            "ir.ui.view",
            Inherit::Absent,
            vec![],
            vec![],
        ));
    }
    let mine = xml(
        "custom_sale/views.xml",
        "<record id='view_order_form' model='ir.ui.view'><field name='inherit_id' ref='sale.view_order_form'/><field name='arch' type='xml'>\
         <xpath expr=\"//field[@name='date_order']\" position='after'><field name='x'/></xpath>\
         <xpath expr=\"//field[@name='partner_id']\" position='after'><field name='y'/></xpath>\
         <xpath expr=\"//field[@name='y']\" position='after'/>\
         <button name='action_confirm' position='attributes'><attribute name='string'>Go</attribute></button>\
         <field name='partner_id' position='after'/>\
         <field name='note' position='after'/>\
         <xpath expr=\"//label[text()='Customer']\" position='after'/>\
         <xpath expr=\"//field[@name='never_there']\" position='after'/>\
         </field></record>",
    );
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.data = vec![mine.clone()];
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let gone: Vec<(u32, &Problem)> = scan
        .issues
        .iter()
        .filter(|issue| matches!(issue.problem, Problem::ViewTargetGone { .. }))
        .map(|issue| (issue.at.line.get(), &issue.problem))
        .collect();
    // `y` comes from the view itself, `note` is reported as a
    // field gone from the model, `text()` is not read, and what follows it
    // is not looked at.
    assert_eq!(
        gone,
        [
            (
                1,
                &Problem::ViewTargetGone {
                    view: "sale.view_order_form".to_string(),
                    spec: "//field[@name='date_order']".to_string(),
                    xpath: true,
                }
            ),
            (
                1,
                &Problem::ViewTargetGone {
                    view: "sale.view_order_form".to_string(),
                    spec: "<button name=\"action_confirm\">".to_string(),
                    xpath: false,
                }
            ),
        ]
    );
    assert!(scan.issues.iter().any(|issue| matches!(
        &issue.problem,
        Problem::FieldGone { field, how: PathUse::View(_), .. } if field.as_str() == "note"
    )));
    let finding = report(&scan)
        .findings
        .into_iter()
        .find(|finding| finding.code == PtxCode::X301)
        .expect("an X301 finding");
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(
        finding.message,
        "XPath //field[@name='date_order'] finds nothing in view sale.view_order_form as 19.0 has it."
    );
}

#[test]
fn attributes_the_target_view_schema_no_longer_allows_are_errors() {
    let xml = |file: &str, body: &str| {
        let parsed = pontix_parsers::parse_xml(file.as_ref(), &format!("<odoo>{body}</odoo>"));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        (PathBuf::from(file), parsed.data)
    };
    // The search view schema of each version: 19.0 drops `expand` and
    // `string` from `<group>`.
    let schema = |group: &str| {
        let dir = tempfile::tempdir().expect("a temporary directory");
        std::fs::create_dir(dir.path().join("rng")).expect("the rng folder");
        std::fs::write(
            dir.path().join("rng/search_view.rng"),
            format!(
                r#"<rng:grammar xmlns:rng="http://relaxng.org/ns/structure/1.0">
<rng:start><rng:element name="search">
  <rng:zeroOrMore><rng:element name="filter"><rng:attribute name="name"/></rng:element></rng:zeroOrMore>
  <rng:zeroOrMore><rng:element name="group">
    <rng:optional><rng:attribute name="name"/></rng:optional>
{group}
    <rng:zeroOrMore><rng:element name="filter"><rng:attribute name="name"/></rng:element></rng:zeroOrMore>
  </rng:element></rng:zeroOrMore>
</rng:element></rng:start>
</rng:grammar>"#
            ),
        )
        .expect("the schema");
        dir
    };
    let old = schema(
        "    <rng:optional><rng:attribute name=\"expand\"/></rng:optional>\n    <rng:optional><rng:attribute name=\"string\"/></rng:optional>",
    );
    let new = schema("");
    let search = "<record id='view_order_search' model='ir.ui.view'><field name='model'>sale.order</field><field name='arch' type='xml'><search><filter name='a'/><group name='g'/></search></field></record>";
    let mine = xml(
        "custom_sale/views.xml",
        "<record id='view_mine' model='ir.ui.view'><field name='model'>sale.order</field><field name='arch' type='xml'>\
         <search><group expand='0' string='Group By'><filter name='b'/></group></search>\
         </field></record>\
         <record id='view_order_search' model='ir.ui.view'><field name='inherit_id' ref='sale.view_order_search'/><field name='arch' type='xml'>\
         <data>\
         <xpath expr=\"//filter[@name='a']\" position='after'><group expand='1'/></xpath>\
         <group name='g' position='attributes'><attribute name='string'>X</attribute><attribute name='expand'/></group>\
         <group name='g' position='inside'><filter name='c'/></group>\
         </data></field></record>",
    );
    let (mut source, mut target) = (source(), target());
    for (addons, dir) in [(&mut source, &old), (&mut target, &new)] {
        addons.modules[0].path = dir.path().to_path_buf();
        addons.modules[0].models.push(model(
            "base/models.py",
            "ir.ui.view",
            Inherit::Absent,
            vec![],
            vec![],
        ));
        addons.modules[1].data = vec![xml("sale/views.xml", search)];
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.data = vec![mine.clone()];
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let gone: Vec<(String, Vec<String>)> = scan
        .issues
        .iter()
        .filter_map(|issue| match &issue.problem {
            Problem::ViewAttributeGone {
                view_type,
                element,
                attributes,
            } => {
                assert_eq!(view_type, "search");
                Some((element.clone(), attributes.clone()))
            }
            _ => None,
        })
        .collect();
    // The removed `expand` and the `group` the second spec only locates are
    // not the view's own.
    // One issue per element, although all of them are on one line: the
    // view's own group, the group the XPath adds, the attribute set.
    let group = |attributes: &[&str]| {
        let attributes = attributes.iter().map(|a| a.to_string()).collect();
        ("group".to_string(), attributes)
    };
    assert_eq!(
        gone,
        [
            group(&["expand", "string"]),
            group(&["expand"]),
            group(&["string"])
        ]
    );
    let finding = report(&scan)
        .findings
        .into_iter()
        .find(|finding| finding.subject == "search group expand string")
        .expect("the X305 finding of the view's own group");
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(
        finding.message,
        "Attributes expand, string of <group> are no longer allowed in a search view by the 19.0 view schema: Odoo refuses the view and the module does not install."
    );
    let pontix_core::Basis::Core(basis) = &finding.basis else {
        panic!("a core basis: {:?}", finding.basis);
    };
    assert_eq!(
        *basis.before().expect("the source schema").file,
        *old.path().join("rng/search_view.rng")
    );
}

#[test]
fn methods_view_buttons_call_are_checked_on_the_model_they_sit_in() {
    let xml = |file: &str, body: &str| {
        let parsed = pontix_parsers::parse_xml(file.as_ref(), &format!("<odoo>{body}</odoo>"));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        (PathBuf::from(file), parsed.data)
    };
    let (_old, old) = framework_of(&[
        ("odoo/__init__.py", ""),
        (
            "odoo/models.py",
            "class BaseModel:\n    def toggle_active(self): pass\n",
        ),
    ]);
    let (_new, new) = framework_of(&[
        ("odoo/__init__.py", ""),
        (
            "odoo/orm/models.py",
            "class BaseModel:\n    @api.deprecated('use action_archive')\n    def toggle_active(self): pass\n",
        ),
    ]);
    let form = "<record id='view_order_form' model='ir.ui.view'><field name='model'>sale.order</field><field name='arch' type='xml'><form><div name='box'/><field name='partner_id'/></form></field></record>";
    let mine = xml(
        "custom_sale/views.xml",
        "<record id='view_mine' model='ir.ui.view'><field name='model'>sale.order</field><field name='arch' type='xml'>\
         <form><button name='action_old' type='object'/>\
         <button name='toggle_active' type='object'/>\
         <button name='action_confirm' type='object'/>\
         <button name='%(sale.some_action)d' type='action'/>\
         <field name='partner_id'><form><button name='toggle_active' type='object'/></form></field>\
         </form></field></record>\
         <record id='view_order_form' model='ir.ui.view'><field name='inherit_id' ref='sale.view_order_form'/><field name='arch' type='xml'>\
         <data>\
         <div name='box' position='inside'><button name='action_old' type='object'/></div>\
         <field name='partner_id' position='after'><button name='toggle_active' type='object'/></field>\
         </data></field></record>",
    );
    let setup = |mut addons: Addons, framework: pontix_index::Framework| {
        addons.framework = framework;
        addons.modules[0].models.push(model(
            "base/models.py",
            "ir.ui.view",
            Inherit::Absent,
            vec![],
            vec![],
        ));
        addons.modules[1].data = vec![xml("sale/views.xml", form)];
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.data = vec![mine.clone()];
        addons
    };
    let mut before = setup(source(), old);
    before.modules[1].models[0]
        .methods
        .push(method("sale/models.py", "action_old", &[], 7, 40));
    let scan = scan(
        &before,
        &setup(target(), new),
        &[ModuleName::new("custom_sale")],
        &[],
    );
    let found: Vec<Problem> = scan
        .issues
        .into_iter()
        .filter(|issue| issue.at.file.ends_with("custom_sale/views.xml"))
        .map(|issue| issue.problem)
        .filter(|problem| {
            matches!(
                problem,
                Problem::ApiGone { .. } | Problem::ApiDeprecated { .. }
            )
        })
        .collect();
    let button = |model: &str| ApiUse::Button(name(model));
    let gone = Problem::ApiGone {
        api: "sale.order.action_old".to_string(),
        how: button("sale.order"),
    };
    let deprecated = |model: &str| Problem::ApiDeprecated {
        api: "BaseModel.toggle_active".to_string(),
        how: button(model),
    };
    // The button inside the embedded form of `partner_id` calls the
    // partner's method; the one after `partner_id` the order's.
    assert_eq!(
        found,
        [
            gone.clone(),
            deprecated("sale.order"),
            deprecated("res.partner"),
            gone,
            deprecated("sale.order"),
        ]
    );
}

#[test]
fn a_method_only_another_module_defines_is_not_there_for_this_one() {
    // In 19.0 `sale_hook` defines `_old_hook` again, but only `other`, also
    // being upgraded, installs it: for custom_sale the method is gone.
    let with_hook = |mut addons: Addons, defines: bool| {
        let methods = if defines {
            vec![method("sale_hook/models.py", "_old_hook", &[], 7, 3)]
        } else {
            vec![]
        };
        addons.modules.push(module(
            "sale_hook",
            &["sale"],
            None,
            vec![model(
                "sale_hook/models.py",
                "sale.order",
                extends("sale.order"),
                vec![],
                methods,
            )],
        ));
        addons
            .modules
            .push(module("other", &["sale_hook"], Some("18.0.1.0.0"), vec![]));
        addons
    };
    let upgrading = [ModuleName::new("custom_sale"), ModuleName::new("other")];
    let scan = scan(
        &with_hook(source(), false),
        &with_hook(target(), true),
        &upgrading,
        &[],
    );
    assert!(
        scan.issues
            .iter()
            .any(|issue| issue.module.as_str() == "custom_sale"
                && matches!(
                    &issue.problem,
                    Problem::OverriddenMethodGone { method, .. } if method == "_old_hook"
                )),
        "{:?}",
        scan.issues
    );
}

#[test]
fn field_parameters_the_target_field_class_no_longer_knows_are_warnings() {
    use pontix_core::PtxCode;

    let core = |relational: &str| {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let write = |relative: &str, content: &str| {
            let path = dir.path().join(relative);
            std::fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
            std::fs::write(path, content).expect("a file");
        };
        write("odoo/__init__.py", "");
        write(
            "odoo/fields.py",
            &format!("class Field:\n    string = None\n{relational}"),
        );
        dir
    };
    let (from, to) = (
        core("class Many2one(Field):\n    auto_join = False\n"),
        core("class Many2one(Field):\n    bypass_search_access = False\n"),
    );
    let (mut source, mut target) = (source(), target());
    source.framework = pontix_index::framework(from.path());
    target.framework = pontix_index::framework(to.path());
    let declared = FieldDef {
        params: vec![
            ("auto_join".to_string(), at("custom_sale/models.py", 70)),
            ("string".to_string(), at("custom_sale/models.py", 70)),
            ("tracking".to_string(), at("custom_sale/models.py", 71)),
        ],
        ..field(
            "custom_sale/models.py",
            "reviewer_id",
            FieldType::Many2one,
            Some("res.partner"),
            70,
        )
    };
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.models[0].fields.push(declared.clone());
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let gone: Vec<&Problem> = scan
        .issues
        .iter()
        .filter(|issue| matches!(issue.problem, Problem::FieldParameterGone { .. }))
        .map(|issue| &issue.problem)
        .collect();
    // `string` is still known; `tracking` was never a field class's.
    assert_eq!(
        gone,
        [&Problem::FieldParameterGone {
            model: name("sale.order"),
            field: FieldName::new("reviewer_id"),
            field_type: "Many2one".to_string(),
            parameter: "auto_join".to_string(),
        }]
    );
    let finding = report(&scan)
        .findings
        .into_iter()
        .find(|finding| finding.code == PtxCode::F206)
        .expect("an F206 finding");
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(finding.locations[0].line.get(), 70);
}

#[test]
fn fields_the_target_now_has_too_are_told_by_what_the_two_come_to() {
    use pontix_core::{PtxCode, Severity};

    const FILE: &str = "custom_sale/models.py";
    const CORE: &str = "sale/models.py";
    // The field, the module's type and comodel, core's, whether core
    // computes it, and the severity.
    let cases = [
        (
            "alike",
            FieldType::Float,
            None,
            FieldType::Float,
            None,
            false,
            Severity::Info,
        ),
        (
            "logo",
            FieldType::Binary,
            None,
            FieldType::Image,
            None,
            false,
            Severity::Info,
        ),
        (
            "cost",
            FieldType::Float,
            None,
            FieldType::Float,
            None,
            true,
            Severity::Warning,
        ),
        (
            "code",
            FieldType::Char,
            None,
            FieldType::Selection,
            None,
            false,
            Severity::Warning,
        ),
        (
            "ref",
            FieldType::Char,
            None,
            FieldType::Integer,
            None,
            false,
            Severity::Error,
        ),
        (
            "owner_id",
            FieldType::Many2one,
            Some("custom.owner"),
            FieldType::Many2one,
            Some("res.partner"),
            false,
            Severity::Error,
        ),
    ];
    let (mut source, mut target) = (source(), target());
    let sale = |addons: &mut Addons, module: &str, fields: Vec<FieldDef>| {
        let module = (addons.modules.iter_mut())
            .find(|found| found.name.as_str() == module)
            .expect("the module");
        module.models[0].fields.extend(fields);
    };
    let declared = |file: &str, own: bool| -> Vec<FieldDef> {
        (cases.iter().zip(100..))
            .map(|(case, line)| {
                let (name, custom, custom_to, core, core_to, computed, _) = case;
                let (field_type, comodel) = if own {
                    (custom, custom_to)
                } else {
                    (core, core_to)
                };
                let compute = if !own && *computed {
                    Written::Value("_compute_cost".to_string())
                } else {
                    Written::Absent
                };
                FieldDef {
                    attrs: FieldAttrs {
                        compute,
                        ..FieldAttrs::default()
                    },
                    ..field(file, name, field_type.clone(), *comodel, line)
                }
            })
            .collect()
    };
    sale(&mut source, "custom_sale", declared(FILE, true));
    sale(&mut target, "custom_sale", declared(FILE, true));
    sale(&mut target, "sale", declared(CORE, false));
    let mut told: Vec<(String, Severity)> = report(&scan(
        &source,
        &target,
        &[ModuleName::new("custom_sale")],
        &[],
    ))
    .findings
    .into_iter()
    .filter(|finding| finding.code == PtxCode::F207)
    .map(|finding| (finding.subject, finding.severity))
    .collect();
    told.sort();
    let mut expected: Vec<(String, Severity)> = (cases.iter())
        .map(|case| (format!("sale.order.{}", case.0), case.6))
        .collect();
    expected.sort();
    assert_eq!(told, expected);
}

#[test]
fn data_files_that_need_demo_records_are_warnings() {
    use pontix_core::PtxCode;

    const DEMO: &str = "sale/data/sale_demo.xml";
    const DATA: &str = "custom_sale/data/data.xml";
    const MINE: &str = "custom_sale/demo/demo.xml";
    let record = |file: &str, id: &str, line| pontix_core::Record {
        id: Some(id.to_string()),
        model: name("sale.order"),
        fields: Vec::new(),
        view: None,
        location: at(file, line),
    };
    let (mut source, mut target) = (source(), target());
    for addons in [&mut source, &mut target] {
        let sale = &mut addons.modules[1];
        sale.manifest.demo = vec!["data/sale_demo.xml".to_string()];
        sale.data = vec![data(DEMO, vec![record(DEMO, "order_demo", 2)], vec![])];
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.manifest.demo = vec!["demo/demo.xml".to_string()];
        custom.data = vec![
            data(
                DATA,
                vec![],
                vec![reference(DATA, "sale.order_demo", RefKind::Ref, 4)],
            ),
            data(
                MINE,
                vec![],
                vec![reference(MINE, "sale.order_demo", RefKind::Ref, 5)],
            ),
        ];
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let found: Vec<(&str, &Problem)> = scan
        .issues
        .iter()
        .filter(|issue| matches!(issue.problem, Problem::DemoRecordInData { .. }))
        .map(|issue| (issue.at.file.to_str().unwrap_or_default(), &issue.problem))
        .collect();
    // The demo file may rely on demo data.
    assert_eq!(
        found,
        [(
            DATA,
            &Problem::DemoRecordInData {
                xmlid: "sale.order_demo".to_string()
            }
        )]
    );
    let finding = report(&scan)
        .findings
        .into_iter()
        .find(|finding| finding.code == PtxCode::R602)
        .expect("an R602 finding");
    assert_eq!(finding.severity, Severity::Warning);
}

#[test]
fn fields_a_report_template_reads_are_followed_from_the_report_model() {
    let xml = |file: &str, body: &str| {
        let parsed = pontix_parsers::parse_xml(file.as_ref(), &format!("<odoo>{body}</odoo>"));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        (PathBuf::from(file), parsed.data)
    };
    let core = xml(
        "sale/report.xml",
        "<record id='action_report_order' model='ir.actions.report'>\
           <field name='model'>sale.order</field>\
           <field name='report_name'>sale.report_order</field>\
         </record>\
         <template id='report_order'>\
           <t t-foreach='docs' t-as='doc'><t t-call='sale.report_order_document'/></t>\
         </template>\
         <template id='report_order_document'><div class='page'><span t-field='doc.partner_id'/></div></template>",
    );
    let xml = |file: &str, body: &str| {
        let parsed = pontix_parsers::parse_xml(file.as_ref(), &format!("<odoo>{body}</odoo>"));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        (PathBuf::from(file), parsed.data)
    };
    let mine = xml(
        "custom_sale/report.xml",
        "<template id='report_order_document' inherit_id='sale.report_order_document'>\
           <xpath expr=\"//div[@class='page']\" position='inside'>\
             <span t-field='doc.note'/>\n\
             <span t-esc='doc.partner_id.fax or doc.amount'/>\n\
             <t t-set='partner' t-value='doc.partner_id'/>\n\
             <span t-field='partner.fax'/>\n\
             <span t-attf-class='state-{{ doc.note }}'/>\n\
             <span t-esc='doc._legacy_label()'/>\n\
             <span t-esc='other.note'/>\n\
           </xpath>\
         </template>",
    );
    let (mut source, mut target) = (source(), target());
    source.modules[1].data = vec![core.clone()];
    target.modules[1].data = vec![core];
    for addons in [&mut source, &mut target] {
        for name in ["ir.ui.view", "ir.actions.report"] {
            addons.modules[0].models.push(model(
                "base/models.py",
                name,
                Inherit::Absent,
                vec![],
                vec![],
            ));
        }
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.data = vec![mine.clone()];
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let read: Vec<(String, String, &str)> = scan
        .issues
        .iter()
        .filter_map(|issue| match &issue.problem {
            Problem::FieldGone {
                model,
                path,
                how: PathUse::Qweb(template, directive),
                ..
            } => {
                assert_eq!(template, "sale.report_order_document");
                Some((model.to_string(), path.clone(), directive.as_str()))
            }
            _ => None,
        })
        .collect();
    // `amount` is still there (the field gone is reported on its model), a method is not a field, and `other` holds
    // nothing Pontix knows.
    assert_eq!(
        read,
        [
            ("sale.order".to_string(), "note".to_string(), "t-field"),
            (
                "res.partner".to_string(),
                "partner_id.fax".to_string(),
                "t-esc"
            ),
            ("res.partner".to_string(), "fax".to_string(), "t-field"),
            ("sale.order".to_string(), "note".to_string(), "t-attf-class"),
        ]
    );
}

#[test]
fn search_methods_that_wait_for_operators_the_target_no_longer_passes_are_warnings() {
    use pontix_core::PtxCode;

    let file = "custom_sale/models.py";
    let searched = |field_name: &str, method: &str, line: u32| FieldDef {
        attrs: FieldAttrs {
            search: Written::Value(method.to_string()),
            ..FieldAttrs::default()
        },
        ..field(file, field_name, FieldType::Boolean, None, line)
    };
    let search = |name: &str, compared: &[(&str, u32)], line: u32| MethodDef {
        first_param_compared: compared
            .iter()
            .map(|(operator, line)| (operator.to_string(), at(file, *line)))
            .collect(),
        ..method(file, name, &["operator", "value"], 7, line)
    };
    let (mut source, mut target) = (source(), target());
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        let model = &mut custom.models[0];
        model
            .fields
            .push(searched("can_review", "_search_can_review", 80));
        model
            .fields
            .push(searched("is_late", "_search_is_late", 81));
        model
            .fields
            .push(searched("is_open", "_search_is_open", 82));
        model
            .methods
            .push(search("_search_can_review", &[("=", 91), ("!=", 93)], 90));
        // Handles the normalized forms too: fine.
        model
            .methods
            .push(search("_search_is_late", &[("=", 101), ("in", 102)], 100));
        // Compares with nothing the ORM changed.
        model
            .methods
            .push(search("_search_is_open", &[("ilike", 111)], 110));
        // Returns NotImplemented for 'in': the ORM retries with '='.
        model
            .fields
            .push(searched("is_done", "_search_is_done", 83));
        model.methods.push(MethodDef {
            signals_unsupported: true,
            returns: None,
            values: Vec::new(),
            ..search("_search_is_done", &[("=", 121)], 120)
        });
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let found: Vec<u32> = scan
        .issues
        .iter()
        .filter(|issue| matches!(issue.problem, Problem::SearchOperator { .. }))
        .map(|issue| issue.at.line.get())
        .collect();
    assert_eq!(found, [91, 93]);
    let finding = report(&scan)
        .findings
        .into_iter()
        .find(|finding| finding.code == PtxCode::A103)
        .expect("an A103 finding");
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(finding.subject, "sale.order.can_review");
    assert!(matches!(finding.basis, pontix_core::Basis::Rule(_)));
    assert_eq!(finding.locations.len(), 2);
}

#[test]
fn a_create_written_for_one_dictionary_is_an_error_from_19_on() {
    use pontix_core::{OdooVersion, PtxCode};

    let file = "custom_sale/models.py";
    let (mut source, mut target) = (source(), target());
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.models[0].methods.push(MethodDef {
            single_vals: Some(at(file, 92)),
            ..method(file, "create", &["data"], 7, 90)
        });
    }
    let custom = [ModuleName::new("custom_sale")];
    let finding = report(&scan(&source, &target, &custom, &[]))
        .findings
        .into_iter()
        .find(|finding| finding.code == PtxCode::A107)
        .expect("an A107 finding");
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.subject, "sale.order.create");
    assert_eq!(finding.locations, [at(file, 92)]);
    assert!(finding.message.contains("uses data as one dictionary"));
    assert!(matches!(finding.basis, pontix_core::Basis::Rule(_)));

    // Between versions that both pass a list, the upgrade changes nothing.
    source.version = OdooVersion::V19;
    target.version = OdooVersion::V20;
    let found = report(&scan(&source, &target, &custom, &[])).findings;
    assert!(found.iter().all(|finding| finding.code != PtxCode::A107));
}

#[test]
fn a_create_that_reads_what_it_made_as_one_record_is_a_warning() {
    use pontix_core::PtxCode;

    let file = "custom_sale/models.py";
    let found = |reads: &[&str]| {
        let (mut source, mut target) = (source(), target());
        for addons in [&mut source, &mut target] {
            let custom = (addons.modules.iter_mut())
                .find(|module| module.name.as_str() == "custom_sale")
                .expect("the custom module");
            custom.models[0].fields.push(field(
                file,
                "owner_id",
                FieldType::Many2one,
                Some("res.partner"),
                80,
            ));
            let path = |read: &str| read.split('.').map(str::to_string).collect();
            custom.models[0].methods.push(MethodDef {
                created_reads: (reads.iter().zip(91..))
                    .map(|(read, line)| (path(read), at(file, line)))
                    .collect(),
                ..method(file, "create", &["vals"], 7, 90)
            });
        }
        report(&scan(
            &source,
            &target,
            &[ModuleName::new("custom_sale")],
            &[],
        ))
        .findings
        .into_iter()
        .find(|finding| finding.code == PtxCode::A107)
    };
    let finding = found(&["owner_id", "owner_id.name.upper"]).expect("an A107 finding");
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(finding.locations, [at(file, 92)]);
    assert!(finding.message.contains("reads owner_id.name of what"));
    assert!(found(&["id"]).is_some());
    // Records may be several, and a name that is no field may be a method.
    assert!(found(&["owner_id", "owner_id.child", "action_confirm"]).is_none());
}

#[test]
fn web_client_code_is_checked_against_each_version() {
    use pontix_core::{OdooVersion, PtxCode};

    let dir = tempfile::tempdir().expect("a temporary directory");
    let write = |relative: &str, content: &str| {
        let path = dir.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
        std::fs::write(path, content).expect("a file");
    };
    let manifest = |version: &str, depends: &str| {
        format!("{{'name': 'M', 'version': '{version}.1.0', 'depends': [{depends}]}}")
    };
    for (version, list) in [("18.0", "18"), ("19.0", "19")] {
        write(
            &format!("core{list}/base/__manifest__.py"),
            &manifest(version, ""),
        );
        write(
            &format!("core{list}/web/__manifest__.py"),
            &manifest(version, "'base'"),
        );
    }
    // 18.0: a hooks module, a list controller with a parent, two templates,
    // and `web_editor`, which 19.0 no longer has at all.
    write(
        "core18/web_editor/__manifest__.py",
        &manifest("18.0", "'web'"),
    );
    write(
        "core18/web_editor/static/src/js/editor.js",
        "export const options = {};",
    );
    write(
        "core18/web/static/src/core/hooks.js",
        "export function useThing() {}\nexport function useGone() {}",
    );
    write("core18/web/static/src/core/old.js", "export const old = 1;");
    write(
        "core18/web/static/tests/tours/util.js",
        "export const step = 1;",
    );
    write(
        "core18/web/static/src/views/base.js",
        "export class BaseController {\n    onSave() {}\n}",
    );
    write(
        "core18/web/static/src/views/list.js",
        "import { BaseController } from \"@web/views/base\";\n\
         export class ListController extends BaseController {\n    duplicate() {}\n    keep() {}\n}",
    );
    write(
        "core18/web/static/src/views/list.xml",
        "<templates><t t-name=\"web.List\"><div class=\"o_buttons\"><button class=\"o_save\"/></div></t>\
         <t t-name=\"web.Gone\"><div/></t></templates>",
    );
    // 19.0: useGone, old.js, duplicate(), onSave(), web.Gone and the save
    // button are gone.
    write(
        "core19/web/static/src/core/hooks.js",
        "export function useThing() {}",
    );
    write(
        "core19/web/static/src/views/base.js",
        "export class BaseController {}",
    );
    write(
        "core19/web/static/src/views/list.js",
        "import { BaseController } from \"@web/views/base\";\n\
         export class ListController extends BaseController {\n    keep() {}\n}",
    );
    write(
        "core19/web/static/src/views/list.xml",
        "<templates><t t-name=\"web.List\"><div class=\"o_buttons\"/></t></templates>",
    );
    write(
        "custom/custom_web/__manifest__.py",
        &manifest("18.0", "'web', 'web_editor'"),
    );
    write(
        "custom/custom_web/static/src/list_patch.js",
        "import { patch } from \"@web/core/utils/patch\";\n\
         import { useThing, useGone } from \"@web/core/hooks\";\n\
         import { old } from \"@web/core/old\";\n\
         import { ListController } from \"@web/views/list\";\n\
         patch(ListController.prototype, {\n    duplicate() {},\n    keep() {},\n    onSave() {},\n    mine() {},\n});\n\
         import { options } from \"@web_editor/js/editor\";",
    );
    // Re-exports load what they name as imports do.
    write(
        "custom/custom_web/static/src/reexports.js",
        "export { useGone } from \"@web/core/hooks\";\nexport * from \"@web/core/old\";",
    );
    // Tests import what Odoo names from `static/src`: `@web/../tests/...`.
    write(
        "custom/custom_web/static/tests/tour.js",
        "import { step } from \"@web/../tests/tours/util\";",
    );
    write(
        "custom/custom_web/static/src/list.xml",
        "<templates>\n\
         <t t-inherit=\"web.List\" t-inherit-mode=\"extension\">\n\
         <xpath expr=\"//button[hasclass('o_save')]\" position=\"replace\"/>\n\
         </t>\n\
         <t t-name=\"custom_web.Other\" t-inherit=\"web.Gone\"><xpath expr=\"//div\" position=\"inside\"/></t>\n\
         <t t-inherit=\"web.List\" t-inherit-mode=\"extension\">\n\
         <xpath expr=\"//span\" position=\"inside\"/>\n\
         </t>\n\
         </templates>",
    );
    let source = pontix_index::scan(
        &[dir.path().join("core18"), dir.path().join("custom")],
        OdooVersion::V18,
    );
    let target = pontix_index::scan(
        &[dir.path().join("core19"), dir.path().join("custom")],
        OdooVersion::V19,
    );
    let scan = scan(&source, &target, &[ModuleName::new("custom_web")], &[]);
    let report = report(&scan);
    let mut found: Vec<(PtxCode, String, u32)> = report
        .findings
        .iter()
        .filter(|finding| finding.code.as_str().starts_with("PTX-J"))
        .map(|finding| {
            (
                finding.code,
                finding.subject.clone(),
                finding.locations[0].line.get(),
            )
        })
        .collect();
    found.sort();
    // `useThing`, `keep()` and `mine()` (no override) are fine, and the
    // `//span` XPath already found nothing in 18.0.
    assert_eq!(
        found,
        [
            (PtxCode::J101, "@web/../tests/tours/util".to_string(), 1),
            (PtxCode::J101, "@web/core/old".to_string(), 3),
            (PtxCode::J101, "@web_editor/js/editor".to_string(), 11),
            (PtxCode::J102, "@web/core/hooks useGone".to_string(), 2),
            (PtxCode::J201, "web.Gone".to_string(), 5),
            (
                PtxCode::J202,
                "web.List //button[hasclass('o_save')]".to_string(),
                3
            ),
            (
                PtxCode::J301,
                "ListController.prototype.duplicate".to_string(),
                6
            ),
            (
                PtxCode::J301,
                "ListController.prototype.onSave".to_string(),
                8
            ),
        ]
    );
    let lines = |subject: &str| -> Vec<(String, u32)> {
        report
            .findings
            .iter()
            .find(|finding| finding.subject == subject)
            .expect("a finding")
            .locations
            .iter()
            .map(|at| {
                (
                    at.file
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    at.line.get(),
                )
            })
            .collect()
    };
    assert_eq!(
        lines("@web/core/hooks useGone"),
        [
            ("list_patch.js".to_string(), 2),
            ("reexports.js".to_string(), 1)
        ]
    );
    assert_eq!(
        lines("@web/core/old"),
        [
            ("list_patch.js".to_string(), 3),
            ("reexports.js".to_string(), 2)
        ]
    );
    let tests = report
        .findings
        .iter()
        .find(|finding| finding.subject == "@web/../tests/tours/util")
        .expect("the test import");
    assert_eq!(tests.severity, Severity::Warning);
    assert!(
        tests
            .message
            .ends_with("the module's JavaScript tests fail to load.")
    );
}

#[test]
fn only_renames_of_high_or_medium_confidence_are_probable_renames() {
    use pontix_core::{ChangeSet, Confidence, FieldName, PtxCode};

    let gone = |field: &str, to: &str, confidence: Confidence, line: u32| Issue {
        module: ModuleName::new("custom_sale"),
        at: at("custom_sale/models/sale.py", line),
        problem: Problem::FieldGone {
            model: name("sale.order"),
            field: FieldName::new(field),
            path: field.to_string(),
            how: PathUse::Code(CodeUse::Attribute),
            renamed: Some(Renamed {
                to: (name("sale.order"), FieldName::new(to)),
                confidence,
            }),
        },
        since: Since::Upgrade,
        evidence: Evidence::default(),
    };
    let scan = Scan {
        issues: vec![
            gone("move_ids", "stock_move_ids", Confidence::High, 1),
            gone("stock_move_ids", "move_ids", Confidence::Medium, 2),
            gone("name", "inventory_name", Confidence::Low, 3),
        ],
        changes: ChangeSet {
            source: OdooVersion::V18,
            target: OdooVersion::V19,
            changes: Vec::new(),
            renames: Vec::new(),
        },
    };
    let report = report(&scan);
    let found: Vec<(PtxCode, &str, Option<Confidence>)> = report
        .findings
        .iter()
        .map(|finding| {
            (
                finding.code,
                finding.subject.as_str(),
                finding.suggestion.as_ref().map(|it| it.confidence),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            // A low rename is a hint: the field is gone, the hint stays.
            (PtxCode::F201, "sale.order.name", Some(Confidence::Low)),
            (PtxCode::F202, "sale.order.move_ids", Some(Confidence::High)),
            (
                PtxCode::F202,
                "sale.order.stock_move_ids",
                Some(Confidence::Medium)
            ),
        ]
    );
}

#[test]
fn configuration_keys_the_target_no_longer_declares_are_reported() {
    use pontix_core::{PtxCode, Severity};

    let config = |keys: &str| {
        framework_of(&[
            ("odoo/__init__.py", ""),
            ("odoo/tools/__init__.py", "from .config import config\n"),
            (
                "odoo/tools/config.py",
                &format!(
                    "class configmanager:\n    def __init__(self):\n        self.options = {{{keys}}}\nconfig = configmanager()\n"
                ),
            ),
        ])
    };
    let (_old, old) =
        config("'demo': {}, 'root_path': None, 'without_demo': False, 'db_name': False");
    let (_new, new) = config("'with_demo': False, 'db_name': []");
    let key = |key: &str, how: CodeUse, line: u32| code_ref(CodeRoot::Config, &[key], how, line);
    let code = |mut addons: Addons, framework: pontix_index::Framework| {
        addons.framework = framework;
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.code_refs = vec![
            key("root_path", CodeUse::ConfigItem, 80),
            key("without_demo", CodeUse::ConfigGet, 81),
            // Still declared.
            key("db_name", CodeUse::ConfigItem, 82),
            // Declared by neither: a key of the module's own.
            key("my_module_url", CodeUse::ConfigGet, 83),
            // Set by the module itself before it is read.
            key("demo", CodeUse::ConfigSet, 84),
            key("demo", CodeUse::ConfigItem, 85),
        ];
        custom.test_refs = vec![key("root_path", CodeUse::ConfigItem, 90)];
        addons
    };
    let scan = scan(
        &code(source(), old),
        &code(target(), new),
        &[ModuleName::new("custom_sale")],
        &[],
    );
    let found: Vec<(u32, Problem)> = in_code(scan.issues.clone())
        .into_iter()
        .filter(|issue| matches!(issue.problem, Problem::ConfigKeyGone { .. }))
        .map(|issue| (issue.at.line.get(), issue.problem))
        .collect();
    let gone = |key: &str, how: ConfigRead, in_tests: bool| Problem::ConfigKeyGone {
        key: key.to_string(),
        how,
        in_tests,
    };
    assert_eq!(
        found,
        [
            (80, gone("root_path", ConfigRead::Item, false)),
            (81, gone("without_demo", ConfigRead::Get, false)),
            (90, gone("root_path", ConfigRead::Item, true)),
        ]
    );
    let findings: Vec<(PtxCode, Severity, String)> = report(&scan)
        .findings
        .into_iter()
        .filter(|finding| finding.code == PtxCode::A104)
        .map(|finding| (finding.code, finding.severity, finding.subject))
        .collect();
    assert_eq!(
        findings,
        [
            (
                PtxCode::A104,
                Severity::Error,
                "config['root_path']".to_string()
            ),
            (
                PtxCode::A104,
                Severity::Warning,
                "config['root_path']".to_string()
            ),
            (
                PtxCode::A104,
                Severity::Warning,
                "config['without_demo']".to_string()
            ),
        ]
    );
}

#[test]
fn what_a_method_returns_is_followed_when_every_definition_agrees() {
    use pontix_core::{Records, Returned};

    const FILE: &str = "sale/models.py";
    let returning = |name: &str, returns: Option<Records>| MethodDef {
        returns,
        ..method(FILE, name, &[], 5, 50)
    };
    let own = |path: &[&str]| Records {
        root: CodeRoot::Own,
        path: path.iter().map(|segment| segment.to_string()).collect(),
    };
    let returned = |records: Records, method: &str| {
        CodeRoot::Returned(Box::new(Returned {
            records,
            method: method.to_string(),
        }))
    };
    let orders = || Records {
        root: CodeRoot::Model(name("sale.order")),
        path: Vec::new(),
    };
    // `sale` defines the methods in both versions; `custom_sale` overrides
    // `_partner`, returning what `super()` does.
    let with_methods = |mut addons: Addons, custom_override: Option<Records>| {
        for module in &mut addons.modules {
            match module.name.as_str() {
                "sale" => module.models[0].methods.extend([
                    returning("_partner", Some(own(&["partner_id"]))),
                    returning(
                        "_again",
                        Some(Records {
                            root: returned(own(&[]), "_partner"),
                            path: Vec::new(),
                        }),
                    ),
                    returning("_action", None),
                ]),
                "custom_sale" => {
                    module.models[0]
                        .methods
                        .push(returning("_partner", custom_override.clone()));
                    module.code_refs = vec![
                        code_ref(
                            returned(orders(), "_partner"),
                            &["fax"],
                            CodeUse::Attribute,
                            80,
                        ),
                        code_ref(
                            returned(orders(), "_again"),
                            &["fax"],
                            CodeUse::Attribute,
                            81,
                        ),
                        // What it returns is not certain: nothing to say.
                        code_ref(
                            returned(orders(), "_action"),
                            &["fax"],
                            CodeUse::Attribute,
                            82,
                        ),
                        code_ref(
                            returned(orders(), "_unknown"),
                            &["fax"],
                            CodeUse::Attribute,
                            83,
                        ),
                    ];
                }
                _ => {}
            }
        }
        addons
    };
    let gone_at = |custom_override: Option<Records>| -> Vec<u32> {
        let scan = scan(
            &with_methods(source(), custom_override.clone()),
            &with_methods(target(), custom_override),
            &[ModuleName::new("custom_sale")],
            &[],
        );
        in_code(scan.issues)
            .into_iter()
            .filter(|issue| matches!(&issue.problem, Problem::FieldGone { field, .. } if field.as_str() == "fax"))
            .filter(|issue| issue.at.file.ends_with("code.py"))
            .map(|issue| issue.at.line.get())
            .collect()
    };
    // The override returns what `super()` does: the core definition says.
    let calls_super = Records {
        root: returned(own(&[]), "_partner"),
        path: Vec::new(),
    };
    assert_eq!(gone_at(Some(calls_super)), [80, 81]);
    // An override whose return Pontix cannot type leaves it unknown.
    assert_eq!(gone_at(None), Vec::<u32>::new());
    // One returning other records makes the definitions disagree.
    assert_eq!(gone_at(Some(own(&[]))), Vec::<u32>::new());
}

#[test]
fn configuration_keys_that_hold_another_kind_of_value_are_reported() {
    use pontix_core::{ConfigKind, PtxCode, Severity};

    let config = |options: &str| {
        framework_of(&[
            ("odoo/__init__.py", ""),
            ("odoo/tools/__init__.py", "from .config import config\n"),
            (
                "odoo/tools/config.py",
                &format!(
                    "class configmanager:\n    def _build_cli(self):\n{options}\nconfig = configmanager()\n"
                ),
            ),
        ])
    };
    let (_old, old) = config(
        "        group.add_option('-d', '--database', dest='db_name')\n        group.add_option('--workers', dest='workers', type='int')\n        group.add_option('--pidfile', dest='pidfile')",
    );
    let (_new, new) = config(
        "        group.add_option('-d', '--database', dest='db_name', type='comma')\n        group.add_option('--workers', dest='workers', type='int')\n        group.add_option('--pidfile', dest='pidfile', type='mystery')",
    );
    let key = |key: &str, how: CodeUse, line: u32| code_ref(CodeRoot::Config, &[key], how, line);
    let code = |mut addons: Addons, framework: pontix_index::Framework| {
        addons.framework = framework;
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.code_refs = vec![
            key("db_name", CodeUse::ConfigItem, 80),
            // Same kind in both.
            key("workers", CodeUse::ConfigGet, 81),
            // Its kind in the target is not certain.
            key("pidfile", CodeUse::ConfigGet, 82),
            // Only tested: `"x" in config["db_name"]` reads the same.
            key("db_name", CodeUse::ConfigItemTested, 83),
        ];
        custom.test_refs = vec![key("db_name", CodeUse::ConfigGet, 90)];
        addons
    };
    let scan = scan(
        &code(source(), old),
        &code(target(), new),
        &[ModuleName::new("custom_sale")],
        &[],
    );
    let changed: Vec<(u32, Problem)> = in_code(scan.issues.clone())
        .into_iter()
        .filter(|issue| matches!(issue.problem, Problem::ConfigKeyKind { .. }))
        .map(|issue| (issue.at.line.get(), issue.problem))
        .collect();
    let db_name = |in_tests: bool| Problem::ConfigKeyKind {
        change: ConfigKindChange {
            key: "db_name".to_string(),
            from: ConfigKind::Text,
            to: ConfigKind::List,
        },
        in_tests,
    };
    assert_eq!(changed, [(80, db_name(false)), (90, db_name(true))]);
    let findings: Vec<(PtxCode, Severity, String)> = report(&scan)
        .findings
        .into_iter()
        .filter(|finding| finding.code == PtxCode::A105)
        .map(|finding| (finding.code, finding.severity, finding.message))
        .collect();
    assert_eq!(
        findings,
        [(
            PtxCode::A105,
            Severity::Warning,
            "The configuration key 'db_name' holds a list in 19.0, not text: code that reads it as text breaks or behaves differently.".to_string()
        )]
    );
}

#[test]
fn what_web_client_code_asks_the_orm_for_is_checked_like_python() {
    use pontix_core::{OdooVersion, PtxCode};

    let dir = tempfile::tempdir().expect("a temporary directory");
    let write = |relative: &str, content: &str| {
        let path = dir.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
        std::fs::write(path, content).expect("a file");
    };
    let manifest = |version: &str, depends: &str| {
        format!("{{'name': 'M', 'version': '{version}.1.0', 'depends': [{depends}]}}")
    };
    // 19.0 drops `old_note`, `action_old` and the whole `sale.old` model.
    for (version, list, extra) in [
        (
            "18.0",
            "18",
            "    old_note = fields.Char()\n\n    def action_old(self):\n        pass\n\n\
             class Old(models.Model):\n    _name = 'sale.old'\n",
        ),
        ("19.0", "19", ""),
    ] {
        write(
            &format!("core{list}/base/__manifest__.py"),
            &manifest(version, ""),
        );
        write(
            &format!("core{list}/sale/__manifest__.py"),
            &manifest(version, "'base'"),
        );
        write(
            &format!("core{list}/sale/__init__.py"),
            "from . import models",
        );
        write(
            &format!("core{list}/sale/models.py"),
            &format!(
                "from odoo import fields, models\n\n\
                 class Order(models.Model):\n    _name = 'sale.order'\n    name = fields.Char()\n\n    \
                 def action_keep(self):\n        pass\n{extra}"
            ),
        );
    }
    write(
        "custom/custom_web/__manifest__.py",
        &manifest("18.0", "'sale'"),
    );
    write(
        "custom/custom_web/static/src/orm.js",
        "export async function load(env) {\n\
         const orm = env.services.orm;\n\
         await orm.call(\"sale.order\", \"action_old\", [[1]]);\n\
         await orm.call(\"sale.order\", \"action_keep\", [[1]]);\n\
         await orm.searchRead(\"sale.order\", [[\"old_note\", \"!=\", false]], [\"name\", \"old_note\"]);\n\
         await orm.write(\"sale.order\", [1], { old_note: \"x\" });\n\
         await orm.call(\"sale.old\", \"anything\", []);\n\
         // Not the ORM service: nothing to check.\n\
         await this.bus.call(\"sale.old\", \"anything\");\n\
         }",
    );
    for list in ["18", "19"] {
        write(
            &format!("src{list}/odoo/models.py"),
            "class BaseModel:\n    def search(self): pass\n",
        );
    }
    let read = |list: &str, version| {
        let mut addons = pontix_index::scan(
            &[
                dir.path().join(format!("core{list}")),
                dir.path().join("custom"),
            ],
            version,
        );
        addons.framework = pontix_index::framework(&dir.path().join(format!("src{list}")));
        addons
    };
    let (source, target) = (read("18", OdooVersion::V18), read("19", OdooVersion::V19));
    let scan = scan(&source, &target, &[ModuleName::new("custom_web")], &[]);
    let mut found: Vec<(u32, String)> = in_code(scan.issues.clone())
        .into_iter()
        .map(|issue| (issue.at.line.get(), format!("{:?}", issue.problem)))
        .collect();
    found.sort();
    let lines: Vec<u32> = found.iter().map(|(line, _)| *line).collect();
    assert_eq!(lines, [3, 5, 5, 6, 7], "{found:#?}");
    let report = report(&scan);
    let codes: std::collections::BTreeSet<PtxCode> = report
        .findings
        .iter()
        .filter(|finding| finding.module.as_str() == "custom_web")
        .filter(|finding| finding.code != PtxCode::M002)
        .map(|finding| finding.code)
        .collect();
    assert!(!codes.is_empty());
    for finding in &report.findings {
        if finding.module.as_str() == "custom_web" && finding.code != PtxCode::M002 {
            assert!(
                finding
                    .locations
                    .iter()
                    .all(|at| at.file.to_string_lossy().ends_with("orm.js")),
                "{finding:?}"
            );
        }
    }
}

#[test]
fn what_a_gone_dependency_brought_in_is_not_reported_again() {
    // 19.0 merges `pay_partner` into `pay_mode`: the custom module still
    // depends on the first, whose own dependency defines `pay.mode`.
    let modules = || {
        vec![
            module("base", &[], None, vec![]),
            module(
                "pay_mode",
                &["base"],
                None,
                vec![model(
                    "pay_mode/models.py",
                    "pay.mode",
                    Inherit::Absent,
                    vec![],
                    vec![],
                )],
            ),
            module(
                "custom_pay",
                &["pay_partner"],
                None,
                vec![model(
                    "custom_pay/models.py",
                    "pay.mode",
                    extends("pay.mode"),
                    vec![],
                    vec![],
                )],
            ),
        ]
    };
    let mut before = modules();
    before.push(module("pay_partner", &["pay_mode"], None, vec![]));
    let source = addons(OdooVersion::V18, before);
    let target = addons(OdooVersion::V19, modules());
    let scan = scan(&source, &target, &[ModuleName::new("custom_pay")], &[]);
    let found: Vec<String> = scan
        .issues
        .iter()
        .map(|issue| format!("{:?}", issue.problem))
        .collect();
    assert!(
        found.iter().any(|p| p.contains("pay_partner")),
        "{found:#?}"
    );
    assert!(!found.iter().any(|p| p.contains("pay.mode")), "{found:#?}");
}

#[test]
fn a_keyword_passed_to_super_that_core_no_longer_takes_is_an_error() {
    use pontix_core::{PtxCode, Severity};

    let mut target = target();
    target.modules[1].models[0].methods[0].params = vec!["force".to_string()];
    let mut source = source();
    source.modules[1].models[0].methods[0].params = vec!["forced".to_string()];
    for addons in [&mut source, &mut target] {
        for model in &mut addons
            .modules
            .iter_mut()
            .find(|m| m.name.as_str() == "custom_sale")
            .unwrap()
            .models
        {
            for method in &mut model.methods {
                if method.name == "action_confirm" {
                    method.super_keywords = vec!["forced".to_string()];
                }
            }
        }
    }
    let report = report(&scan(
        &source,
        &target,
        &[ModuleName::new("custom_sale")],
        &[],
    ));
    let params = report
        .findings
        .iter()
        .find(|finding| finding.code == PtxCode::P402)
        .expect("the parameters finding");
    assert_eq!(params.severity, Severity::Error);
    // A TypeError, not another behavior.
    assert_eq!(params.category, pontix_core::Category::CodeBreak);
    assert!(
        params.message.contains("forced by keyword"),
        "{}",
        params.message
    );
}

#[test]
fn a_dependency_that_cannot_install_names_what_it_lacks() {
    // `mid` is there, but needs `deep`, which needs `right`, and `left`:
    // neither `right` nor `left` is in any folder. Odoo stops at `deep`;
    // both are still named.
    let modules = || {
        vec![
            module("base", &[], None, vec![]),
            module("deep", &["base", "right"], None, vec![]),
            module("mid", &["base", "deep", "left"], None, vec![]),
            module("custom_mid", &["mid"], None, vec![]),
        ]
    };
    let source = addons(OdooVersion::V18, modules());
    let target = addons(OdooVersion::V19, modules());
    let scan = scan(&source, &target, &[ModuleName::new("custom_mid")], &[]);
    let gone: Vec<&Problem> = scan
        .issues
        .iter()
        .map(|issue| &issue.problem)
        .filter(|problem| matches!(problem, Problem::DependencyGone { .. }))
        .collect();
    assert_eq!(
        gone,
        [&Problem::DependencyGone {
            dependency: ModuleName::new("mid"),
            renamed: None,
            missing: vec![ModuleName::new("left"), ModuleName::new("right")],
        }]
    );
}

#[test]
fn a_changed_body_with_renamed_parameters_is_one_finding_pointing_at_the_change() {
    // `sale` renames the parameter only; `sale_extra` changes the body.
    let hook = |file: &str, param: &str, fingerprint: u64, line: u32| {
        method(file, "_hook", &[param], fingerprint, line)
    };
    let core = |version: OdooVersion, param: &str, extra: u64, line: u32| {
        addons(
            version,
            vec![
                module("base", &[], None, source().modules[0].models.clone()),
                module(
                    "sale",
                    &["base"],
                    None,
                    vec![model(
                        "sale/models.py",
                        "sale.order",
                        Inherit::Absent,
                        vec![],
                        vec![hook("sale/models.py", param, 1, line)],
                    )],
                ),
                module(
                    "sale_extra",
                    &["sale"],
                    None,
                    vec![model(
                        "sale_extra/models.py",
                        "sale.order",
                        extends("sale.order"),
                        vec![],
                        vec![hook("sale_extra/models.py", param, extra, line + 10)],
                    )],
                ),
                module(
                    "custom_hook",
                    &["sale_extra"],
                    None,
                    vec![model(
                        "custom_hook/models.py",
                        "sale.order",
                        extends("sale.order"),
                        vec![],
                        vec![MethodDef {
                            calls_super: true,
                            ..hook("custom_hook/models.py", "vals", 9, 4)
                        }],
                    )],
                ),
            ],
        )
    };
    let scan = scan(
        &core(OdooVersion::V18, "vals", 5, 10),
        &core(OdooVersion::V19, "vals_list", 6, 12),
        &[ModuleName::new("custom_hook")],
        &[],
    );
    let found: Vec<(&Problem, Option<String>, Option<String>)> = scan
        .issues
        .iter()
        .filter(|issue| issue.module.as_str() == "custom_hook")
        .map(|issue| {
            let place = |at: &Option<Location>| {
                at.as_ref()
                    .map(|at| format!("{}:{}", at.file.display(), at.line))
            };
            (
                &issue.problem,
                place(&issue.evidence.before),
                place(&issue.evidence.after),
            )
        })
        .collect();
    assert_eq!(
        found,
        [(
            &Problem::OverriddenMethodBody {
                model: name("sale.order"),
                method: "_hook".to_string(),
                calls_super: true,
                renamed_params: Some((vec!["vals".to_string()], vec!["vals_list".to_string()])),
            },
            Some("sale_extra/models.py:20".to_string()),
            Some("sale_extra/models.py:22".to_string()),
        )]
    );
}

#[test]
fn a_gone_dependency_names_the_module_that_continues_it() {
    // `old_timer` is gone in 19; `new_timer`, which nothing installs, defines
    // the same model and field. `other` declares a field of that name with
    // another type: not the same field.
    let timer = |file: &str| {
        vec![
            model(file, "timer.switch", Inherit::Absent, vec![], vec![]),
            model(
                file,
                "res.partner",
                extends("res.partner"),
                vec![field(
                    file,
                    "timer_id",
                    FieldType::Many2one,
                    Some("timer.switch"),
                    5,
                )],
                vec![],
            ),
        ]
    };
    let base = || module("base", &[], None, source().modules[0].models.clone());
    let source = addons(
        OdooVersion::V18,
        vec![
            base(),
            module("old_timer", &["base"], None, timer("old_timer/models.py")),
            module("custom_timer", &["old_timer"], None, vec![]),
        ],
    );
    let target = addons(
        OdooVersion::V19,
        vec![
            base(),
            module("new_timer", &["base"], None, timer("new_timer/models.py")),
            module(
                "other",
                &["base"],
                None,
                vec![model(
                    "other/models.py",
                    "res.partner",
                    extends("res.partner"),
                    vec![field(
                        "other/models.py",
                        "timer_id",
                        FieldType::Char,
                        None,
                        3,
                    )],
                    vec![],
                )],
            ),
            module("custom_timer", &["old_timer"], None, vec![]),
        ],
    );
    let scan = scan(&source, &target, &[ModuleName::new("custom_timer")], &[]);
    let gone: Vec<&Problem> = scan
        .issues
        .iter()
        .map(|issue| &issue.problem)
        .filter(|problem| matches!(problem, Problem::DependencyGone { .. }))
        .collect();
    assert_eq!(
        gone,
        [&Problem::DependencyGone {
            dependency: ModuleName::new("old_timer"),
            renamed: Some(Renamed {
                to: ModuleName::new("new_timer"),
                confidence: Confidence::High,
            }),
            missing: Vec::new(),
        }]
    );

    // One shared definition is too little to name a module.
    let mut lone = target.clone();
    lone.modules
        .retain(|module| module.name.as_str() != "new_timer");
    lone.modules.push(module(
        "half_timer",
        &["base"],
        None,
        vec![model(
            "half_timer/models.py",
            "timer.switch",
            Inherit::Absent,
            vec![],
            vec![],
        )],
    ));
    let lonely = super::scan(&source, &lone, &[ModuleName::new("custom_timer")], &[]);
    assert!(lonely.issues.iter().any(|issue| matches!(
        &issue.problem,
        Problem::DependencyGone { renamed: None, .. }
    )));
}

#[test]
fn a_mixin_may_depend_on_fields_of_the_models_inheriting_it() {
    const FILE: &str = "custom_mix/models.py";
    let mut compute = method(FILE, "_compute_total", &[], 3, 10);
    compute.field_paths = vec![FieldPaths {
        decorator: ApiDecorator::Depends,
        paths: vec!["secondary_uom_id".to_string()],
        location: at(FILE, 9),
    }];
    let class = |base: ModelBase, name: &str| ModelDef {
        base,
        ..model(FILE, name, Inherit::Absent, vec![], vec![compute.clone()])
    };
    let modules = || {
        vec![
            module("base", &[], None, vec![]),
            module(
                "custom_mix",
                &["base"],
                None,
                vec![
                    class(ModelBase::Abstract, "custom.mixin"),
                    class(ModelBase::Model, "custom.thing"),
                ],
            ),
        ]
    };
    let source = addons(OdooVersion::V18, modules());
    let target = addons(OdooVersion::V19, modules());
    let scan = scan(&source, &target, &[ModuleName::new("custom_mix")], &[]);
    let gone: Vec<&ModelName> = scan
        .issues
        .iter()
        .filter_map(|issue| match &issue.problem {
            Problem::FieldGone { model, .. } => Some(model),
            _ => None,
        })
        .collect();
    // The mixin is left alone; a model naming a field it lacks is not.
    assert_eq!(gone, [&ModelName::new("custom.thing")]);
}

#[test]
fn core_calling_an_override_with_a_keyword_it_lacks_is_an_error() {
    use pontix_core::{PtxCode, Severity};

    let core_sale = |addons: &mut Addons| {
        addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "sale")
            .expect("core sale")
            .models[0]
            .methods
            .iter_mut()
            .find(|method| method.name == "action_confirm")
            .expect("core action_confirm")
            .params = vec!["force".to_string()];
    };
    let source = source();
    let mut target = target();
    core_sale(&mut target);
    let p402 = |target: &Addons| {
        report(&scan(
            &source,
            target,
            &[ModuleName::new("custom_sale")],
            &[],
        ))
        .findings
        .into_iter()
        .find(|finding| finding.code == PtxCode::P402)
        .expect("the parameters finding")
    };
    // Core only adding the parameter: the override still works.
    assert_eq!(p402(&target).severity, Severity::Warning);
    // Core calling it with that keyword: the override raises TypeError.
    target.modules[1].models[0].methods[0]
        .keyword_calls
        .push(("action_confirm".to_string(), "force".to_string()));
    let finding = p402(&target);
    assert_eq!(finding.severity, Severity::Error);
    assert!(
        finding
            .message
            .contains("core calls it with force by keyword"),
        "{}",
        finding.message
    );
    // Its logic changing too is said in the same finding, not in a P403.
    target.modules[1].models[0].methods[0].fingerprint += 1;
    let found = report(&scan(
        &source,
        &target,
        &[ModuleName::new("custom_sale")],
        &[],
    ))
    .findings;
    let action_confirm = |code: PtxCode| {
        found
            .iter()
            .filter(|finding| {
                finding.code == code && finding.subject == "sale.order.action_confirm"
            })
            .count()
    };
    assert_eq!(action_confirm(PtxCode::P403), 0);
    let finding = p402(&target);
    assert!(
        finding.message.ends_with(
            "The core logic it extends changed too: check its behavior once it is fixed."
        ),
        "{}",
        finding.message
    );
}

#[test]
fn decimal_precisions_gone_from_the_target_are_reported_with_the_same_record() {
    use pontix_core::{Precision, PtxCode};

    let precision = |id: &str, name: &str, file: &str| Precision {
        id: Some(id.to_string()),
        name: name.to_string(),
        location: at(file, 5),
    };
    let declare = |addons: &mut Addons, module: &str, precisions: Vec<Precision>| {
        let module = addons
            .modules
            .iter_mut()
            .find(|found| found.name.as_str() == module)
            .expect("the module");
        let mut file = data(&format!("{}/data.xml", module.name), vec![], vec![]);
        file.1.precisions = precisions;
        module.data.push(file);
    };
    let (mut source, mut target) = (source(), target());
    declare(
        &mut source,
        "sale",
        vec![
            precision("decimal_uom", "Product Unit of Measure", "sale/data.xml"),
            precision("decimal_price", "Product Price", "sale/data.xml"),
        ],
    );
    // The record moved to `base` and was renamed.
    declare(
        &mut target,
        "base",
        vec![precision("decimal_uom", "Product Unit", "base/data.xml")],
    );
    declare(
        &mut target,
        "sale",
        vec![precision("decimal_price", "Product Price", "sale/data.xml")],
    );
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.precision_refs = [
            ("Product Unit of Measure", 10),
            ("Product Price", 11),
            ("Only Mine", 12),
        ]
        .into_iter()
        .map(|(name, line)| (name.to_string(), at("custom_sale/models.py", line)))
        .collect();
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let found: Vec<(&Problem, u32)> = scan
        .issues
        .iter()
        .filter(|issue| matches!(issue.problem, Problem::PrecisionGone { .. }))
        .map(|issue| (&issue.problem, issue.at.line.get()))
        .collect();
    assert_eq!(
        found,
        [(
            &Problem::PrecisionGone {
                name: "Product Unit of Measure".to_string(),
                renamed: Some(("base.decimal_uom".to_string(), "Product Unit".to_string())),
            },
            10
        )]
    );
    let finding = report(&scan)
        .findings
        .into_iter()
        .find(|finding| finding.code == PtxCode::D904)
        .expect("a D904 finding");
    assert_eq!(finding.severity, Severity::Warning);
    assert_eq!(
        finding.message,
        "Decimal precision 'Product Unit of Measure' does not exist in 19.0: Odoo rounds with 2 digits instead, without a warning. Record base.decimal_uom, which has the same id, is named 'Product Unit' there."
    );
}

#[test]
fn records_a_framework_function_returns_are_followed() {
    let tests = (
        "odoo/tests/common.py",
        "def new_test_user(env, login=''):\n    return env['res.partner'].with_context().create({'name': login})\n\
         def helper(env):\n    return 1\n",
    );
    let files = [
        ("odoo/__init__.py", ""),
        ("odoo/tests/__init__.py", "from .common import *\n"),
        tests,
    ];
    let (_old, old) = framework_of(&files);
    let (_new, new) = framework_of(&files);
    let code = |mut addons: Addons, framework: pontix_index::Framework| {
        addons.framework = framework;
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.test_refs = vec![
            // `cls.user = new_test_user(cls.env)` then `cls.user.fax`.
            code_ref(
                CodeRoot::Called("odoo.tests.new_test_user".to_string()),
                &["fax"],
                CodeUse::Attribute,
                95,
            ),
            // What `helper` returns is not records.
            code_ref(
                CodeRoot::Called("odoo.tests.helper".to_string()),
                &["fax"],
                CodeUse::Attribute,
                96,
            ),
        ];
        addons
    };
    let scan = scan(
        &code(source(), old),
        &code(target(), new),
        &[ModuleName::new("custom_sale")],
        &[],
    );
    let found: Vec<(u32, &Problem)> = scan
        .issues
        .iter()
        .filter(|issue| issue.at.file.ends_with("code.py"))
        .map(|issue| (issue.at.line.get(), &issue.problem))
        .collect();
    assert!(
        matches!(found.as_slice(), [(95, Problem::FieldGone { model, field, .. })]
            if model.as_str() == "res.partner" && field.as_str() == "fax"),
        "{found:?}"
    );
}

#[test]
fn records_of_inherits_models_name_their_parent_record() {
    const DATA: &str = "sale/data/sale_data.xml";
    const MINE: &str = "custom_sale/data/data.xml";
    let record = |id: &str, fields: Vec<(FieldName, Location)>, line| pontix_core::Record {
        id: Some(id.to_string()),
        model: name("sale.order"),
        fields,
        view: None,
        location: at(DATA, line),
    };
    let (mut source, mut target) = (source(), target());
    for addons in [&mut source, &mut target] {
        let sale = &mut addons.modules[1];
        let order = sale
            .models
            .iter_mut()
            .find(|def| {
                def.name
                    .as_ref()
                    .is_some_and(|n| n.as_str() == "sale.order")
            })
            .expect("sale.order");
        order.inherits = vec![pontix_core::Delegation {
            parent: name("res.partner"),
            field: FieldName::new("partner_id"),
        }];
        // Odoo names the partner it creates for `order_new`; `order_linked`
        // sets its partner, so no partner is created for it, and neither
        // for `order_twice`, whose second declaration only updates it.
        let partner = |line| vec![(FieldName::new("partner_id"), at(DATA, line))];
        sale.data = vec![data(
            DATA,
            vec![
                record("order_new", vec![], 2),
                record("order_linked", partner(4), 3),
                record("order_twice", partner(6), 5),
                record("order_twice", vec![], 7),
            ],
            vec![],
        )];
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        // An update of the dependency's record names no parent either.
        let update = pontix_core::Record {
            id: Some("sale.order_linked".to_string()),
            model: name("sale.order"),
            fields: Vec::new(),
            view: None,
            location: at(MINE, 2),
        };
        custom.data = vec![data(
            MINE,
            vec![update],
            vec![
                reference(MINE, "sale.order_new_res_partner", RefKind::Ref, 4),
                reference(MINE, "sale.order_linked_res_partner", RefKind::Ref, 5),
                reference(MINE, "sale.order_twice_res_partner", RefKind::Ref, 6),
            ],
        )];
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let gone: Vec<&str> = scan
        .issues
        .iter()
        .filter_map(|issue| match &issue.problem {
            Problem::RecordGone { xmlid, .. } => Some(xmlid.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        gone,
        [
            "sale.order_linked_res_partner",
            "sale.order_twice_res_partner"
        ]
    );
}

#[test]
fn server_action_code_is_checked_as_records_of_its_model() {
    const MINE: &str = "custom_sale/data/actions.xml";
    let mut source = source();
    let mut target = target();
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        let mut file = data(MINE, vec![], vec![]);
        file.1.server_code = vec![
            pontix_core::ServerCode {
                model: Some("base.model_res_partner".to_string()),
                code:
                    "\n        for partner in records:\n            partner.write({'fax': '1'})\n"
                        .to_string(),
                location: at(MINE, 6),
            },
            // A model Pontix cannot tell: its code is left alone.
            pontix_core::ServerCode {
                model: Some("model_unknown".to_string()),
                code: "records.write({'fax': '1'})".to_string(),
                location: at(MINE, 12),
            },
        ];
        custom.data = vec![file];
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let lines: Vec<u32> = scan
        .issues
        .iter()
        .filter(|issue| *issue.at.file == *std::path::Path::new(MINE))
        .map(|issue| issue.at.line.get())
        .collect();
    assert_eq!(lines, [8]);
}

#[test]
fn qweb_directives_the_target_no_longer_compiles_are_reported() {
    let file = "base/models/ir_qweb.py";
    let directives = |names: &[&str]| {
        model(
            file,
            "ir.qweb",
            Inherit::Absent,
            vec![],
            names
                .iter()
                .enumerate()
                .map(|(n, name)| method(file, name, &["self"], 1, 10 + n as u32))
                .collect(),
        )
    };
    let xml = |file: &str, body: &str| {
        let parsed = pontix_parsers::parse_xml(file.as_ref(), &format!("<odoo>{body}</odoo>"));
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        (PathBuf::from(file), parsed.data)
    };
    let mine = xml(
        "custom_sale/report.xml",
        "<template id='report_mine'>\n<div t-foreach='docs' t-as='doc'>\n<span t-esc='doc.name'/>\n<span t-out='doc.ref' t-esc='x'/>\n</div>\n</template>\n\
         <template id='report_more' inherit_id='sale.report_saleorder'>\n\
         <span t-esc='doc.name' position='attributes'>\n<attribute name='t-esc'>doc.ref</attribute>\n<attribute name='t-raw'/>\n</span>\n\
         <xpath expr=\"//span[@t-esc='doc.ref']\" position='after'>\n<b t-esc='doc.note'/>\n</xpath>\n\
         </template>\n\
         <record id='view_kanban' model='ir.ui.view'><field name='model'>sale.order</field><field name='arch' type='xml'>\
         <kanban><templates><t t-name='card'><span t-esc='record.name.value'/></t></templates></kanban>\
         </field></record>",
    );
    let theirs = xml(
        "sale/report.xml",
        "<template id='report_saleorder'><span t-esc='doc.name'/></template>",
    );
    let (mut source, mut target) = (source(), target());
    for (addons, methods) in [
        (
            &mut source,
            &[
                "_compile_directive_esc",
                "_compile_directive_raw",
                "_compile_directive_out",
                "_compile_directive_foreach",
            ][..],
        ),
        (
            &mut target,
            &["_compile_directive_out", "_compile_directive_foreach"][..],
        ),
    ] {
        addons.modules[0].models.push(directives(methods));
        addons.modules[1].data = vec![theirs.clone()];
        addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module")
            .data = vec![mine.clone()];
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let mut gone: Vec<(String, u32)> = scan
        .issues
        .iter()
        .filter_map(|issue| match &issue.problem {
            Problem::QwebDirectiveGone { directive } => {
                assert_eq!(
                    issue.evidence.before.as_ref().map(|at| at.line.get()),
                    Some(10)
                );
                Some((directive.clone(), issue.at.line.get()))
            }
            _ => None,
        })
        .collect();
    gone.sort();
    // t-as has no method of its own, and t-out and t-foreach are still
    // compiled. The locator's t-esc only matches, removing t-raw is fine, and
    // the web client renders the kanban view, not ir.qweb.
    let esc = |line| ("esc".to_string(), line);
    assert_eq!(gone, [esc(3), esc(4), esc(9), esc(13)]);
}

#[test]
fn owl_3_refuses_static_props_and_removed_directives() {
    use pontix_core::{OdooVersion, PtxCode};

    let dir = tempfile::tempdir().expect("a temporary directory");
    let write = |relative: &str, content: &str| {
        let path = dir.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
        std::fs::write(path, content).expect("a file");
    };
    let manifest = |version: &str, depends: &str| {
        format!("{{'name': 'M', 'version': '{version}.1.0', 'depends': [{depends}]}}")
    };
    for (version, list) in [("19.0", "19"), ("20.0", "20")] {
        write(
            &format!("core{list}/base/__manifest__.py"),
            &manifest(version, ""),
        );
        write(
            &format!("core{list}/web/__manifest__.py"),
            &manifest(version, "'base'"),
        );
        write(
            &format!("core{list}/web/static/src/fields/char.js"),
            "import { Component } from \"@odoo/owl\";\nexport class CharField extends Component {}",
        );
    }
    write(
        "custom/custom_web/__manifest__.py",
        &manifest("19.0", "'web'"),
    );
    write(
        "custom/custom_web/static/src/fields.js",
        "import { Component } from \"@odoo/owl\";\n\
         import { CharField } from \"@web/fields/char\";\n\
         export class Own extends Component {\n\
         \x20   static template = \"custom_web.Own\";\n\
         \x20   static props = {};\n\
         }\n\
         export class Char extends CharField {\n\
         \x20   static defaultProps = {};\n\
         \x20   static props = { ...CharField.props };\n\
         }\n\
         export class Plain {\n\
         \x20   static props = {};\n\
         }\n\
         class Later extends Component {}\n\
         Later.props = {};\n\
         CharField.defaultProps = {};\n\
         CharField.template = \"x\";",
    );
    write(
        "custom/custom_web/static/src/own.xml",
        "<templates><t t-name=\"custom_web.Own\">\n<div t-raw=\"html\"/>\n<span t-out=\"text\"/>\n</t></templates>",
    );
    let source = pontix_index::scan(
        &[dir.path().join("core19"), dir.path().join("custom")],
        OdooVersion::V19,
    );
    let target = pontix_index::scan(
        &[dir.path().join("core20"), dir.path().join("custom")],
        OdooVersion::V20,
    );
    let scan = scan(&source, &target, &[ModuleName::new("custom_web")], &[]);
    let report = report(&scan);
    let mut found: Vec<(PtxCode, String, u32)> = report
        .findings
        .iter()
        .filter(|finding| finding.code.as_str().starts_with("PTX-J"))
        .map(|finding| {
            (
                finding.code,
                finding.subject.clone(),
                finding.locations[0].line.get(),
            )
        })
        .collect();
    found.sort();
    // `Plain` is no component, and `t-out` stays.
    assert_eq!(
        found,
        [
            (PtxCode::J203, "t-raw".to_string(), 2),
            (PtxCode::J302, "Char props defaultProps".to_string(), 9),
            (PtxCode::J302, "CharField defaultProps".to_string(), 16),
            (PtxCode::J302, "Later props".to_string(), 15),
            (PtxCode::J302, "Own props".to_string(), 5),
        ]
    );
}

#[test]
fn an_override_new_base_model_parameters_break_is_reported() {
    use pontix_core::{PtxCode, Severity};

    let base_model = |name_search: &str, search: &str| {
        framework_of(&[
            ("odoo/__init__.py", ""),
            (
                "odoo/orm/models.py",
                &format!(
                    "class BaseModel:\n    def name_search(self, name, {name_search}): pass\n    def _search(self, domain, {search}): pass\n    def default_get(self, {name_search}): pass\n"
                ),
            ),
        ])
    };
    let (_old, old) = base_model("args", "order");
    let (_new, new) = base_model("domain", "order, *, bypass_access=False");
    let (mut source, mut target) = (source(), target());
    source.framework = old;
    target.framework = new;
    let method = |name: &str, params: &[&str], line: u32| MethodDef {
        calls_super: true,
        ..method("custom_sale/names.py", name, params, 1, line)
    };
    let own = model(
        "custom_sale/names.py",
        "custom.names",
        Inherit::Absent,
        vec![],
        vec![
            MethodDef {
                super_keywords: vec!["args".to_string()],
                ..method("name_search", &["name", "args"], 10)
            },
            method("_search", &["domain", "order"], 11),
            // Renamed too, but nothing passes it by keyword.
            method("default_get", &["args"], 12),
        ],
    );
    let takes_any = model(
        "custom_sale/names.py",
        "custom.any",
        Inherit::Absent,
        vec![],
        vec![method("_search", &["domain", "**kwargs"], 20)],
    );
    for addons in [&mut source, &mut target] {
        let custom = addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module");
        custom.models.extend([own.clone(), takes_any.clone()]);
        // On a core model that does not override it, too. It lacks `order` in
        // both versions, which the upgrade does not change.
        custom.models[0]
            .methods
            .push(method("_search", &["domain"], 30));
    }
    // What core passes by keyword.
    target.modules[1].models[0].methods[0].keyword_calls = [
        ("name_search", "domain"),
        ("_search", "bypass_access"),
        ("_search", "order"),
    ]
    .map(|(called, keyword)| (called.to_string(), keyword.to_string()))
    .to_vec();
    let mut found: Vec<_> = report(&scan(
        &source,
        &target,
        &[ModuleName::new("custom_sale")],
        &[],
    ))
    .findings
    .into_iter()
    // The fixture's own change of a core method is another test's.
    .filter(|finding| finding.code == PtxCode::P402 && !finding.subject.ends_with("action_confirm"))
    .map(|finding| {
        assert_eq!(finding.severity, Severity::Error);
        let (_, what) = finding.message.split_once("): ").expect("what breaks");
        (finding.subject, what.to_string())
    })
    .collect();
    found.sort();
    let new_keyword = |name: &str| {
        format!(
            "19.0 core calls it with {name} by keyword, which the override does not take: TypeError."
        )
    };
    assert_eq!(
        found,
        [
            (
                "custom.names._search".to_string(),
                new_keyword("bypass_access")
            ),
            (
                "custom.names.name_search".to_string(),
                format!(
                    "super() is passed args by keyword and raises TypeError; {}",
                    new_keyword("domain")
                )
            ),
            (
                "sale.order._search".to_string(),
                new_keyword("bypass_access")
            ),
        ]
    );
}

#[test]
fn base_model_names_the_target_no_longer_reads_are_reported() {
    let (_old, old) = framework_of(&[
        ("odoo/__init__.py", ""),
        (
            "odoo/orm/models.py",
            "class BaseModel:\n    _order = 'id'\n    _table_query = None\n    _table_sql_hint = None\n    _sql_constraints = []\n    _moved = 1\n    def _gone_hook(self): pass\n    def _check_recursion(self): pass\n",
        ),
    ]);
    let (_new, new) = framework_of(&[
        ("odoo/__init__.py", ""),
        (
            "odoo/orm/models.py",
            "class BaseModel:\n    _order = 'id'\nclass TransientModel(BaseModel):\n    _moved = 1\n",
        ),
    ]);
    let (mut source, mut target) = (source(), target());
    source.framework = old;
    target.framework = new;
    let mut view = model(
        "custom_sale/report.py",
        "custom.view",
        Inherit::Absent,
        vec![],
        vec![
            MethodDef {
                calls_super: true,
                ..method("custom_sale/report.py", "_gone_hook", &["self"], 1, 13)
            },
            method(
                "custom_sale/report.py",
                "_check_recursion",
                &["self"],
                2,
                15,
            ),
            method("custom_sale/report.py", "_table_sql_hint", &["self"], 3, 17),
        ],
    );
    view.attributes = vec![
        ("_order".to_string(), at("custom_sale/report.py", 10)),
        ("_table_query".to_string(), at("custom_sale/report.py", 11)),
        (
            "_sql_constraints".to_string(),
            at("custom_sale/report.py", 12),
        ),
        ("_moved".to_string(), at("custom_sale/report.py", 14)),
    ];
    view.base = ModelBase::Transient;
    for addons in [&mut source, &mut target] {
        addons
            .modules
            .iter_mut()
            .find(|module| module.name.as_str() == "custom_sale")
            .expect("the custom module")
            .models
            .push(view.clone());
    }
    let scan = scan(&source, &target, &[ModuleName::new("custom_sale")], &[]);
    let mut gone: Vec<(String, u32)> = scan
        .issues
        .iter()
        .filter_map(|issue| match &issue.problem {
            Problem::ApiGone {
                api,
                how: ApiUse::Define(model),
            } => {
                assert_eq!(model.as_str(), "custom.view");
                Some((api.clone(), issue.at.line.get()))
            }
            Problem::OverriddenMethodGone {
                model,
                method,
                calls_super: true,
            } if model.as_str() == "custom.view" => {
                Some((format!("{model}.{method}"), issue.at.line.get()))
            }
            _ => None,
        })
        .collect();
    gone.sort();
    // `_order` stays, `_moved` moved to the transient models' class,
    // `_sql_constraints` is PTX-M104's, a property over a
    // value counts as setting it, and an override of a method that does not
    // call super() may be the module's own.
    assert_eq!(
        gone,
        [
            ("BaseModel._table_query".to_string(), 11),
            ("BaseModel._table_sql_hint".to_string(), 17),
            ("custom.view._gone_hook".to_string(), 13),
        ]
    );
}

#[test]
fn manifest_assets_that_need_what_the_target_no_longer_has() {
    use pontix_core::{OdooVersion, PtxCode};

    let dir = tempfile::tempdir().expect("a temporary directory");
    let write = |relative: &str, content: &str| {
        let path = dir.path().join(relative);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
        std::fs::write(path, content).expect("a file");
    };
    for (list, version, files, bundles) in [
        (
            "19",
            "19.0",
            &["a.js", "old.js", "old.scss", "old.txt", "keep.scss"][..],
            "'web.assets_backend': ['web/static/src/a.js'], 'web.old_tests': []",
        ),
        (
            "20",
            "20.0",
            &["a.js", "keep.scss"][..],
            "'web.assets_backend': ['web/static/src/a.js']",
        ),
    ] {
        write(
            &format!("core{list}/base/__manifest__.py"),
            &format!("{{'name': 'B', 'version': '{version}.1.0'}}"),
        );
        write(
            &format!("core{list}/web/__manifest__.py"),
            &format!(
                "{{'name': 'W', 'version': '{version}.1.0', 'depends': ['base'], 'assets': {{{bundles}}}}}"
            ),
        );
        for file in files {
            write(&format!("core{list}/web/static/src/{file}"), "");
        }
    }
    write(
        "custom/custom_ui/__manifest__.py",
        "{'name': 'C', 'version': '19.0.1.0.0', 'depends': ['web'], 'assets': {\n\
         'web.assets_backend': [\n\
         ('after', 'web/static/src/old.js', 'custom_ui/static/src/x.js'),\n\
         ('before', '/web/static/src/old.scss', 'custom_ui/static/src/x.scss'),\n\
         ('replace', 'web/static/src/keep.scss', 'custom_ui/static/src/y.scss'),\n\
         ('after', 'web/static/src/old.txt', 'custom_ui/static/src/z.js'),\n\
         ('remove', 'web/static/src/old.js'),\n\
         ('remove', 'web/static/src/**/old*.js'),\n\
         'web/static/src/old.scss',\n\
         ('prepend', 'web/static/src/a.js'),\n\
         ('include', 'web.old_tests'),\n\
         ('include', 'web.assets_backend'),\n\
         ('after', 'other_addon/static/src/gone.js', 'custom_ui/static/src/w.js'),\n\
         ('after', 'custom_ui/static/src/x.js', 'custom_ui/static/src/v.js'),\n\
         'https://cdn.example.com/lib.js',\n\
         ('replace', 'web/static/src/old.js'),\n\
         ('after', 'web/static/src/old.js', 'x', 'y'),\n\
         ('unknown', 'web/static/src/old.js'),\n\
         ],\n\
         'web.old_tests': ['custom_ui/static/tests/t.js'],\n\
         'custom_ui.own': True,\n\
         }}",
    );
    write(
        "odd/odd_ui/__manifest__.py",
        "{'name': 'O', 'version': '19.0.1.0.0', 'depends': ['web'], 'assets': True}",
    );
    let source = pontix_index::scan(
        &[
            dir.path().join("core19"),
            dir.path().join("custom"),
            dir.path().join("odd"),
        ],
        OdooVersion::V19,
    );
    let target = pontix_index::scan(
        &[
            dir.path().join("core20"),
            dir.path().join("custom"),
            dir.path().join("odd"),
        ],
        OdooVersion::V20,
    );
    let modules = [ModuleName::new("custom_ui"), ModuleName::new("odd_ui")];
    let scan = scan(&source, &target, &modules, &[]);
    let report = report(&scan);
    let mut found: Vec<(PtxCode, String, u32)> = report
        .findings
        .iter()
        .filter(|finding| finding.code.as_str().starts_with("PTX-J4"))
        .flat_map(|finding| {
            finding
                .locations
                .iter()
                .map(|at| (finding.code, finding.subject.clone(), at.line.get()))
        })
        .collect();
    found.sort();
    // The replaced keep.scss stays, old.txt is no asset, the glob and the
    // URL are not followed, other_addon is unknown, custom_ui is the
    // module's own, a malformed entry is left out, and `assets: True` is
    // not read.
    assert_eq!(
        found,
        [
            (
                PtxCode::J401,
                "web.assets_backend /web/static/src/old.scss".to_string(),
                4
            ),
            (
                PtxCode::J401,
                "web.assets_backend web/static/src/old.js".to_string(),
                3
            ),
            (
                PtxCode::J401,
                "web.assets_backend web/static/src/old.js".to_string(),
                7
            ),
            (
                PtxCode::J402,
                "web.assets_backend web/static/src/old.scss".to_string(),
                9
            ),
            (PtxCode::J402, "web.old_tests".to_string(), 11),
            (PtxCode::J402, "web.old_tests".to_string(), 20),
        ]
    );
    // Nothing else about the manifests changes.
    assert!(
        report
            .findings
            .iter()
            .all(|finding| finding.code != PtxCode::M005)
    );
}

/// The same custom module on both versions, with `fields` on `custom.thing`,
/// and a core where `sale.old` is merged into `sale.kept` and `sale.before`
/// renamed to `sale.after`.
fn gone_models(fields: Vec<FieldDef>) -> Report {
    const FILE: &str = "sale/models.py";
    const CUSTOM: &str = "custom_sale/models.py";
    let to = |name: &str, comodel: &str, line| {
        field(FILE, name, FieldType::Many2one, Some(comodel), line)
    };
    let shared = || {
        ["code", "weight", "height"]
            .map(|name| field(FILE, name, FieldType::Char, None, 90))
            .to_vec()
    };
    let core = |version: OdooVersion, pointed: &str, shared_model: &str| {
        let mut models = vec![
            model(FILE, "sale.kept", Inherit::Absent, vec![], vec![]),
            model(FILE, shared_model, Inherit::Absent, shared(), vec![]),
        ];
        // Fields core pointed at the old model point at the kept one now.
        for name in ["sale.a", "sale.b", "sale.c"] {
            models.push(model(
                FILE,
                name,
                Inherit::Absent,
                vec![to("old_id", pointed, 10), to("mine", "sale.kept", 11)],
                vec![],
            ));
        }
        if version == OdooVersion::V18 {
            models.push(model(FILE, "sale.old", Inherit::Absent, vec![], vec![]));
            models.push(model(FILE, "sale.dropped", Inherit::Absent, vec![], vec![]));
        }
        module("sale", &["base"], None, models)
    };
    let base = || module("base", &[], None, vec![]);
    // A dependency nobody ported yet: its models may still come back.
    let addon = || {
        let thing = model(
            "old_addon/models.py",
            "old_addon.thing",
            Inherit::Absent,
            vec![],
            vec![],
        );
        module("old_addon", &["base"], None, vec![thing])
    };
    let custom = || {
        module(
            "custom_sale",
            &["sale", "old_addon"],
            Some("18.0.1.0.0"),
            vec![
                model(
                    CUSTOM,
                    "custom.thing",
                    Inherit::Absent,
                    fields.clone(),
                    vec![],
                ),
                ModelDef {
                    base: ModelBase::Transient,
                    ..model(
                        CUSTOM,
                        "custom.wizard",
                        Inherit::Absent,
                        vec![to("old_id", "sale.old", 80)],
                        vec![],
                    )
                },
                // A core field declared again: core's data.
                model(
                    CUSTOM,
                    "sale.a",
                    extends("sale.a"),
                    vec![to("old_id", "sale.old", 81)],
                    vec![],
                ),
            ],
        )
    };
    report(&scan(
        &addons(
            OdooVersion::V18,
            vec![
                base(),
                core(OdooVersion::V18, "sale.old", "sale.before"),
                addon(),
                custom(),
            ],
        ),
        &addons(
            OdooVersion::V19,
            vec![
                base(),
                core(OdooVersion::V19, "sale.kept", "sale.after"),
                custom(),
            ],
        ),
        &[ModuleName::new("custom_sale")],
        &[],
    ))
}

#[test]
fn stored_relations_to_a_model_that_is_gone_hold_ids_of_it() {
    use pontix_core::{Category, PtxCode, Severity};

    const FILE: &str = "custom_sale/models.py";
    let to = |name: &str, field_type, comodel: &str, attrs, params: &[&str], line| FieldDef {
        attrs,
        params: params
            .iter()
            .map(|param| (param.to_string(), at(FILE, line)))
            .collect(),
        ..field(FILE, name, field_type, Some(comodel), line)
    };
    let plain = FieldAttrs::default;
    let computed = |store| FieldAttrs {
        compute: Written::Value("_compute_it".to_string()),
        store,
        ..FieldAttrs::default()
    };
    let stored = || computed(Written::Value(true));
    let related = FieldAttrs {
        related: Written::Value("a_id.old_id".to_string()),
        store: Written::Value(true),
        ..FieldAttrs::default()
    };
    use FieldType::{Many2many, Many2one, One2many};
    let report = gone_models(vec![
        to("merged_id", Many2one, "sale.old", plain(), &[], 20),
        to("merged_ids", Many2many, "sale.old", plain(), &[], 21),
        to("dropped_id", Many2one, "sale.dropped", plain(), &[], 22),
        to(
            "chosen_id",
            Many2one,
            "sale.old",
            stored(),
            &["readonly"],
            23,
        ),
        to("renamed_id", Many2one, "sale.before", plain(), &[], 24),
        // These hold nothing, are worked out again, or point at a model that
        // is still there or may come back with its module.
        to("lines", One2many, "sale.old", plain(), &[], 31),
        to(
            "shown_id",
            Many2one,
            "sale.old",
            computed(Written::Absent),
            &[],
            32,
        ),
        to("computed_id", Many2one, "sale.old", stored(), &[], 33),
        to("related_id", Many2one, "sale.old", related, &[], 34),
        to("kept_id", Many2one, "sale.kept", plain(), &[], 35),
        to("addon_id", Many2one, "old_addon.thing", plain(), &[], 36),
    ]);
    let found: Vec<(&str, Severity, Option<&str>)> = report
        .findings
        .iter()
        .filter(|finding| finding.code == PtxCode::D905)
        .map(|finding| {
            assert_eq!(finding.category, Category::DataRisk);
            (
                finding.subject.as_str(),
                finding.severity,
                finding
                    .suggestion
                    .as_ref()
                    .map(|suggestion| suggestion.rename_to.as_str()),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            ("custom.thing.chosen_id", Severity::Warning, None),
            ("custom.thing.dropped_id", Severity::Warning, None),
            ("custom.thing.merged_id", Severity::Warning, None),
            ("custom.thing.merged_ids", Severity::Warning, None),
            // Its table may be renamed with it, which keeps the ids.
            (
                "custom.thing.renamed_id",
                Severity::Info,
                Some("sale.after")
            ),
        ]
    );
}

#[test]
fn a_model_or_field_that_moved_to_a_module_nothing_installs_is_named_with_it() {
    use pontix_core::{Basis, PtxCode, Severity};

    let mut target = target();
    let mut hidden = field("legacy/models.py", "fax", FieldType::Char, None, 9);
    hidden.attrs.compute = Written::Value("_compute_fax".to_string());
    target.modules.push(module(
        "sale_kept",
        &["sale"],
        None,
        vec![
            model(
                "sale_kept/models.py",
                "sale.legacy",
                Inherit::Absent,
                vec![],
                vec![],
            ),
            model(
                "sale_kept/models.py",
                "sale.order",
                extends("sale.order"),
                vec![field(
                    "sale_kept/models.py",
                    "note",
                    FieldType::Char,
                    None,
                    8,
                )],
                vec![],
            ),
            // Computed there: it keeps none of the old values.
            model(
                "sale_kept/models.py",
                "res.partner",
                extends("res.partner"),
                vec![hidden],
                vec![],
            ),
        ],
    ));
    let report = report(&scan(
        &source(),
        &target,
        &[ModuleName::new("custom_sale")],
        &[],
    ));
    let find = |code, subject: &str| {
        report
            .findings
            .iter()
            .find(|finding| finding.code == code && finding.subject == subject)
    };
    let model = find(PtxCode::M101, "sale.legacy").expect("the model finding");
    assert_eq!(model.severity, Severity::Error);
    assert!(
        model.message.starts_with(
            "Model sale.legacy is defined by module sale_kept in 19.0, which is not installed with this module"
        ),
        "{}",
        model.message
    );
    assert!(matches!(&model.basis, Basis::Core(core) if core.after().is_some()));
    // Its table comes back with the module, ids included.
    assert_eq!(find(PtxCode::D905, "sale.order.legacy_id"), None);
    for subject in ["sale.legacy", "sale.order.note"] {
        let data = find(PtxCode::D901, subject).expect("the data finding");
        assert_eq!(data.severity, Severity::Warning);
        assert!(
            data.message
                .contains("goes away in 19.0 unless module sale_kept is installed"),
            "{}",
            data.message
        );
    }
    let fax = find(PtxCode::D901, "res.partner.fax").expect("the fax finding");
    assert!(
        fax.message.contains("finds nothing that takes its place"),
        "{}",
        fax.message
    );
}
