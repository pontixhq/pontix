# Pontix

Pontix analyses custom Odoo modules and predicts what will break, and why,
when you upgrade to a new Odoo version, with evidence from the target Odoo
source. It is built by Pontix Labs.

Guides, and a fix for every finding: **https://pontixhq.github.io/docs/**

> Status: early development. Being tested on real migrations before a
> first release.

## Workspace

| Crate | Purpose | License |
| --- | --- | --- |
| `pontix-core` | Shared data types: symbols, changes, findings (PTX codes) | Apache-2.0 |
| `pontix-parsers` | Python and XML parsers for Odoo source | Apache-2.0 |
| `pontix-index` | Finds modules, installs them as Odoo would, and indexes their models | Apache-2.0 |
| `pontix-diff` | Compares two indexed Odoo versions: what changed, and likely renames | Apache-2.0 |
| `pontix-scan` | Finds what custom modules rely on in core, and what an upgrade breaks | FSL-1.1-ALv2 |
| `pontix-cli` | The `pontix` command line tool | FSL-1.1-ALv2 |

Apache-2.0 crates never depend on FSL crates.

## Install

No prebuilt binaries yet. With [Rust](https://rustup.rs) 1.98 or newer:

```sh
cargo install --path crates/pontix-cli --locked
```

Linux, macOS and Windows (PowerShell, cmd) are covered in
[docs/usage.md](https://github.com/pontixhq/pontix/blob/main/docs/usage.md#what-you-need), with how to write paths in
each shell.

## Usage

`pontix plan` checks custom modules for an upgrade to the next Odoo version.
It needs the Odoo source of both versions (folders with `odoo/release.py`)
and reads code only: it never runs module code or downloads anything.

```sh
pontix plan --from 18.0 --to 19.0 \
  --core-from ~/odoo/18.0 --core-to ~/odoo/19.0 \
  --addons ~/client/custom

# Third-party modules the custom ones depend on (OCA and others): give
# them in both versions. They are not upgraded; a module only in --deps
# is reported as gone from the target version.
pontix plan ... --deps ~/oca/18.0/sale-workflow --deps-to ~/oca/19.0/sale-workflow

# After porting: what the port loses of the data the old modules stored
pontix plan ... --addons ~/client/custom --ported ~/client/custom-19

# JSON for tools and AI agents
pontix plan ... --format json --output plan.json

# In CI: exit 1 when there is an error
pontix plan ... --fail-on error
```

Each finding has a PTX code, a severity, where the custom module refers to
core, and where core declares it in each version. Exit codes: 0 done, 1 a
finding reached `--fail-on`, 2 bad input. A report always lists what Pontix
does not check yet; no finding does not mean the upgrade is safe.

The full guide — options, how modules and dependencies are checked, the
text and JSON reports, every PTX code, and the known limitations — is in
[docs/usage.md](https://github.com/pontixhq/pontix/blob/main/docs/usage.md).

## Example

The OCA module `stock_picking_invoicing` (from
[OCA/account-invoicing](https://github.com/OCA/account-invoicing), branch
18.0), checked for 19.0 with the two OCA repositories it depends on given as
`--deps`/`--deps-to`. Shortened (`...`); every error and warning below matches a
change OCA made when it ported the module to 19.0.

```text
Pontix plan 18.0 -> 19.0 · 1 module(s) checked

Custom modules: 9 error(s) · 2 warning(s) · 8 info
  code break 11 · data loss 0 · data risk 0 · behavior 0 · housekeeping 0
Core and dependency data: 0 error(s) · 104 warning(s) · 25 info

stock_picking_invoicing
  ERROR  PTX-M002  Manifest version 18.0.2.0.3 is not a 19.0 version: Odoo skips the module without an error.
         at: stock_picking_invoicing/__manifest__.py:1
         evidence: Odoo rule: odoo/modules/module.py, adapt_version and the installable check
  ERROR  PTX-F201  Field product.product.uom_po_id does not exist in 19.0 (path product_id.uom_po_id in Python code, attribute).
         at: stock_picking_invoicing/models/stock_move.py:55
         evidence: [18.0] addons/product/models/product_template.py:129 · gone in 19.0
  ...
  ERROR  PTX-F202  Field product.supplierinfo.product_uom does not exist in 19.0 (path product_uom in Python code, attribute).
         at: stock_picking_invoicing/models/stock_move.py:91
         evidence: [18.0] addons/product/models/product_supplierinfo.py:33 · gone in 19.0
         suggestion: product.supplierinfo.product_uom_id (high)
  ERROR  PTX-A101  odoo.fields.first does not exist in 19.0 (used through an imported module).
         at: stock_picking_invoicing/models/stock_move.py:38, stock_picking_invoicing/models/stock_move.py:61, stock_picking_invoicing/models/stock_move.py:79, (+4)
         evidence: [18.0] odoo/fields.py:74 · gone in 19.0
  WARN   PTX-A102  BaseModel.read_group is deprecated in 19.0 (called on stock.picking records): it still works, but core warns that it will go.
         at: stock_picking_invoicing/models/stock_picking_type.py:19
         evidence: [18.0] odoo/models.py:2819 · [19.0] odoo/orm/models.py:2754
  INFO   PTX-P403  Core logic this override of stock.picking.action_assign extends changed in 19.0: check its behavior.
         at: stock_picking_invoicing/models/stock_picking.py:40
         evidence: [18.0] addons/stock/models/stock_picking.py:1190 · [19.0] addons/stock/models/stock_picking.py:1233
  ...

Core and dependency data (every database with these modules installed)
  account        0 error(s) · 39 warning(s) · 4 info  (PTX-D901 39, PTX-D902 4)
  base           0 error(s) · 17 warning(s) · 8 info  (PTX-D901 19, PTX-D902 1, PTX-D903 5)
  stock          0 error(s) · 24 warning(s) · 7 info  (PTX-D901 31)
  ...
  Every finding: --core-data full, or --format json.

Not checked: what web client code does beyond its imports, patches and ORM calls, qweb outside reports, untyped python.
No finding is not the same as safe: test the upgrade on a copy of the database.
```

`at:` is where the module says it, `evidence:` where Odoo declares it in each
version. How to read every part of the report, and the JSON form for tools and
AI agents, is in [docs/usage.md](https://github.com/pontixhq/pontix/blob/main/docs/usage.md#reading-the-text-report).

## What it checks

Odoo's guide to [upgrading a customized database](https://www.odoo.com/documentation/master/developer/howtos/upgrade_custom_db.html)
lists what usually keeps custom modules from installing on the new version.
Pontix looks for each of these before you install:

| Odoo's list | Pontix |
|---|---|
| Invalid module dependencies | `PTX-M001`, and a manifest of another series (`PTX-M002`) |
| Syntax changes: assets, OWL updates, `attrs` | Manifest `assets` that need core files or bundles gone from the target (`PTX-J401`, `PTX-J402`); OWL imports, templates and components (`PTX-J101` to `PTX-J302`). `attrs` went away before 18.0, the first version Pontix reads |
| Standard fields, models and views gone or renamed | `PTX-F201`, `PTX-F202`, `PTX-M101`, `PTX-M102`, `PTX-R601` |
| XPaths that moved or were removed from views | `PTX-X301`, and `PTX-J202` for OWL templates |
| Methods renamed or removed | `PTX-P401` to `PTX-P404`, `PTX-A101` |

It also reports what installs but behaves differently, such as values Odoo
no longer reads and data at risk. Every code is in
[docs/usage.md](https://github.com/pontixhq/pontix/blob/main/docs/usage.md#ptx-codes).

Pontix found that a migration script in OCA's `product_set` was never run by
Odoo, so packaging data would be dropped on upgrade. The fix was merged in
[OCA/product-attribute#2574](https://github.com/OCA/product-attribute/pull/2574).

## Stability

Pontix is before 1.0. Exit codes (0, 1, 2) stay as they are, and the JSON
report carries a `schema_version` that is raised for any change that can break
a tool reading it. The text report is for people and may change at any time,
and the meaning of a PTX code can still be narrowed or widened. See
[Stability](https://github.com/pontixhq/pontix/blob/main/docs/usage.md#stability).

## License

Pontix is open source in two parts:

- `pontix-core`, `pontix-parsers`, `pontix-index` and `pontix-diff` are under
  the [Apache License 2.0](https://github.com/pontixhq/pontix/blob/main/LICENSE-APACHE).
- `pontix-scan` and `pontix-cli` are under the
  [Functional Source License 1.1, ALv2 Future License](https://github.com/pontixhq/pontix/blob/main/LICENSE-FSL.md)
  (FSL-1.1-ALv2). You may use, copy, modify and redistribute them for any
  purpose except a *Competing Use*: making them available to others in a
  commercial product or service that substitutes for Pontix or offers the
  same or substantially similar functionality. The license names as
  permitted your internal use, non-commercial education and research, and
  professional services you provide to a licensee using the software. Each
  version becomes Apache-2.0 two years after it is made available.

This summary is not legal advice: the license texts decide.

## Development

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Security issues: see [SECURITY.md](https://github.com/pontixhq/pontix/blob/main/SECURITY.md).

"Odoo" is a trademark of Odoo S.A. Pontix is not affiliated with or endorsed by Odoo S.A.
