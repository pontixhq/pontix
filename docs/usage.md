# Using Pontix

Pontix reads the source of your custom Odoo modules and of Odoo itself, in
the version you run and the version you upgrade to, and reports what the
upgrade breaks, with the place in Odoo's source that shows it. It reads
code only: it never imports or runs module code, connects to a database,
or downloads anything.

Supported upgrades: **Odoo 18.0 → 19.0**, and **19.0 → 20.0** as a
preview: its findings come from the same checks, run on the 20.0 source,
but no blind validation round has measured them yet
([validation](validation.md)).

- [What you need](#what-you-need)
- [Running a plan](#running-a-plan)
- [Paths and shells](#paths-and-shells)
- [Which modules are checked](#which-modules-are-checked)
- [Third-party dependencies](#third-party-dependencies)
- [Comparing with a port](#comparing-with-a-port)
- [Reading the text report](#reading-the-text-report)
- [The JSON report](#the-json-report)
- [Exit codes and CI](#exit-codes-and-ci)
- [PTX codes](#ptx-codes)
- [What Pontix checks and how](#what-pontix-checks-and-how)
- [Stability](#stability)
- [Known limitations](#known-limitations)
- [Security](#security)

## What you need

1. **The `pontix` binary.** There are no prebuilt binaries yet: build it
   from a checkout of this repository with Rust 1.98 or newer.

   - Linux and macOS: install Rust with [rustup](https://rustup.rs)
     (`curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh`).
     macOS also needs the command line tools: `xcode-select --install`.
   - Windows: run `rustup-init.exe` from [rustup.rs](https://rustup.rs)
     and let it install the Visual Studio C++ build tools it asks for.

   Then, in the checkout, in any terminal:

   ```sh
   cargo install --path crates/pontix-cli --locked
   pontix --version
   ```

   `cargo install` puts `pontix` in `~/.cargo/bin` (on Windows
   `%USERPROFILE%\.cargo\bin`), which rustup adds to your `PATH`; open a
   new terminal if `pontix` is not found. Pontix is a command line tool:
   run it from a terminal. Double-clicking `pontix.exe` only opens a
   window that closes at once.

2. **The Odoo source of both versions**: folders with `odoo/release.py`,
   such as clones of `odoo/odoo` on branches `18.0` and `19.0`. Pontix
   reads `odoo/` (the framework), `odoo/addons/` and `addons/`. A shallow
   clone is enough:

   ```sh
   git clone --depth 1 -b 18.0 https://github.com/odoo/odoo ~/odoo/18.0
   git clone --depth 1 -b 19.0 https://github.com/odoo/odoo ~/odoo/19.0
   ```

   On Windows, write `$HOME` (PowerShell) or `%USERPROFILE%` (cmd)
   instead of `~` for `git`: PowerShell and cmd pass `~` to it as
   written, and `git` makes a folder named `~` in the current folder.

   If you use Odoo Enterprise, add its folder as a `--deps` /
   `--deps-to` pair (see below), so that the enterprise modules your
   modules depend on are known in both versions.

3. **Your custom modules**, in the version you run now: one or more
   folders that hold module directories (each with `__manifest__.py`).

## Running a plan

```sh
pontix plan --from 18.0 --to 19.0 \
  --core-from ~/odoo/18.0 --core-to ~/odoo/19.0 \
  --addons ~/client/custom
```

| Option | Meaning |
| --- | --- |
| `--from VERSION` | The Odoo version the modules run on now (`18.0`). |
| `--to VERSION` | The version to upgrade to (`19.0`). |
| `--core-from DIR` | The Odoo source tree of `--from`. |
| `--core-to DIR` | The Odoo source tree of `--to`. |
| `--addons DIR` | A folder of your custom modules. Repeat it for several. Required. |
| `--deps DIR` | A folder of third-party modules your modules depend on (OCA, a vendor, Enterprise), in the `--from` version. Repeat it for several. |
| `--deps-to DIR` | The same third-party modules in the `--to` version. Needs `--deps`. |
| `--ported DIR` | A folder with the `--addons` modules already ported to `--to`. The report then says what the ports do to stored data ([Comparing with a port](#comparing-with-a-port)). Repeat it for several. |
| `--modules a,b,c` | Report only these modules. |
| `--format text\|json` | `text` (default) for people, `json` for tools and AI agents. |
| `--core-data summary\|full` | In the text report, what core and third-party dependencies do to data: a count per module (`summary`, default) or every finding (`full`). The JSON report always has every finding. |
| `--output FILE` | Write the report to a file instead of the screen. |
| `--fail-on error\|warning` | Exit with code 1 when a finding of the modules being checked is at least this severe. Core and dependency data never fail a run. |

Pontix prints `pontix: checking N module(s) ...` on stderr, then the
report. Colors are used on a terminal only; `NO_COLOR` turns them off. On
Windows, Pontix turns on the console's color support itself; a console
that has none gets the report without colors.

## Paths and shells

The same command works in every shell; only how a long command is split
over lines differs.

Linux and macOS (bash, zsh), and Git Bash or WSL on Windows:

```sh
pontix plan --from 18.0 --to 19.0 \
  --core-from ~/odoo/18.0 --core-to ~/odoo/19.0 \
  --addons ~/client/custom
```

Windows PowerShell:

```powershell
pontix plan --from 18.0 --to 19.0 `
  --core-from ~/odoo/18.0 --core-to ~/odoo/19.0 `
  --addons ~/client/custom
```

Windows cmd:

```bat
pontix plan --from 18.0 --to 19.0 ^
  --core-from %USERPROFILE%\odoo\18.0 --core-to %USERPROFILE%\odoo\19.0 ^
  --addons %USERPROFILE%\client\custom
```

- **`~` is your home folder** at the start of any path option
  (`--core-from`, `--core-to`, `--addons`, `--deps`, `--deps-to`,
  `--ported`, `--output`), in every shell: Pontix expands it itself, because
  PowerShell on Windows and cmd pass it on unchanged, and bash and zsh do
  not expand it after `=` (`--addons=~/custom`). `~/x` and `~\x` both work; `~name`
  (another user's home) is not expanded.
- **Relative paths** are taken from the folder you run Pontix in.
- **On Windows**, `/` and `\` both work, and so do drive paths
  (`D:\odoo\18.0`). Quote a path with spaces: `--addons "D:\Client
  Modules"`. Leave out a trailing `\` inside quotes: `"D:\Client
  Modules\"` can swallow the closing quote.
- **Line breaks** in a long command: `\` in bash and zsh, a backtick in
  PowerShell, `^` in cmd. Each must be the last character of its line,
  with no space after it. Or write the command on one line.
- **Repeat an option** for several folders (`--addons a --addons b`);
  `--modules` takes names separated by commas, without spaces
  (`--modules sale_custom,stock_custom`).
- **WSL**: Windows drives are under `/mnt/c`, `/mnt/d`. Pontix reads
  them, but more slowly than files kept inside WSL.

If Pontix says a folder `is not an Odoo source tree`, the folder you gave
has no `odoo/release.py`. Check the path it printed (with `~` already
expanded):

```sh
ls ~/odoo/18.0/odoo/release.py                          # bash, zsh
Test-Path ~/odoo/18.0/odoo/release.py                   # PowerShell: True
dir %USERPROFILE%\odoo\18.0\odoo\release.py             # cmd
```

A clone one level deeper than expected (`18.0/odoo/odoo/release.py`)
means the path should name the inner folder.

## Which modules are checked

- Every module found in the `--addons` folders is **being upgraded**:
  Pontix checks each one against Odoo, and a dependency between two of
  them is never reported as missing.
- `--modules` only narrows the report. The other modules of `--addons`
  are still read, so that the selected ones resolve their dependencies.
- Each module is checked **against what it installs itself**: its
  dependencies, their dependencies, and the `auto_install` modules they
  trigger, in each version. A field that some unrelated module of your
  folders declares does not hide a field the upgrade removes for this
  one. When a dependency cannot be installed in the source version,
  Pontix falls back to everything it found, rather than guess.
- A module whose manifest version is not of the `--from` series gets a
  notice. One of the `--to` series looks ported already, and the findings
  are what is left; any other may not be migrated yet, and its findings may
  be noisy.

## Third-party dependencies

Give modules you do not maintain yourself, but that your modules depend
on, with `--deps` (the version you run) and `--deps-to` (the version you
upgrade to):

```sh
pontix plan --from 18.0 --to 19.0 \
  --core-from ~/odoo/18.0 --core-to ~/odoo/19.0 \
  --addons ~/client/custom \
  --deps ~/oca/18.0/sale-workflow   --deps-to ~/oca/19.0/sale-workflow \
  --deps ~/oca/18.0/stock-logistics-workflow --deps-to ~/oca/19.0/stock-logistics-workflow
```

- Modules in `--deps` are **not upgraded**: they are treated like Odoo
  core, and checked in their `--deps-to` version.
- A module that is in `--deps` but in none of the `--deps-to` folders is
  **gone in the target version** (renamed, merged or not migrated yet):
  your modules that depend on it get `PTX-M001`. What it installed in
  turn and is still in the target (such as `account_payment_mode`
  behind `account_payment_partner`, merged into it in 19.0) still counts,
  so its models, fields and views are not reported again. When one module
  in a `--deps-to` folder defines at least two of the same models and
  fields (a field counts with its type and comodel), and no other module
  defines as many, `PTX-M001` suggests it (`project_timesheet_time_control` →
  `hr_timesheet_time_control` in 19.0); the findings that follow from the
  old dependency stay until you change `depends`.
- A dependency you gave that still cannot be installed lacks one of its
  own: `PTX-M001` names what no folder holds (`mis_builder ... needs
  date_range, report_xlsx`). Give the repositories of those too, in both
  versions, and run again until no finding says "found in neither".
- Fields, methods and views of a dependency that change between the two
  versions are reported like core changes, with their findings in scope
  `dependency`.
- With `--deps` and no `--deps-to`, the dependencies are taken as
  unchanged, and Pontix says so on stderr.
- If a module exists in both `--addons` and a `--deps` folder, the
  `--addons` copy wins, as it would first in Odoo's addons path.

## Comparing with a port

Once a module is ported, compare it with the version your database runs
now. A field you renamed or left out takes its values with it, and Odoo's
own upgrade scripts know nothing of your modules:

```sh
pontix plan --from 18.0 --to 19.0 \
  --core-from ~/odoo/18.0 --core-to ~/odoo/19.0 \
  --addons ~/client/custom --ported ~/client/custom-19
```

`--addons` stays the old code. For these modules the report then lists only
stored data the port does not keep as it was, not what the upgrade breaks in
the old code:

- a stored field that is gone (`PTX-D901`): Odoo drops its column when it
  updates the module;
- a field that is no longer stored, or a model that is gone (`PTX-D901`):
  the old values stay in the database, where nothing reads them;
- a stored field of another type (`PTX-D903`), unless every value keeps its
  meaning, as from `Char` to `Text` or from `Integer` to `Float`;
- a selection key your module had, on its own field or added to another one,
  that is no longer accepted (`PTX-D902`): Odoo leaves the old value in the
  rows that hold it;
- a relation that points to another model (`PTX-D905`): the ids in a
  `Many2one` column stand for other records there, and one that stands for
  none stops the update. A `Many2many` starts empty, or keeps the wrong ids
  when `relation=` names its table. If the new model is probably the old one
  renamed, a `Many2one` is an `info`.

Nothing is said about data Odoo works out again or cleans up: related
fields, computed ones users cannot write, and transient models. Core's data
is still under core data.

**Migration scripts.** When a script in the port's `migrations/` (or
`upgrades/`) names the field, or the model or its table, Pontix reports a
note instead of a finding. It does not check what the script does. Only
scripts Odoo runs count: `pre-*.py`, `post-*.py` and `end-*.py`, in a folder
whose version is not above the module's. A script that names the field but
does not run, such as `post_migrate.py`, is named in the finding.

A module without a port, or one Pontix cannot read or install, gets a note
that it is not compared. Give `--deps` and `--deps-to` as for any plan.

A change made by another module, while the port declares the field as before,
is not reported here. Selection keys Pontix cannot read (a method, a
variable) are not compared, and neither are scripts outside the module
(`--upgrade-path`). A common name
such as `name` or `state` may appear in a script for another reason: read
the notes.

## Reading the text report

```text
Pontix plan 18.0 -> 19.0 · 2 module(s) checked

Custom modules: 5 error(s) · 5 warning(s) · 1 info
  code break 9 · data loss 0 · data risk 0 · behavior 1 · housekeeping 0
Core and dependency data: 145 error(s) · 12 warning(s)

sale_mrp_bom
  ERROR  PTX-F202  Field sale.order.line.route_id does not exist in 19.0 (path route_id in view sale_mrp_bom.sale_order_line_tree).
         at: sale_mrp_bom/views/sale_order_line.xml:8
         evidence: [18.0] addons/sale_stock/models/sale_order_line.py:17 · gone in 19.0
         suggestion: sale.order.line.route_ids (high)
```

- **Per module**, each finding gives its severity, its PTX code and what
  is wrong; `at:` where your module says it (several places are grouped
  on one finding); `evidence:` where Odoo declares it in each version
  (`[18.0]` / `[19.0]` mark paths in the Odoo or dependency source), or the
  Odoo rule it comes from; and, when Pontix can tell, a `suggestion` with
  its confidence (`high`, `medium`, `low`). `low` is a hint, not a rename,
  and the text report words it so (`possible rename: ... (low confidence,
  check it)`): a name with a word added (`name` and `inventory_name`) or
  the only field of the same shape left. A field with only a `low` hint stays `PTX-F201`
  (gone); `PTX-F202` (probably renamed) needs `high` or `medium`.
- **Severity**: `ERROR` breaks install, loading or a code path;
  `WARN` needs a look and may break; `INFO` is worth knowing. A problem
  that was already there before the upgrade is `INFO`: the upgrade did
  not cause it. Findings in tests are warnings.
- **Core and dependency data** is what the upgrade does to the data of
  every database with these modules installed, whatever your code does:
  stored columns and tables that go away (`PTX-D901`), selection keys
  that are dropped (`PTX-D902`), stored fields that change type
  (`PTX-D903`). These are schema changes Pontix sees in the source, not
  data it sees lost: Odoo's own upgrade scripts, which Pontix does not
  read, may move or convert the data first. A column or table that goes
  away is a warning when Pontix finds nothing taking its place, and info
  when it finds a likely successor (a `high` or `medium` suggestion; a
  weaker hint does not lower the warning). They never
  fail a run with `--fail-on`. By default the text report counts them
  per module and code:

  ```text
  Core data (every database with these modules installed)
    account     0 error(s) · 39 warning(s) · 4 info  (PTX-D901 39, PTX-D902 4)
    base        0 error(s) · 17 warning(s) · 8 info  (PTX-D901 19, PTX-D902 1, PTX-D903 5)
    Every finding: --core-data full, or --format json.
  ```

  `--core-data full` lists each one, like the findings of your modules.
- The report ends with **what Pontix does not check** yet. No finding
  does not mean the upgrade is safe: test it on a copy of the database.

## The JSON report

`--format json` writes one document, for tools, CI and AI agents:

```json
{
  "schema_version": 1,
  "pontix_version": "0.0.0",
  "from": "18.0",
  "to": "19.0",
  "modules": ["base_location", "sale_mrp_bom"],
  "summary": { "error": 5, "warning": 5, "info": 1 },
  "findings": [
    {
      "code": "PTX-F202",
      "severity": "error",
      "category": "code_break",
      "module": "sale_mrp_bom",
      "scope": "custom",
      "subject": "sale.order.line.route_id",
      "message": "Field sale.order.line.route_id does not exist in 19.0 (...)",
      "locations": [
        { "root": "addons", "path": "sale_mrp_bom/views/sale_order_line.xml", "line": 8 }
      ],
      "basis": {
        "kind": "core",
        "before": { "root": "core_from", "path": "addons/sale_stock/models/sale_order_line.py", "line": 17 },
        "after": null
      },
      "suggestion": { "rename_to": "sale.order.line.route_ids", "confidence": "high" }
    }
  ],
  "notices": [{ "module": "...", "message": "..." }],
  "not_covered": ["js_logic", "qweb_outside_reports", "untyped_python"]
}
```

| Field | Meaning |
| --- | --- |
| `schema_version` | Raised whenever a change could break a tool reading the report. |
| `modules` | The modules reported on. |
| `summary` | Counts by severity, over all findings. |
| `code`, `severity`, `category` | See [PTX codes](#ptx-codes). `category` is `code_break`, `data_loss`, `data_risk`, `behavior` or `housekeeping`. |
| `module`, `scope` | The module the finding is about, and whether it is one of yours (`custom`), a third-party dependency (`dependency`) or Odoo (`core`). |
| `subject` | What it is about, such as `model.field`, a record id, or a view and its XPath. Stable enough to compare runs. |
| `locations` | Where your module says it. `root` is the folder the `path` is relative to: `addons`, `deps`, `deps_to`, `ported`, `core_from` or `core_to`. Paths never contain the absolute folder. |
| `basis` | Why Pontix says so: `core` with where Odoo (or a dependency) declares it `before` and `after` the upgrade (`null` when gone), `rule` with the Odoo rule it comes from, or `not_in_core`. |
| `suggestion` | A likely rename, with its confidence, or `null`. |
| `notices` | What to know about a module that is not a finding. |
| `not_covered` | What Pontix does not check yet. |

## Exit codes and CI

| Code | Meaning |
| --- | --- |
| 0 | The plan ran; no finding reached `--fail-on`. |
| 1 | A finding of the modules being checked reached `--fail-on`. |
| 2 | Bad input: a folder that does not exist, an Odoo tree without `odoo/release.py`, an unknown version, a module in `--modules` that is not in `--addons`. |

```sh
# Fail the pipeline on errors, keep the report as an artifact
pontix plan ... --format json --output pontix.json --fail-on error
```

## PTX codes

The severity is the one a finding gets when the upgrade causes it.
[Fixing PTX codes](codes.md) says what to do about each one.

| Code | Severity | What it means |
| --- | --- | --- |
| PTX-M001 | error | A module in `depends` is gone or renamed. The suggestion names the module that likely continues it: the one that took its fields over, or the one module in the target folders that defines at least two of the same models and fields. No suggestion rather than a guess. |
| PTX-M002 | error | The manifest version is of another series: Odoo skips the module without an error. The location is the line `version` is written on. |
| PTX-M003 | info | `migrations/` holds scripts of earlier versions. Odoo still runs those of the source series on a database whose installed version of the module is older, now on the target's code: keep them while such databases exist. Those of earlier series do not run in this upgrade. |
| PTX-M004 | error | A class with an `_inherit` list and no `_name` gets another model name in 19.0. |
| PTX-M005 | error | The manifest is not one literal expression: Odoo ignores the module. |
| PTX-M006 | error | The module only has `__openerp__.py`, which 19.0 no longer reads. |
| PTX-M007 | error | An import points to nothing: the module fails to load. Either an import inside the module, broken already, or an import of another addon's Python code (`odoo.addons.<addon>...`) whose addon or file the target no longer has, or whose file no longer has a name the module imports from it (`from odoo.addons.sale.tests.common import TestSaleCommonBase`); a warning when only tests import it. |
| PTX-M101 | error | A model the module uses is gone, or moved to a module it does not install: the message names that module when one of the target's folders holds it (`mail.tracking.value` is in `mail_tracking` in 20.0). |
| PTX-M102 | error | A model the module uses is probably merged or renamed (with a suggestion). |
| PTX-M103 | error | A model the module defines now also exists in core. |
| PTX-M104 | warning | A model class sets `_sql_constraints`, which 19.0 no longer reads: Odoo logs a warning and sets up none of those constraints. Declare each as `models.Constraint`. |
| PTX-F201 | error | A field the module refers to is gone (a `low` rename hint may be attached). A warning where the code only looks for its key in values (`vals.get("group_id")`, `"group_id" in vals`): nothing fails, but the key never comes. |
| PTX-F202 | error | A field the module refers to is probably renamed (a `high` or `medium` suggestion). |
| PTX-F203 | error | A core field the module declares again has another type. |
| PTX-F205 | warning | A core field the module declares again is gone from core: it is now a field of its own. |
| PTX-F206 | warning | A field is declared with a parameter its field class no longer knows (`auto_join` in 19.0): Odoo ignores it, with a warning. |
| PTX-F207 | warning | A field the module adds to a core model now exists there without it. With another type or comodel, one of the two breaks (error when the upgrade converts the column first); with the same type, the module's values may no longer be read. Info when the two are alike: check whether you still need yours. Core modules that yours does not install are only checked when Odoo installs them by itself. |
| PTX-F208 | error | A record in an XML data file, or Python code, sets a selection field to a key the source accepts and the target does not, such as `target` `inline` on `ir.actions.act_window` or `state` `done` on `purchase.order` in 19.0: Odoo raises `ValueError`. A warning where code, a domain or a view attribute (`invisible="state != 'done'"`) compares the field with that key alone: no record has it any more, so the test always gives the same answer. A key listed beside others (`state in ("purchase", "done")`) is not reported. Only when the code gives every key in both versions. CSV files are not checked. |
| PTX-P401 | error | A core method the module overrides with `super()` is gone, including a `BaseModel` method its own models override (`_where_calc`, `_setup_fields` in 19.0). |
| PTX-P402 | warning | A core method the module overrides takes other parameters (info when only their names change; error when the override passes a dropped one to `super()` by keyword, or when core calls it with a new keyword the override does not take). When such an override breaks and the core logic changed too, this finding says so, instead of a separate `PTX-P403`. For a method only `BaseModel` defines, such as `name_search` or `_search`, only the errors are reported. |
| PTX-P403 | warning | A core method the module overrides does something else: check the override (info when it calls `super()`). The evidence points at the definition that changed, which may be in another module than the first one of the method. When core also only renamed the parameters, this finding says so, instead of a separate `PTX-P402` info. |
| PTX-P404 | warning | A core method the module overrides without `super()` is gone. |
| PTX-A101 | error | A framework name (import, function, decorator) or a model method the module uses is gone, or a `BaseModel` attribute it reads (`self._transient_max_hours` on a regular model in 19.0), or a method of `env`, `env.cr`, `env.registry` or `request` (`env.registry.in_test_mode()` in 19.0). Also the method a `type="object"` view button calls, on the model of the view or of the embedded view the button sits in: Odoo refuses the view. A warning when one of the module's models sets a `BaseModel` attribute Odoo no longer reads, as a value or a property (`_table_query` in 20.0, which reads rows from `_table_sql()` instead); one that moved to the model's own base class, such as `TransientModel`, still counts as read. |
| PTX-A102 | warning | A framework name or model method the module uses is deprecated in the target: marked with `@api.deprecated`, a "Deprecated" docstring or a `DeprecationWarning`. Covers `BaseModel` attributes read without a call, such as `self._cr`, `self._uid` and `self._context` in 19.0, the same on `request` (`request.uid`, `request.context`, `request.cr`), and methods `type="object"` view buttons call, such as `toggle_active` in 19.0. Also routes declared with `type='json'`, which 19.0 calls `jsonrpc`. |
| PTX-A103 | warning | A field's `search=` method waits for `'='`, `'!='` or `'<>'`, handles neither `'in'` nor `'not in'`, and never returns `NotImplemented`: Odoo 19 normalizes conditions before calling it, so the search takes another branch or fails. |
| PTX-A104 | error | A server configuration key the module reads is no longer declared by the target (`config['demo']`, `config['root_path']`): `config[...]` raises `KeyError`; `config.get(...)` (a warning) silently gives its default. |
| PTX-A105 | warning | A server configuration key the module reads holds another kind of value in the target, such as `db_name`, `addons_path` or `server_wide_modules`: text in 18.0, a list in 19.0. A value only tested (`"x" in config[...]`, `if config[...]:`) is not reported. |
| PTX-A106 | error | A binary or image field the module writes the bytes `base64.b64encode()` returns (as a `create`/`write` value or by assignment), or reads and passes to `base64.b64decode()`, where the target keeps binary values raw: 20.0 raises `TypeError` on the bytes, and reading gives a `BinaryValue` of the raw content, so decoding it fails or returns wrong data. Write `odoo.tools.binary.BinaryBytes(content)` or a base64 string (`.decode()`); read `.content`. Values built in a helper and passed by name are not followed. |
| PTX-A107 | error | A `create` under `@api.model` uses its argument as one dictionary (`vals.get(...)`, `vals["name"]`, `"name" in vals`). 18.0 calls it once per record; from 19.0 on `@api.model` makes `create` take a list, as `@api.model_create_multi` does: creating a record raises `AttributeError` or `TypeError`, or `in` is always false. Points to the first such use. Handing it to a method of the same class that does so counts too. Warning when it instead reads a value of what `super().create()` returns (`record.name`, `record.partner_id.id`): with several records at once that raises `Expected singleton`. A `create` that only passes the argument to `super()` keeps working and is not reported. |
| PTX-J101 | error | A web client module the module imports (`@web/...`) is gone, or its whole addon is (such as `@web_editor/...` in 19.0): the module's JavaScript fails to load. A warning when only the module's JavaScript tests (`static/tests`) import it, as `@point_of_sale/../tests/tours/utils/chrome_util`. |
| PTX-J102 | error | A name the module imports is no longer exported by its web client module: it is `undefined`. A warning when only the module's JavaScript tests import it. |
| PTX-J201 | error | An OWL template the module inherits (`t-inherit`) is gone. |
| PTX-J202 | error | An XPath or locator of an inheriting OWL template finds nothing in the template it inherits, as the target builds it. |
| PTX-J203 | error | An OWL template uses a directive the target's OWL removed and Odoo's `upgrade_code` does not rewrite: `t-raw` in 20.0 (Owl 3 also removed `t-slot` and `t-portal`, which `upgrade_code` rewrites). The template does not compile. Use `t-out`, with the value wrapped in `markup()` if it is HTML. |
| PTX-J301 | warning | A member a `patch()` overrides is gone from the class it patches: the patch adds it, and the web client never calls it. |
| PTX-J302 | error | An OWL component class declares static `props` or `defaultProps`, or the module sets them on an imported component (`ProductRow.props = ...`), and the target's `Component` refuses them: in 20.0 the Owl 3 compatibility layer throws when it creates the component. Declare the props with `useProps()` instead; `upgrade_code` does not do this. Only classes followed to OWL's `Component` count; a class that takes `Component` from the global `owl` (`const { Component } = owl;`) is not followed. |
| PTX-J401 | error | A manifest `assets` entry `before`, `after`, `replace` or `remove` points to a core file the source has and the target does not: Odoo stops building the bundle ("not found in bundle"), and the web client or page that loads it fails. Only an exact path into a module both versions have (not one being upgraded) counts: globs, URLs, the module's own files and unknown addons are not checked, and a target Odoo would skip for its extension is left out. |
| PTX-J402 | warning | A manifest `assets` entry adds a core file the target no longer has (missing from the bundle), or adds to or includes a bundle core declares in the source and no longer in the target (nothing loads what it adds; for a test bundle, the tests no longer run). |
| PTX-R601 | error | A record the module refers to by external id, or a report it finds by `report_name` through `_get_report_from_name()` or renders by reference (`_render_qweb_pdf()`, `_render_qweb_html()`, `_render_qweb_text()`, `_render()` or `_get_report()` on `ir.actions.report`: by `report_name`, else by external id), is gone. On a receiver Pontix cannot tell is a report, a record from `env.ref()` included, the three `_render_qweb_*` methods count only when the name matches a report's `report_name`, and `_render()` not at all. Warning for a group in a view's `groups=`: Odoo only logs a warning and hides the element from every user. The parent record Odoo creates for a record of an `_inherits` model counts as there, by the id Odoo gives it (`product.product_product_7_product_template`), unless the record sets the link field itself. |
| PTX-R602 | warning | A data file loaded without demo data refers to a record only demo data creates: installing on a database without demo data fails. |
| PTX-X301 | error | An inheriting view's XPath or locator (`<field>`, `<button name>`, ...) finds nothing in the view it inherits, as the target version makes it. |
| PTX-X305 | error | A view of a type Odoo checks against its RelaxNG schema (search, list, graph, pivot, calendar, activity) carries an attribute the target schema no longer allows on that element, such as `<group expand>` in a search view in 19.0: Odoo refuses the view. One finding per element, naming every attribute that is gone. The view's own elements and the content inheriting views add count; elements a spec only locates do not. |
| PTX-X306 | error | A QWeb template (a `<template>`, or a view whose root is `<t>`) uses a directive the source's `ir.qweb` compiles and the target's no longer does, such as `t-esc` and `t-raw` in 20.0: Odoo only logs it as unknown and renders nothing for it, so the report or page loses that content without an error. The fix is `t-out`. Odoo 20.0's `upgrade_code` (`owl3-migration`) rewrites `t-esc` only in `static/` files, so these templates are left to you, and it never rewrites `t-raw`. Directives an inheriting template sets with `<attribute name="t-esc">` count; a `t-esc` a spec only matches on does not. Views the web client renders (kanban and the like) are not checked here. |
| PTX-T802 | warning | Tests use records only demo data creates, and 19.0 makes databases without demo data unless run with `--with-demo`. Records are found through `env.ref()`, and reports through `_get_report_from_name()` or rendered by reference (see `PTX-R601`), with a literal name or a name the file binds to one literal. One finding per module. |
| PTX-D901 | warning | A stored column or table goes away, and nothing Pontix finds takes its place: its data is lost unless an upgrade script moves it. The message names the module that has it in the target, if the upgrade does not install it (`res.partner.mobile` is in OCA's `partner_mobile` in 19.0). Info when a likely successor is found (a `high` or `medium` suggestion): the upgrade scripts usually move the data there. With `--ported`: a stored field or a model of your module its port no longer has or stores, and no migration script Odoo runs names. |
| PTX-D902 | warning | A selection field no longer accepts keys stored rows may hold. With `--ported`: keys your module brought, which its port no longer has. |
| PTX-D903 | warning | A stored field changes type: its data must be converted. With `--ported`: a field of your module, whose old values may not fit the type its port gives it. |
| PTX-D904 | warning | The module finds a decimal precision by a name (`digits="..."`, `precision_get("...")`) that no module declares in 19.0 any more: Odoo rounds with 2 digits instead, without a warning. When a record with the same external id is still there under another name, the message gives it (`Product Unit of Measure` is now `Product Unit`). |
| PTX-D905 | warning | A stored `Many2one` or `Many2many` of the module points at a core model that is gone, such as `stock.valuation.layer` in 19.0. Its ids stand for other records, or none, in any other model: map them in a migration script. Info when a new model probably continues it (the suggestion), whose table may keep the ids. Not reported for related fields, computed ones users cannot write, and fields declared on an abstract model. With `--ported`: a relation of your module its port points to another model. |

## What Pontix checks and how

- **Manifests**: versions, dependencies (installed as Odoo would, with
  `auto_install`), `__openerp__.py`, `migrations/` folders.
- **Python models**: `_name` / `_inherit` / `_inherits`, field
  declarations (type, comodel, `related`, `compute`, selection keys,
  parameters, also fields set with `setattr` after the class), method
  overrides (gone, parameters, core body changed), `@api.depends` /
  `onchange` / `constrains` paths, `search=` methods that wait for
  operators the target's ORM no longer passes, and `_sql_constraints`,
  which 19.0 no longer reads.
- **Python code** in methods and tests, and in the `code` of server
  actions, scheduled actions and automations a data file declares (read
  as records of its `model_id`: `model`, `record`, `records`): fields and
  models reached through
  `self`, `self.env[...]`, `request.env[...]` in a controller,
  `env.ref(...)`, `Form(...)`, comprehensions and
  local variables (values written in a list comprehension, such as
  `[(0, 0, {...}) for p in products]`, included), and through what a method returns
  (`seller = product._select_seller()`, a test helper returning
  `Form(...).save()`). A model's method is looked up on the records' model,
  in Odoo and in every module that overrides it: Pontix follows its result
  only when every definition returns records of one model (an override
  returning what `super()` does counts as agreeing; a returned name
  counts as what it last holds before that `return`), and through what
  a framework function returns when its source makes the model certain
  (`new_test_user(env)` gives `res.users` records). A test case knows
  what its base classes set up and return, also from another file of the
  module (`from .common import Common`) or another module's tests
  (`TestStockCommon` in `odoo.addons.stock.tests.common`); the keys of values passed to `create`, `write`, `copy`
  and `Command`s, also when a local name holds them (`vals = {...}`,
  `vals.update(...)`, `vals["key"] = ...`) or a method of the same class
  returns them (`create(self._prepare_values())`); the keys a `create` or
  `write` reads from the values it is given, and those an override reads
  from or adds to the values `super()` prepares
  (`_get_stock_move_values`): Pontix takes the model to be the only one
  with a field for every key Odoo returns there, at least five, in both
  versions, and says nothing when there is no such model; the fields of a
  field definition's `domain=` on its comodel, written as a list or as a
  string that holds one (a callable domain is left alone); framework imports and calls (`odoo.fields.first`,
  `odoo.osv`, `BaseModel` methods, and `BaseModel` attributes read
  without a call, such as `self._cr` or `self._context`, and names a
  framework module imports from outside Odoo, such as `odoo.fields.date`,
  Python's `date` in 18.0), against the framework of each version and what it marks deprecated
  (`@api.deprecated`, a "Deprecated" docstring, a `DeprecationWarning`);
  imports of other addons' Python code (`from odoo.addons.sale.models
  import sale_order`), in the code and the tests, against the addon
  folders of each version, and the names imported from such a file
  against what it binds at module level (a file that imports `*` or
  defines `__getattr__` is left alone);
  and the server configuration keys the code reads (`config["key"]`,
  `config.get("key")`, also at module level), against the keys
  `odoo/tools/config.py` declares in each version, with the kind of value
  each holds (text, a list, a dict) when that file makes it certain. A key
  only your configuration file adds, or one your module sets itself, is
  never reported.
- **XML and CSV data**: records and their fields, external ids (`ref`,
  `eval`, `groups`, `%(...)d`, `:id` and `/id` columns of CSV files such
  as `ir.model.access.csv`), values of selection fields that core no longer
  accepts (XML only), view fields, the fields that view
  expressions name (`invisible`, `readonly`, `required`,
  `column_invisible`, `context`, and both sides of `domain` and
  `filter_domain`), and inheriting views. For views, Pontix rebuilds the
  inherited view in each version (the base view plus every extension
  your module installs, in Odoo's order) and checks each XPath and
  locator against it. It reports only what found something in the source
  version, so a view Pontix cannot rebuild with certainty is left alone.
- **QWeb reports**: for each report (`ir.actions.report`), Pontix renders
  its template as the source version does (every extension in scope
  applied, `t-call` followed) knowing that `docs` holds records of the
  report's model, and follows `t-foreach`/`t-as` and `t-set`/`t-value`
  variables through fields. It checks the fields your module's elements
  read in `t-field`, `t-esc`, `t-out`, `t-if`, `t-value`, `t-att-*` and
  `t-attf-*`. A variable it cannot type, such as one a method returns,
  is left alone.
- **Web client** (`static/src`): the modules each ES module imports
  (`@module/path`, resolved as Odoo's loader does: `path.js` or
  `path/index.js`, and `@module/../tests/path` in `static/tests`) and the names it imports from them, following
  `export ... from` and `export *`; the members each `patch()` overrides,
  followed through the class and the classes it extends, to OWL's
  `Component`; and the templates each static template inherits
  (`t-inherit`), with its XPaths and locators against the template as
  the web client builds it. What its ORM calls ask the server for is
  checked as Python code is: the model, the method of `orm.call`, and
  the fields of domains, field lists, `specification`s and values, when
  each is written as a literal (`orm`, `this.orm`, `orm.silent` and
  `pos.data`). The ES modules of `static/tests` are checked for their
  imports only. JavaScript is parsed, never run.
- **Tests**: what they use from core, demo data they rely on, records
  they `env.ref`.
- **Data**: what the upgrade does to stored columns, tables and selection
  keys of the installed modules, and decimal precisions the module's code
  rounds with (by name, against the `decimal.precision` records the data
  files of each version declare).

Every finding is backed by the Odoo source of both versions, or by an
Odoo rule Pontix names. When Pontix cannot tell, it says nothing rather
than guess: precision comes first.

## Stability

Pontix is before 1.0: what may change, and what stays.

- **Exit codes** `0` (done), `1` (a finding reached `--fail-on`) and `2`
  (bad input) stay as they are.
- **The JSON report** carries `schema_version`. It is raised for any change
  that can break a tool reading the report: a field removed, renamed or
  given another meaning. New fields can be added without raising it, so a
  tool should ignore fields it does not know.
- **PTX codes** are never reused for another problem. Until 1.0, what a
  code covers can still be narrowed or widened, and a finding's severity
  can change; for example, `PTX-F202` now needs a `high` or `medium` rename,
  and a `low` one is reported as `PTX-F201`.
- **The text report** is for people: its layout and wording can change at
  any time. Tools should read `--format json`, not the text.
- **Command line options** can still change before 1.0.

## Known limitations

- **One upgrade step at a time**: 18.0 → 19.0 or 19.0 → 20.0. Several
  steps (18.0 → 20.0) are not supported yet.
- **19.0 → 20.0 is a preview.** Not reported yet: the hooks OWL 3 moved out
  of `@odoo/owl` and the template directives it changed (`t-esc`,
  components' variables without `this.`).
- **Not checked yet** (also listed in every report):
  - What web client code does beyond its imports, patches and ORM calls:
    the fields it reads from records (`record.data`), services, component
    props, ORM calls whose model or fields are variables, legacy
    `odoo.define` modules, and classes Pontix cannot follow to their root
    (such as one extending a mixin call).
  - Field names in QWeb outside reports (website pages, portal, mail
    templates; their directives are checked, `PTX-X306`), and report
    variables whose model Pontix cannot tell (values a method
    returns, `t-call` with a dynamic name).
  - Python code whose model Pontix cannot tell, such as a method
    parameter, a value passed between functions, a method whose
    definitions return different things (records or a dict, an action),
    or a server action whose `model_id` names no model Pontix knows.
- **Behavior**: `PTX-P403` says a core method you override changed; it
  does not say whether your override is still right.
- **Odoo's upgrade scripts** are not read: a `PTX-D901` says a column or
  table goes away, not that its data is lost; an upgrade script may move
  it. Odoo's `upgrade_code` tool (run it first) rewrites
  some syntax too; `_sql_constraints` is still reported (`PTX-M104`),
  because a module that keeps it loses its constraints without an
  error.
- **Data in your database** (records created by users, studio
  customizations, server actions written in the UI) is not seen: Pontix
  reads source code only.

## Security

- Pontix treats every source file as untrusted input. It never imports
  or runs Python, never expands XML entities (a DTD is refused), caps the
  size of a file (10 MiB), the number of XML nodes and the nesting depth
  it follows, and never reads outside the folders you give it (symbolic
  links that lead outside are refused).
- Reports contain paths relative to those folders, never absolute paths.
- Pontix does not use the network.

Security issues: see [SECURITY.md](../SECURITY.md).
