use std::fs;

use super::*;
use crate::CoreData;

/// Two Odoo source trees and a folder of custom modules, in a temporary
/// directory removed when dropped.
struct Trees {
    dir: tempfile::TempDir,
}

impl Trees {
    fn new() -> Self {
        let trees = Self {
            dir: tempfile::tempdir().expect("a temporary directory"),
        };
        let fields = [
            ("18", "    name = fields.Char()\n    fax = fields.Char()\n"),
            ("19", "    name = fields.Char()\n"),
        ];
        for (version, fields) in fields {
            let core = format!("core{version}");
            trees.write(
                &format!("{core}/odoo/release.py"),
                &format!("version_info = ({version}, 0, 0, FINAL, 0, '')\n"),
            );
            trees.write(
                &format!("{core}/odoo/addons/base/__manifest__.py"),
                "{'name': 'Base'}",
            );
            trees.write(
                &format!("{core}/odoo/addons/base/__init__.py"),
                "from . import models\n",
            );
            trees.write(
                &format!("{core}/odoo/addons/base/models.py"),
                &format!("class Partner(models.Model):\n    _name = 'res.partner'\n{fields}"),
            );
        }
        trees.write(
            "custom/my_partner/__manifest__.py",
            "{'name': 'Mine', 'version': '18.0.1.0.0', 'depends': ['base']}",
        );
        trees.write("custom/my_partner/__init__.py", "from . import models\n");
        for folder in ["18.0.1.0.0", "0.0.0", "1.0.2"] {
            trees.write(
                &format!("custom/my_partner/migrations/{folder}/post-migration.py"),
                "def migrate(cr, version):\n    pass\n",
            );
        }
        trees.write(
            "custom/my_partner/models.py",
            "class Partner(models.Model):\n    _inherit = 'res.partner'\n    fax_copy = fields.Char(related='fax')\n",
        );
        trees
    }

    fn write(&self, relative: &str, content: &str) {
        let path = self.dir.path().join(relative);
        fs::create_dir_all(path.parent().expect("a parent")).expect("parent folders");
        fs::write(path, content).expect("a written file");
    }

    fn args(&self) -> PlanArgs {
        PlanArgs {
            from: OdooVersion::V18,
            to: OdooVersion::V19,
            core_from: self.dir.path().join("core18"),
            core_to: self.dir.path().join("core19"),
            addons: vec![self.dir.path().join("custom")],
            deps: Vec::new(),
            deps_to: Vec::new(),
            ported: Vec::new(),
            modules: Vec::new(),
            format: Format::Text,
            core_data: CoreData::Full,
            output: None,
            fail_on: None,
        }
    }
}

#[test]
fn reports_findings_as_text_with_relative_paths() {
    let trees = Trees::new();
    let (text, outcome) = plan(&trees.args(), false).expect("a report");
    assert!(!outcome.failed);
    assert!(
        text.contains("Pontix plan 18.0 -> 19.0 · 1 module(s) checked"),
        "{text}"
    );
    assert!(
        text.contains("PTX-F201  Field res.partner.fax does not exist in 19.0"),
        "{text}"
    );
    assert!(text.contains("at: my_partner/models.py:3"), "{text}");
    assert!(
        text.contains("evidence: [18.0] odoo/addons/base/models.py:4 · gone in 19.0"),
        "{text}"
    );
    assert!(text.contains("PTX-M002"), "{text}");
    // 0.0.0 runs on every update, 1.0.2 is read as 19.0.1.0.2: only the
    // 18.0 folder is stale.
    assert!(
        text.contains("PTX-M003  Scripts in migrations/ for 18.0.1.0.0: on the way to 19.0, Odoo runs them only where the installed version of the module is older."),
        "{text}"
    );
    assert_eq!(text.matches("PTX-M003").count(), 1, "{text}");
    assert!(
        text.contains("Not checked: what web client code does beyond its imports, patches and ORM calls, qweb outside reports, untyped python."),
        "{text}"
    );
    let root = trees.dir.path().to_string_lossy().into_owned();
    assert!(!text.contains(&root), "absolute paths leak into the report");
}

#[test]
fn low_suggestions_read_as_hints() {
    let suggestion = |confidence| pontix_core::Suggestion {
        rename_to: "stock.move.inventory_name".to_string(),
        confidence,
    };
    assert_eq!(
        crate::output::suggestion_text(&suggestion(pontix_core::Confidence::Low)),
        "possible rename: stock.move.inventory_name (low confidence, check it)"
    );
    assert_eq!(
        crate::output::suggestion_text(&suggestion(pontix_core::Confidence::High)),
        "suggestion: stock.move.inventory_name (high)"
    );
}

#[test]
fn core_data_alone_never_fails_the_run() {
    let finding = |module: &str, severity| Finding {
        code: pontix_core::PtxCode::D901,
        severity,
        category: pontix_core::Category::DataLoss,
        module: ModuleName::new(module),
        subject: String::new(),
        message: String::new(),
        locations: Vec::new(),
        basis: pontix_core::Basis::Rule(""),
        suggestion: None,
    };
    let selected = [ModuleName::new("mine")];
    let core = [finding("base", Severity::Error)];
    assert!(!fails(&core, &selected, FailOn::Warning));
    let mine = [
        finding("base", Severity::Error),
        finding("mine", Severity::Warning),
    ];
    assert!(fails(&mine, &selected, FailOn::Warning));
    assert!(!fails(&mine, &selected, FailOn::Error));
}

#[test]
fn reports_findings_as_json_with_a_schema_version() {
    let trees = Trees::new();
    let args = PlanArgs {
        format: Format::Json,
        ..trees.args()
    };
    let (json, _) = plan(&args, false).expect("a report");
    let document: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
    assert_eq!(document["schema_version"], 1);
    assert_eq!(document["from"], "18.0");
    let field = document["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .find(|finding| finding["code"] == "PTX-F201")
        .expect("the missing field");
    assert_eq!(field["scope"], "custom");
    assert_eq!(field["locations"][0]["root"], "addons");
    assert_eq!(field["locations"][0]["path"], "my_partner/models.py");
    assert_eq!(field["basis"]["kind"], "core");
    assert_eq!(field["basis"]["before"]["root"], "core_from");
    assert!(field["basis"]["after"].is_null());
    let root = trees.dir.path().to_string_lossy().into_owned();
    assert!(!json.contains(&root), "absolute paths leak into the report");
}

#[test]
fn modules_of_the_same_folders_upgrade_together() {
    let trees = Trees::new();
    trees.write(
        "custom/my_base/__manifest__.py",
        "{'name': 'Base mixin', 'version': '18.0.1.0.0', 'depends': ['base']}",
    );
    trees.write("custom/my_base/__init__.py", "");
    trees.write(
        "custom/my_partner/__manifest__.py",
        "{'name': 'Mine', 'version': '18.0.1.0.0', 'depends': ['base', 'my_base']}",
    );
    let args = PlanArgs {
        modules: vec!["my_partner".to_string()],
        ..trees.args()
    };
    let (text, _) = plan(&args, false).expect("a report");
    assert!(!text.contains("PTX-M001"), "{text}");
    assert!(!text.contains("\nmy_base\n"), "{text}");
    assert!(text.contains("1 module(s) checked"), "{text}");
}

#[test]
fn fail_on_decides_the_exit() {
    let trees = Trees::new();
    let args = PlanArgs {
        fail_on: Some(FailOn::Error),
        ..trees.args()
    };
    let (_, outcome) = plan(&args, false).expect("a report");
    assert!(outcome.failed);
}

#[test]
fn refuses_input_it_cannot_work_with() {
    let trees = Trees::new();
    let error = |args: PlanArgs| plan(&args, false).expect_err("refused");

    let swapped = PlanArgs {
        core_from: trees.dir.path().join("core19"),
        ..trees.args()
    };
    assert!(error(swapped).contains("holds Odoo 19.0, not 18.0"));

    let backwards = PlanArgs {
        from: OdooVersion::V19,
        to: OdooVersion::V18,
        ..trees.args()
    };
    assert!(error(backwards).contains("one version at a time"));

    let not_odoo = PlanArgs {
        core_to: trees.dir.path().join("custom"),
        ..trees.args()
    };
    assert!(error(not_odoo).contains("is not an Odoo source tree"));

    let deps_to_alone = PlanArgs {
        deps_to: vec![trees.dir.path().join("custom")],
        ..trees.args()
    };
    assert!(error(deps_to_alone).contains("--deps-to needs --deps"));

    let unknown = PlanArgs {
        modules: vec!["ghost".to_string()],
        ..trees.args()
    };
    assert!(error(unknown).contains("module ghost is not in the --addons folders"));
}

#[test]
fn third_party_dependencies_are_checked_in_their_target_version() {
    let trees = Trees::new();
    for (version, field) in [("18", "    oca_code = fields.Char()\n"), ("19", "")] {
        let dep = format!("oca{version}/oca_partner");
        trees.write(
            &format!("{dep}/__manifest__.py"),
            &format!("{{'name': 'OCA', 'version': '{version}.0.1.0.0', 'depends': ['base']}}"),
        );
        trees.write(&format!("{dep}/__init__.py"), "from . import models\n");
        trees.write(
            &format!("{dep}/models.py"),
            &format!("class Partner(models.Model):\n    _inherit = 'res.partner'\n{field}"),
        );
    }
    // Renamed in the target version: only the source has it.
    trees.write(
        "oca18/oca_old/__manifest__.py",
        "{'name': 'Old', 'version': '18.0.1.0.0', 'depends': ['base']}",
    );
    trees.write("oca18/oca_old/__init__.py", "");
    trees.write(
        "custom/my_partner/__manifest__.py",
        "{'name': 'Mine', 'version': '18.0.1.0.0', 'depends': ['oca_partner', 'oca_old']}",
    );
    trees.write(
        "custom/my_partner/models.py",
        "class Partner(models.Model):\n    _inherit = 'res.partner'\n    code_copy = fields.Char(related='oca_code')\n",
    );
    let args = PlanArgs {
        deps: vec![trees.dir.path().join("oca18")],
        deps_to: vec![trees.dir.path().join("oca19")],
        format: Format::Json,
        ..trees.args()
    };
    let (json, _) = plan(&args, false).expect("a report");
    let document: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
    let findings = document["findings"].as_array().expect("findings");
    let find = |code: &str, subject: &str| {
        findings
            .iter()
            .find(|finding| finding["code"] == code && finding["subject"] == subject)
            .unwrap_or_else(|| panic!("{code} {subject} in {json}"))
    };
    let field = find("PTX-F201", "res.partner.oca_code");
    assert_eq!(field["scope"], "custom");
    assert_eq!(field["basis"]["before"]["root"], "deps");
    assert_eq!(field["basis"]["before"]["path"], "oca_partner/models.py");
    assert_eq!(find("PTX-M001", "oca_old")["module"], "my_partner");
    // The dependencies are not upgraded: nothing is said about their own
    // manifests.
    assert!(
        !findings
            .iter()
            .any(|finding| finding["module"] == "oca_partner" && finding["code"] == "PTX-M002"),
        "{json}"
    );
    assert!(
        document["modules"]
            .as_array()
            .is_none_or(|modules| modules.len() == 1)
    );

    // Without --deps-to the dependencies are taken as unchanged.
    let unchanged = PlanArgs {
        deps_to: Vec::new(),
        ..args
    };
    let (json, _) = plan(&unchanged, false).expect("a report");
    assert!(!json.contains("res.partner.oca_code"), "{json}");
    assert!(!json.contains("\"oca_old\""), "{json}");
}

#[test]
fn core_data_is_counted_per_module_unless_asked_in_full() {
    let trees = Trees::new();
    let mut args = trees.args();
    args.core_data = CoreData::Summary;
    let (summary, _) = plan(&args, false).expect("a report");
    assert!(
        summary.contains("Core data: 0 error(s) · 1 warning(s) · 0 info"),
        "{summary}"
    );
    assert!(
        summary.contains("  base  0 error(s) · 1 warning(s)  (PTX-D901 1)"),
        "{summary}"
    );
    assert!(
        summary.contains("Every finding: --core-data full, or --format json."),
        "{summary}"
    );
    assert!(!summary.contains("PTX-D901  Stored field"), "{summary}");
    // The custom module's own findings are listed in full either way.
    assert!(
        summary.contains("PTX-F201  Field res.partner.fax"),
        "{summary}"
    );

    args.core_data = CoreData::Full;
    let (full, _) = plan(&args, false).expect("a report");
    assert!(
        full.contains("PTX-D901  Stored field res.partner.fax (column) goes away in 19.0"),
        "{full}"
    );
    assert!(!full.contains("Every finding: --core-data full"), "{full}");
}

/// `my_partner` with stored data, and its port in `ported/`, which keeps
/// none of it as it was.
fn with_port() -> (Trees, PlanArgs) {
    let trees = Trees::new();
    // 19.0 drops this model with everything on it.
    trees.write(
        "core18/odoo/addons/base/models.py",
        "class Partner(models.Model):\n    _name = 'res.partner'\n    name = fields.Char()\n\n\
         class Group(models.Model):\n    _name = 'res.old'\n    name = fields.Char()\n",
    );
    trees.write(
        "custom/my_partner/models.py",
        "class Partner(models.Model):\n    _inherit = 'res.partner'\n\
         \x20   x_dropped = fields.Char()\n\
         \x20   x_named = fields.Char()\n\
         \x20   x_idle = fields.Char()\n\
         \x20   x_tags = fields.Many2many('res.partner')\n\
         \x20   x_unstored = fields.Char()\n\
         \x20   x_amount = fields.Integer()\n\
         \x20   x_code = fields.Char()\n\
         \x20   x_total = fields.Float(compute='_compute', store=True)\n\
         \x20   x_shown = fields.Char(compute='_compute')\n\
         \x20   x_kept = fields.Char()\n\n\
         class Log(models.Model):\n    _name = 'my.log'\n    text = fields.Char()\n\n\
         class Wizard(models.TransientModel):\n    _name = 'my.wizard'\n    text = fields.Char()\n\n\
         class Old(models.Model):\n    _inherit = 'res.old'\n    x_note = fields.Char()\n",
    );
    trees.write(
        "ported/my_partner/__manifest__.py",
        "{'name': 'Mine', 'version': '19.0.1.0.0', 'depends': ['base']}",
    );
    trees.write("ported/my_partner/__init__.py", "from . import models\n");
    trees.write(
        "ported/my_partner/models.py",
        "class Partner(models.Model):\n    _inherit = 'res.partner'\n\
         \x20   x_unstored = fields.Char(related='name')\n\
         \x20   x_amount = fields.Float()\n\
         \x20   x_code = fields.Integer()\n\
         \x20   x_kept = fields.Char()\n",
    );
    let args = PlanArgs {
        ported: vec![trees.dir.path().join("ported")],
        ..trees.args()
    };
    (trees, args)
}

#[test]
fn a_port_is_compared_with_the_data_the_old_module_stored() {
    let (trees, args) = with_port();
    let script = |path: &str, field: &str| {
        trees.write(
            &format!("ported/my_partner/migrations/{path}"),
            &format!("def migrate(cr, version):\n    move(cr, '{field}')\n"),
        );
    };
    script("19.0.1.0.0/pre-move.py", "x_named");
    // Odoo runs neither: the name needs `pre-`, and the version is above
    // the module's.
    script("19.0.1.0.0/pre_move.py", "x_idle");
    script("19.0.2.0.0/pre-move.py", "x_dropped_later");
    let (text, outcome) = plan(&args, false).expect("a report");
    assert!(!outcome.failed);
    assert!(
        text.contains("1 module(s) compared with their ports"),
        "{text}"
    );
    for expected in [
        "PTX-D901  The port no longer has stored field res.partner.x_dropped: Odoo drops the column",
        "PTX-D901  The port no longer has stored field res.partner.x_idle: Odoo drops the column with its values when it updates the module. migrations/19.0.1.0.0/pre_move.py names it, but Odoo does not run that script",
        "PTX-D901  The port no longer has stored field res.partner.x_tags: its values stay in the database",
        "PTX-D901  The port no longer stores field res.partner.x_unstored: its old values stay",
        "PTX-D903  The port changes stored field res.partner.x_code from Char to Integer",
        "PTX-D901  The port no longer has model my.log: its table stays",
        "PTX-D901  The port no longer has stored field res.old.x_note: its values stay",
        "note: my_partner: res.partner.x_named changed in the port and named in its migration scripts",
        "evidence: my_partner/models.py:7 · [19.0] my_partner/models.py:3",
    ] {
        assert!(text.contains(expected), "{expected}\nnot in {text}");
    }
    // Same values as a float, worked out again, never stored, of a wizard,
    // or kept.
    for quiet in ["x_amount", "x_total", "x_shown", "my.wizard", "x_kept"] {
        assert!(!text.contains(quiet), "{quiet} in {text}");
    }
    // What the upgrade breaks in the old module is not this report's.
    assert!(!text.contains("PTX-M002"), "{text}");

    let failing = PlanArgs {
        fail_on: Some(FailOn::Warning),
        format: Format::Json,
        ..args
    };
    let (json, outcome) = plan(&failing, false).expect("a report");
    assert!(outcome.failed);
    assert!(json.contains("\"root\": \"ported\""), "{json}");
}

#[test]
fn a_port_is_compared_by_selection_keys_and_by_where_relations_point() {
    let (trees, args) = with_port();
    let models = "class Kind(models.Model):\n    _name = 'my.kind'\n    label = fields.Char()\n\n\
                  class Tag(models.Model):\n    _name = 'my.tag'\n    label = fields.Char()\n\n";
    for core in ["core18", "core19"] {
        trees.write(
            &format!("{core}/odoo/addons/base/models.py"),
            "class Partner(models.Model):\n    _name = 'res.partner'\n    name = fields.Char()\n\
             \x20   kind = fields.Selection([('person', 'P'), ('gone', 'G')])\n",
        );
    }
    // Core drops a key of its own: not the port's doing.
    trees.write(
        "core19/odoo/addons/base/models.py",
        "class Partner(models.Model):\n    _name = 'res.partner'\n    name = fields.Char()\n\
         \x20   kind = fields.Selection([('person', 'P')])\n",
    );
    trees.write(
        "custom/my_partner/models.py",
        &format!(
            "{models}class Partner(models.Model):\n    _inherit = 'res.partner'\n\
             \x20   kind = fields.Selection(selection_add=[('shop', 'S'), ('gone', 'G')])\n\
             \x20   x_state = fields.Selection([('new', 'N'), ('old', 'O'), ('done', 'D')])\n\
             \x20   x_open = fields.Selection([('new', 'N'), ('old', 'O')])\n\
             \x20   x_kind_id = fields.Many2one('my.kind')\n\
             \x20   x_kind_ids = fields.Many2many('my.kind')\n\
             \x20   x_same_id = fields.Many2one('my.kind')\n\
             \x20   x_line_ids = fields.One2many('my.kind', 'x')\n\
             \x20   x_shown_id = fields.Many2one('my.kind', compute='_c')\n"
        ),
    );
    trees.write(
        "ported/my_partner/models.py",
        &format!(
            "{models}class Partner(models.Model):\n    _inherit = 'res.partner'\n\
             \x20   x_state = fields.Selection([('new', 'N'), ('done', 'D')])\n\
             \x20   x_open = fields.Selection('_keys')\n\
             \x20   x_kind_id = fields.Many2one('my.tag')\n\
             \x20   x_kind_ids = fields.Many2many('my.tag')\n\
             \x20   x_same_id = fields.Many2one('my.kind')\n\
             \x20   x_line_ids = fields.One2many('my.tag', 'x')\n\
             \x20   x_shown_id = fields.Many2one('my.tag', compute='_c')\n"
        ),
    );
    let (text, _) = plan(&args, false).expect("a report");
    for expected in [
        "PTX-D902  The port no longer accepts shop in selection field res.partner.kind: Odoo leaves the old value",
        "PTX-D902  The port no longer accepts old in selection field res.partner.x_state",
        "PTX-D905  The port points res.partner.x_kind_id to my.tag instead of my.kind: the old ids stand for other records",
        "PTX-D905  The port points res.partner.x_kind_ids to my.tag instead of my.kind: the field starts empty",
        "Custom modules: 0 error(s) · 4 warning(s)",
    ] {
        assert!(text.contains(expected), "{expected}\nnot in {text}");
    }

    // Another module of 19.0 points the same field elsewhere: the port
    // itself did not.
    trees.write(
        "core19/addons/clash/__manifest__.py",
        "{'name': 'Clash', 'version': '19.0.1.0.0', 'depends': ['my_partner'], 'auto_install': True}",
    );
    trees.write("core19/addons/clash/__init__.py", "from . import models\n");
    trees.write(
        "core19/addons/clash/models.py",
        "class Partner(models.Model):\n    _inherit = 'res.partner'\n\
         \x20   x_same_id = fields.Many2one('my.tag')\n",
    );
    let (text, _) = plan(&args, false).expect("a report");
    assert!(!text.contains("x_same_id"), "{text}");

    trees.write(
        "ported/my_partner/migrations/19.0.1.0.0/pre-move.py",
        "def migrate(cr, version):\n    fix(cr, 'x_state', 'x_kind_id', 'x_kind_ids', 'kind')\n",
    );
    let (text, _) = plan(&args, false).expect("a report");
    assert!(text.contains("0 error(s) · 0 warning(s)"), "{text}");
}

#[test]
fn a_port_that_cannot_be_compared_is_said_so() {
    let (trees, args) = with_port();
    trees.write("custom/my_other/__init__.py", "");
    trees.write(
        "custom/my_other/__manifest__.py",
        "{'name': 'Other', 'version': '18.0.1.0.0', 'depends': ['base']}",
    );
    trees.write(
        "ported/my_partner/models.py",
        "class Partner(models.Model:\n",
    );
    let (text, _) = plan(&args, false).expect("a report");
    assert!(
        text.contains("note: my_partner: Pontix cannot read my_partner/models.py of its port"),
        "{text}"
    );
    assert!(
        text.contains("note: my_other: not in the --ported folders"),
        "{text}"
    );
    assert!(
        text.contains("Custom modules: 0 error(s) · 0 warning(s)"),
        "{text}"
    );

    let same = PlanArgs {
        ported: args.addons.clone(),
        ..args
    };
    let error = plan(&same, false).expect_err("the same folder twice");
    assert!(error.contains("is an --addons folder too"), "{error}");
}

#[test]
fn a_module_ported_already_is_not_called_unmigrated() {
    let trees = Trees::new();
    trees.write(
        "custom/my_partner/__manifest__.py",
        "{'name': 'Mine', 'version': '19.0.1.0.0', 'depends': ['base']}",
    );
    let (text, _) = plan(&trees.args(), false).expect("a report");
    assert!(text.contains("the module looks ported already"), "{text}");
    assert!(!text.contains("may not be migrated"), "{text}");
}

/// What validation round 11 found wrong or missing.
#[test]
fn findings_point_only_at_what_the_module_has_to_change() {
    let trees = Trees::new();
    let views = |list: &str| {
        format!(
            "<odoo><record id='form' model='ir.ui.view'><field name='model'>res.partner</field><field name='arch' type='xml'><form><field name='{list}'><list><field name='name'/></list></field></form></field></record></odoo>"
        )
    };
    for (version, list, keys) in [
        ("18", "old_ids", "('new', 'New'), ('inline', 'Inline')"),
        ("19", "new_ids", "('new', 'New')"),
    ] {
        let base = format!("core{version}/odoo/addons/base");
        trees.write(
            &format!("{base}/__manifest__.py"),
            "{'name': 'Base', 'data': ['views.xml']}",
        );
        trees.write(&format!("{base}/views.xml"), &views(list));
        trees.write(
            &format!("{base}/models.py"),
            &format!(
                "class Partner(models.Model):\n    _name = 'res.partner'\n    name = fields.Char()\n    {list} = fields.One2many('res.partner', 'parent_id')\n\
                 class View(models.Model):\n    _name = 'ir.ui.view'\n    model = fields.Char()\n    arch = fields.Text()\n    inherit_id = fields.Many2one('ir.ui.view')\n\
                 class Window(models.Model):\n    _name = 'ir.actions.act_window'\n    target = fields.Selection([{keys}])\n"
            ),
        );
    }
    trees.write(
        "core18/odoo/models.py",
        "class BaseModel:\n    @property\n    def _context(self): pass\n    @lazy_classproperty\n    def _transient_max_hours(cls): pass\nclass Model(BaseModel): pass\nclass TransientModel(Model): pass\n",
    );
    trees.write(
        "core19/odoo/orm/models.py",
        "class BaseModel:\n    @property\n    @deprecated('Since 19.0, use env.context')\n    def _context(self): pass\nclass Model(BaseModel): pass\n",
    );
    trees.write(
        "core19/odoo/models.py",
        "from .orm.models import BaseModel, Model\nfrom .orm.models_transient import TransientModel\n",
    );
    trees.write(
        "core19/odoo/orm/models_transient.py",
        "from .models import Model\nclass TransientModel(Model):\n    _transient_max_hours = lazy_classproperty(lambda _: 1.0)\n",
    );
    trees.write(
        "custom/my_partner/__manifest__.py",
        "{'name': 'Mine', 'version': '18.0.1.0.0', 'depends': ['base', 'x_window'], 'data': ['views.xml']}",
    );
    // A dependency 19.0 does not have, which brought a key of its own.
    trees.write(
        "core18/addons/x_window/__manifest__.py",
        "{'name': 'X', 'depends': ['base']}",
    );
    trees.write(
        "core18/addons/x_window/__init__.py",
        "from . import models\n",
    );
    trees.write(
        "core18/addons/x_window/models.py",
        "class Window(models.Model):\n    _inherit = 'ir.actions.act_window'\n    target = fields.Selection(selection_add=[('x_side', 'Side')])\n",
    );
    trees.write(
        "custom/my_partner/migrations/17.0.1.0.0/post-migration.py",
        "def migrate(cr, version):\n    pass\n",
    );
    trees.write(
        "custom/my_partner/models.py",
        "from odoo import http, models\nfrom odoo.http import route\n\
         class Wizard(models.TransientModel):\n    _name = 'my.wizard'\n\
         \x20   def run(self):\n        context = self._context.copy()\n        active = context.get('active_ids')\n        return self._transient_max_hours\n\
         class Controller(http.Controller):\n    @http.route('/a', type='json')\n    def a(self): pass\n    @route('/b', type='json')\n    def b(self): pass\n    @http.route('/c', type='http')\n    def c(self): pass\n",
    );
    trees.write(
        "custom/my_partner/views.xml",
        "<odoo>\n<record id='window' model='ir.actions.act_window'>\n<field name='target'>inline</field>\n</record>\n\
         <record id='quoted' model='ir.actions.act_window'>\n<field name='target' eval=\"'inline'\"/>\n</record>\n\
         <record id='kept' model='ir.actions.act_window'>\n<field name='target'>new</field>\n</record>\n<record id='side' model='ir.actions.act_window'>\n<field name='target'>x_side</field>\n</record>\n\
         <record id='mine' model='ir.ui.view'>\n<field name='model'>res.partner</field>\n<field name='inherit_id' ref='base.form'/>\n<field name='arch' type='xml'>\n\
         <xpath expr=\"//field[@name='old_ids']/list\" position='inside'>\n<field name='name' invisible='not name'/>\n</xpath>\n</field>\n</record>\n</odoo>",
    );
    let args = PlanArgs {
        format: Format::Json,
        ..trees.args()
    };
    let (json, _) = plan(&args, false).expect("a report");
    let report: serde_json::Value = serde_json::from_str(&json).expect("JSON");
    let found: Vec<String> = report["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|finding| finding["scope"] == "custom")
        .map(|finding| {
            let lines: Vec<String> = finding["locations"]
                .as_array()
                .expect("locations")
                .iter()
                .map(|location| {
                    let file = location["path"].as_str().expect("a path");
                    let file = file.strip_prefix("my_partner/").unwrap_or(file);
                    format!("{file}:{}", location["line"])
                })
                .collect();
            format!(
                "{} {} {} @ {}",
                finding["code"].as_str().expect("a code"),
                finding["severity"].as_str().expect("a severity"),
                finding["subject"].as_str().expect("a subject"),
                lines.join(" ")
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            // It also brought the key x_side, which is not reported again.
            "PTX-M001 error x_window @ __manifest__.py:1",
            "PTX-M002 error my_partner @ __manifest__.py:1",
            "PTX-F208 error ir.actions.act_window.target 'inline' @ views.xml:3 views.xml:6",
            "PTX-X301 error base.form //field[@name='old_ids']/list @ views.xml:18",
            // `context.get()` two lines down reads the name, not `_context`.
            "PTX-A102 warning BaseModel._context @ models.py:6",
            "PTX-A102 warning odoo.http.route(type='json') @ models.py:10 models.py:12",
            "PTX-M003 info my_partner @ migrations/18.0.1.0.0:1",
            "PTX-M003 info my_partner (earlier series) @ migrations/17.0.1.0.0:1",
        ]
    );
    assert!(json.contains("no longer accepts 'inline' in 19.0, set by record my_partner.window"));
}

#[test]
fn members_of_the_registry_and_the_request_are_checked() {
    let trees = Trees::new();
    let http = |warning: &str| {
        format!(
            "class Request:\n    def __init__(self):\n        self.session = None\n    @property\n    def uid(self):\n        {warning}\n        return self.env.uid\nrequest = Local()\n"
        )
    };
    trees.write("core18/odoo/http.py", &http("pass"));
    trees.write(
        "core19/odoo/http.py",
        &http("warnings.warn('Use request.env.uid', DeprecationWarning)")
            .replace("self.session = None", "pass"),
    );
    let registry = "class Registry:\n    def cursor(self): pass\n";
    trees.write("core18/odoo/modules/__init__.py", "");
    trees.write(
        "core18/odoo/modules/registry.py",
        &format!("{registry}    def in_test_mode(self): pass\n"),
    );
    trees.write("core19/odoo/modules/__init__.py", "");
    trees.write(
        "core19/odoo/modules/registry/__init__.py",
        "from odoo.orm.registry import Registry\n",
    );
    trees.write("core19/odoo/orm/registry.py", registry);
    trees.write(
        "custom/my_partner/models.py",
        "from odoo.http import request\nclass Partner(models.Model):\n    _inherit = 'res.partner'\n    def x(self):\n        self.env.registry.cursor()\n        self.env.registry.in_test_mode()\n        request.session.sid\n        return request.uid\n",
    );
    let args = PlanArgs {
        format: Format::Json,
        ..trees.args()
    };
    let (json, _) = plan(&args, false).expect("a report");
    let report: serde_json::Value = serde_json::from_str(&json).expect("JSON");
    let found: Vec<String> = report["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|finding| {
            finding["code"]
                .as_str()
                .is_some_and(|code| code.starts_with("PTX-A"))
        })
        .map(|finding| {
            format!(
                "{} {} {}",
                finding["code"].as_str().unwrap_or_default(),
                finding["subject"].as_str().unwrap_or_default(),
                finding["locations"][0]["line"]
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            "PTX-A101 odoo.modules.registry.Registry.in_test_mode 6",
            "PTX-A102 odoo.http.request.uid 8",
        ]
    );
}

#[test]
fn keys_of_values_are_checked_on_the_model_they_are_for() {
    let trees = Trees::new();
    for (version, gone, keys) in [
        (
            "18",
            "    group = fields.Char()\n    note = fields.Char()\n",
            "'group': 1, 'note': 2",
        ),
        ("19", "", "'d': 1, 'e': 2"),
    ] {
        trees.write(
            &format!("core{version}/odoo/addons/base/models.py"),
            &format!(
                "class Move(models.Model):\n    _name = 'stock.move'\n    a = fields.Char()\n    b = fields.Char()\n    c = fields.Char()\n    d = fields.Char()\n    e = fields.Char()\n{gone}class Lot(models.Model):\n    _name = 'stock.lot'\n    a = fields.Char()\n    b = fields.Char()\nclass Rule(models.Model):\n    _name = 'stock.rule'\n    def _move_values(self):\n        return {{'a': 1, 'b': 2, 'c': 3, {keys}}}\n    def _few_values(self):\n        return {{'a': 1, 'b': 2}}\n"
            ),
        );
    }
    trees.write(
        "custom/my_partner/models.py",
        "class Rule(models.Model):\n    _inherit = 'stock.rule'\n    def _move_values(self):\n        vals = super()._move_values()\n        vals['mine'] = vals['group']\n        vals['note'] = 'x'\n        return vals\n    def _few_values(self):\n        vals = super()._few_values()\n        vals['note'] = 'x'\n        return vals\nclass Move(models.Model):\n    _inherit = 'stock.move'\n    def write(self, vals):\n        if 'group' in vals:\n            vals['a'] = 1\n        return super().write(vals)\n",
    );
    // A model of a module this one does not install is no second candidate.
    trees.write(
        "custom/other/__manifest__.py",
        "{'name': 'Other', 'version': '18.0.1.0.0', 'depends': ['base']}",
    );
    trees.write("custom/other/__init__.py", "from . import models\n");
    trees.write(
        "custom/other/models.py",
        "class Copy(models.Model):\n    _name = 'my.copy'\n    _inherit = 'stock.move'\n",
    );
    let args = PlanArgs {
        format: Format::Json,
        ..trees.args()
    };
    let (json, _) = plan(&args, false).expect("a report");
    let report: serde_json::Value = serde_json::from_str(&json).expect("JSON");
    let mut found: Vec<String> = report["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|finding| finding["code"] == "PTX-F201")
        .map(|finding| {
            format!(
                "{} {} {}",
                finding["severity"].as_str().unwrap_or_default(),
                finding["subject"].as_str().unwrap_or_default(),
                finding["locations"][0]["line"]
            )
        })
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            // `vals['group']` is a `KeyError`; `'group' in vals` is never true.
            "error stock.move.group 5",
            "error stock.move.note 6",
            "warning stock.move.group 15",
        ]
    );
}

#[test]
fn gone_selection_keys_are_found_in_code_and_views() {
    let trees = Trees::new();
    for (version, keys) in [
        ("18", "('sale', 'S'), ('done', 'D')"),
        ("19", "('sale', 'S')"),
    ] {
        trees.write(
            &format!("core{version}/odoo/addons/base/models.py"),
            &format!(
                "class Order(models.Model):\n    _name = 'my.order'\n    state = fields.Selection([{keys}])\nclass Line(models.Model):\n    _name = 'my.line'\n    order_id = fields.Many2one('my.order')\nclass View(models.Model):\n    _name = 'ir.ui.view'\n    model = fields.Char()\n    arch = fields.Text()\n"
            ),
        );
    }
    trees.write(
        "custom/my_partner/__manifest__.py",
        "{'name': 'Mine', 'version': '18.0.1.0.0', 'depends': ['base'], 'data': ['views.xml']}",
    );
    trees.write(
        "custom/my_partner/models.py",
        "class Order(models.Model):\n    _inherit = 'my.order'\n    def close(self):\n        self.state = 'done'\n        self.write({'state': 'done'})\n        vals = {'state': 'done'}\n        return self.create(vals)\n    def write(self, vals):\n        vals['state'] = 'done'\n        return super().write(vals)\n    def reads(self):\n        self.search([('state', '=', 'done')])\n        self.search([('state', 'in', ('sale', 'done'))])\n        lines = self.env['my.line'].search([])\n        lines.filtered(lambda line: line.order_id.state != 'done')\n        return self.state in ('sale', 'done') or self.state in ['done']\n",
    );
    trees.write(
        "custom/my_partner/views.xml",
        "<odoo>\n<record id=\"v\" model=\"ir.ui.view\">\n<field name=\"model\">my.order</field>\n<field name=\"arch\" type=\"xml\"><form>\n<button name=\"a\" invisible=\"state != 'done'\"/>\n<button name=\"b\" invisible=\"state in ('sale', 'done')\"/>\n<field name=\"state\"/></form></field>\n</record>\n</odoo>\n",
    );
    let args = PlanArgs {
        format: Format::Json,
        ..trees.args()
    };
    let (json, _) = plan(&args, false).expect("a report");
    let report: serde_json::Value = serde_json::from_str(&json).expect("JSON");
    let found: Vec<String> = report["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|finding| finding["code"] == "PTX-F208")
        .map(|finding| {
            let lines: Vec<String> = finding["locations"]
                .as_array()
                .expect("locations")
                .iter()
                .map(|at| {
                    let file = at["path"].as_str().unwrap_or_default();
                    format!("{}:{}", file.rsplit('/').next().unwrap_or(file), at["line"])
                })
                .collect();
            format!(
                "{} {} {}",
                finding["severity"].as_str().unwrap_or_default(),
                finding["subject"].as_str().unwrap_or_default(),
                lines.join(" ")
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            "error my.order.state 'done' models.py:4 models.py:5 models.py:6 models.py:9",
            // Never with another key beside it: `in ('sale', 'done')`.
            "warning my.order.state 'done' models.py:12 models.py:15 models.py:16 views.xml:5",
        ]
    );
}

#[test]
fn a_domain_names_the_field_it_belongs_to() {
    let trees = Trees::new();
    for (version, fax) in [("18", "\n    fax = fields.Char()"), ("19", "")] {
        let base = format!("core{version}/odoo/addons/base");
        trees.write(&format!("{base}/__manifest__.py"), "{'name': 'Base'}");
        trees.write(
            &format!("{base}/models.py"),
            &format!(
                "class Partner(models.Model):\n    _name = 'res.partner'\n    name = fields.Char(){fax}\n"
            ),
        );
    }
    trees.write(
        "custom/my_visit/__manifest__.py",
        "{'name': 'Visit', 'version': '18.0.1.0.0', 'depends': ['base']}",
    );
    trees.write("custom/my_visit/__init__.py", "from . import models\n");
    trees.write(
        "custom/my_visit/models.py",
        "class Visit(models.Model):\n    _name = 'my.visit'\n    host_id = fields.Many2one('res.partner', domain=[('fax', '!=', False)])\n",
    );
    let args = PlanArgs {
        format: Format::Json,
        ..trees.args()
    };
    let (json, _) = plan(&args, false).expect("a report");
    assert!(
        json.contains("(path fax in domain= of field host_id)"),
        "{json}"
    );
}
