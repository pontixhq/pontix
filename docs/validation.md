# Validation

How well Pontix finds what an Odoo upgrade breaks, measured on public
modules only. This page gives the method first, then the numbers, then
every miss and every false alarm, so that anyone can check them and run
them again.

> **The figures to quote are those of the blind rounds**, on modules drawn
> at random and kept out of development:
>
> | | Rounds 8 to 10, OCA modules | Round 11, company modules | Together |
> | --- | --- | --- | --- |
> | Modules | 15 | 10, each from another company | 25 |
> | Recall | 78.7% (37 of 47) | 75.0% (36 of 48) | 76.8% (73 of 95) |
> | Recall without the manifest version | 68.8% (22 of 32) | 68.4% (26 of 38) | 68.6% (48 of 70) |
> | Precision, errors and warnings | 95.2% (40 of 42) | 92.2% (47 of 51) | 93.5% (87 of 93) |
> | Precision, all findings | 90.6% (48 of 53) | 91.8% (56 of 61) | 91.2% (104 of 114) |
>
> Every module needs a new manifest version and Pontix never misses it, so
> the second recall says more. The rounds used four Pontix commits; see
> [Blind rounds](#blind-rounds) for the intervals and every miss. Rounds 1
> to 7 (29 modules) were also used to improve Pontix, so they flatter it.
> The files behind the numbers are in [`validation/`](validation). Values
> still marked `TODO` belong to steps not done yet.

> **Corrected on 28 December 2026.** Two mistakes made the older rounds
> look better than they were. `PTX-M003` said that old migration scripts
> "never run again"; Odoo does run them where the installed version is
> older than their folder. Seven verdicts of rounds 2 to 9 went from right
> to wrong, and five keys that asked to remove such folders were struck.
> And one finding of round 10 that the second judge had marked unsure was
> counted as right. This page used to say 100% (42 of 42) for the errors and
> warnings of rounds 8 to 10; it is 95.2% (40 of 42).

**Read this before quoting any number below.**

- **These rounds trained Pontix.** Rounds 1 to 7 were run while Pontix was
  built, and every miss that was a Pontix bug was fixed. That is why no
  miss below is a bug, and why recall here is higher than it will be on
  modules Pontix has never seen.
- **This is an internal evaluation.** Pontix Labs, the maker of Pontix, wrote
  the keys and judged the findings; no outside party has checked them. Two
  modules of round 11 have keys from two writers, and a second judge
  reviewed every finding of rounds 8 to 10 and the 14 of round 11 that
  matched no key.
- **The modules were chosen by hand**, not drawn, for rounds 1 to 7.
- **The sets are small.** The intervals next to each rate say how
  much it could move; they are wide.
- **Public modules only, one upgrade step (18.0 to 19.0).** Modules written
  for one client, and other versions, may behave differently.
- **Precision of rounds 1 to 7 rests on one judge**, checked by a second on
  40 of 180 findings only.

## Contents

- [What is measured](#what-is-measured)
- [Words used here](#words-used-here)
- [Dataset](#dataset)
- [Writing the keys](#writing-the-keys)
- [Judging](#judging)
- [Bias and independent keys](#bias-and-independent-keys)
- [Metrics](#metrics)
- [Blind rounds](#blind-rounds)
- [Results](#results)
- [False negatives](#false-negatives)
- [False positives](#false-positives)
- [Struck keys](#struck-keys)
- [Across many modules](#across-many-modules)
- [Runtime and memory](#runtime-and-memory)
- [Reproduce](#reproduce)
- [Threats to validity](#threats-to-validity)
- [History](#history)

## What is measured

- **Recall**: of the changes a module really needed for the upgrade, how
  many Pontix reports.
- **Precision**: of what Pontix reports for a module, how much is right.
- **False negatives** and **false positives**, each listed with its cause.
- **Agreement** between two people who write keys for the same module
  without seeing each other's work, to show how much the keys depend on
  who writes them.
- **Behavior on many modules at once**, where no keys exist.
- **Runtime and memory** on runs of different sizes.

## Words used here

| Word | Meaning |
| --- | --- |
| Key | One change a module had to get for the upgrade, written down before Pontix runs. |
| Required change | A change without which the module fails to install, fails to load, raises an error, loses data, or silently stops doing what it did. |
| Optional change | A change OCA made by choice when porting: style, refactoring, a new feature, a deprecated call replaced while it still works. |
| Finding | One entry of the Pontix report: a PTX code, a severity, a subject and its places. |
| Caught | A finding points at the key's file and names its cause. |
| Missed (bug) | Pontix is meant to cover the key and does not report it. |
| Missed (not covered) | The key is outside what Pontix checks by design, as listed in [Known limitations](usage.md#known-limitations). |
| Struck key | A key found wrong afterwards: the change was not required. It stays listed, struck. |

A deprecated call that still works is written as a key when Pontix is
expected to warn about it, and counted in its own column, so that the
recall of required changes is not mixed with warnings.

## Dataset

The dataset is made of OCA modules that OCA has already ported from 18.0
to 19.0, so that the 19.0 branch shows what the port needed. Round 11 does
the same with modules companies publish themselves.

**Selection.** Modules are drawn at random from the list of modules that
have a merged 19.0 port, with a recorded seed, in rounds of three to five
modules. The draw is stratified so that rounds cover different
repositories and kinds of module: accounting, stock, manufacturing,
sales and purchase, website and e-commerce, point of sale, project and
timesheet, reporting, technical. A module is replaced, and the
replacement recorded, only when:

- its 19.0 port does not exist yet or is not merged;
- the 18.0 or 19.0 branch of a dependency cannot be found;
- the port rewrote the module so much that the diff shows no single
  change per cause (recorded as "rewritten").

Only public code is used: no client module is part of the dataset.

Rounds 1 to 7:

| Item | Value |
| --- | --- |
| Odoo source | 18.0 at `e297035c02d9`, 19.0 at `b558aea35c34` |
| OCA repositories | branches `18.0` and `19.0` of the 20 repositories the rounds use; the commits in `validation/modules.csv` are those the regression suite pins, since the rounds did not record theirs |
| Pontix | `1d7186a` |
| Rounds | 7 |
| Modules | 29 |
| Keys | 143: 128 required, 15 for warnings (14 deprecated calls, 1 behavior to review); 6 struck |
| Replaced modules | 0 |

Rounds 1 to 7 were chosen by hand, before the seeded draw described
above was set; the draw applies from round 8.

## Writing the keys

For each module, before Pontix runs on it:

1. Diff the module's `18.0` and `19.0` branches.
2. For each change, find its cause in the Odoo 19.0 source (or in the
   19.0 branch of an OCA dependency): a field renamed, a model removed, a
   view rewritten, a method signature changed, a framework name removed
   or deprecated. Write the file and line of that cause as the key's
   evidence.
3. Keep the change as a key only if it is required (see above), or a
   deprecated call that still works (marked as such). List optional
   changes separately, as "not required", so that a reader sees what was
   left out and why.
4. One key per cause and file kind: the same renamed field in Python code
   and in a view gives two keys; the same renamed field in ten Python
   lines gives one.
5. Write the PTX code the key would fall under, or "none" when no code
   covers it.
6. Record when the keys were written. They are not changed after Pontix
   runs, except to strike a key found wrong, with the reason.

## Judging

After Pontix runs, two things are judged.

**Each key**: caught, missed (bug) or missed (not covered). A key is
caught when a finding points at the key's file (or at the line it gives
for a whole module, such as the manifest) and names the key's cause; the
exact line may differ. A finding that names a different cause for the
same place does not catch the key. A key caught only in part (one of two
files) counts as caught, and the missing part is listed with the false
negatives.

**Each finding** of the module, errors and warnings first, info
separately:

| Judgment | Meaning |
| --- | --- |
| Right, key | It catches a key. |
| Right, not in the keys | It is true and required, but no key had it: the keys missed it. Added to the keys afterwards, marked as found by Pontix, and left out of recall. |
| Right, not required | It is true, but the change is optional (a deprecated call, a behavior to review). |
| Wrong | It is not true for this module and these versions. |

Findings about core and dependency data (`PTX-D901` to `PTX-D903`) are not
judged per module: they say what the upgrade does to every database, not
what the module needs.

Each judgment records its reason in one line.

## Bias and independent keys

The keys are written by those who build Pontix, who know what it
checks. To measure and limit that:

- **Second writer.** At least a fifth of the modules, and at least one
  module per round, get keys from a second person, written without seeing
  the first person's keys or Pontix's output. The modules are drawn at
  random among those of the round.
- **Agreement.** For each double-keyed module: keys both wrote, keys only
  one wrote. Reported as the share of keys both wrote among all keys
  either wrote. Each difference is settled by checking the Odoo source,
  and the settled list is the one used for recall.
- **Older rounds.** A sample of modules from rounds keyed by one person
  only is keyed again by the second person, to see whether those rounds
  under-counted keys.
- **Struck keys** stay listed with the reason, never removed.
- **Pontix-found keys** (findings judged right but not in the keys) are
  listed and left out of recall, since counting them would reward Pontix
  for its own output.

### Port by the second writer (not blind)

The second person ported `sale_stock_line_customer_ref` (sale-workflow) to
19.0 on 25 November 2026, without Pontix's output: branch
`19.0-mig-sale_stock_line_customer_ref` of `Khaf-dev/sale-workflow`,
commit `ccc3878`. Each change of that port is used as a key written by
someone other than the builder who keys the blind rounds. The module is
in the corpus used during development, so it is not blind, and it is not
counted in any total.

Pontix `93c3037`, run on the 18.0 module on 10 December 2026, reported 14
findings. All 10 changes of the port were caught: the version, the models
`stock.quant.package` (renamed `stock.package`, suggested with high
confidence) and `stock.package_level` (gone) with their views and tests,
`move_ids_without_package` in Python and in an XPath, the signature of
`_prepare_procurement_values`, `product_uom` in tests, demo records in
tests, and the new merge of moves by `sale_line_id`, which the port
documents and Pontix only reports as a `PTX-P403` (info). Every error and
warning matches a change of the port (11 of 11). One `PTX-P403` (info) on
`stock.move.line.write` is not settled yet: 19.0 handles nested packages
there, while the module keeps its 18.0 logic.

## Metrics

| Metric | Formula |
| --- | --- |
| Recall | caught required keys / required keys |
| Recall, covered only | caught required keys / (required keys − missed, not covered) |
| Recall, without `PTX-M002` | the same as recall, without the keys for the manifest version |
| Deprecation recall | caught deprecated keys / deprecated keys |
| Precision, errors and warnings | right errors and warnings / errors and warnings |
| Precision, all | right findings / findings, info included |
| Key agreement | keys both writers wrote / keys either wrote |

Each rate is shown with its 95% confidence interval (Wilson score), and
with the counts it comes from, since the dataset is small.

Results are also given per PTX code and per kind of module.

## Blind rounds

Rounds drawn at random and kept out of development: Pontix is frozen at
one commit until the round's results are recorded, and no module of the
pool was looked at while Pontix was built. These are the figures to quote.

### Round 8

- **Pontix** `a1a7c67`, 8 December 2026. Odoo 18.0 `e297035c02d9`,
  19.0 `b558aea35c34`; the OCA commits are
  in `validation/modules.csv`.
- **Pool.** 286 OCA modules with a 19.0 port (a manifest in the 18.0 and
  19.0 branches, installable, version 19.0), from 23 repositories outside
  the corpus used to test Pontix during development, without the modules
  of rounds 1 to 7 and without modules named during development.
- **Draw.** Seed 20261208, one module from each of 5 kinds of module, the
  kinds shuffled by the seed: `project_version` (project),
  `stock_quant_reservation_info` (stock), `mrp_multi_level_estimate`
  (manufacturing), `social_media_base` (technical), `report_xlsx_helper`
  (reporting).
- **Keys.** Written before Pontix was run on these modules, by one of
  the builders; their SHA-256 was recorded before the run and checked
  after it. 20 keys: 14 required, 4 required in tests, 2 deprecations;
  4 negative controls. The planned second writer (`report_xlsx_helper`)
  did not key the module, so this round has no key agreement.
- **One key corrected after the run, openly.** For `project_version`,
  the key named the right line and that it must change, but the wrong
  cause: `<group expand="0">` in an inheriting view is a locator for
  the core group, not content checked by the view schema. Pontix's
  reason (`PTX-X301`) is the right one.
- **Judging.** All 17 findings were judged by the key writer and by a
  second person, who did not see the first judgments: 16 of 17 agreed at
  first, 17 of 17 after discussing the one marked unsure
  (`res.groups.category_id`, which 19.0 moves to
  `res.groups.privilege`).

| Metric | Round 8 |
| --- | --- |
| Recall | 77.8% (14 of 18; 95% CI 54.8%–91.0%) |
| Recall, covered only | 93.3% (14 of 15; 70.2%–98.8%) |
| Deprecation recall | 50.0% (1 of 2; 9.5%–90.5%) |
| Precision, errors and warnings | 100% (16 of 16; 80.6%–100%) |
| Precision, all | 100% (17 of 17; 81.6%–100%) |
| Negative controls | 4 of 4 not reported |
| Key agreement | not measured (one writer) |

Missed keys:

| Module | Key | Why |
| --- | --- | --- |
| `social_media_base` | Search views use `expand` and `string` on `<group>`, which the 19.0 view schema no longer allows: install fails | Not covered: Pontix does not check views against Odoo's RelaxNG schemas |
| `social_media_base` | Rendering a missing QWeb template raises `MissingError` in 19.0, not `ValueError`: the `except ValueError` no longer catches it | Not covered: behavior |
| `mrp_multi_level_estimate` | A test sets `uom.uom.rounding`, computed from a decimal precision in 19.0: setting it no longer changes rounding | Not covered: behavior |
| `social_media_base` | Tests write `ir.ui.menu.groups_id`, now `group_ids`, on `(menus - root)` | Covered, missed: the difference of two recordsets is not typed (the same key's `res.users.groups_id` writes were caught) |
| `social_media_base` | A view button calls `toggle_active`, deprecated in 19.0 | Not covered: `PTX-A102` reads Python calls, not view buttons |

One finding was right but not in the keys: `PTX-P403` (info) on
`ir.http.session_info`, whose core body changed.

### Round 9

- **Pontix** `dac5a90`, 8 December 2026. Odoo 18.0 `e297035c02d9`,
  19.0 `b558aea35c34`; the OCA commits are
  in `validation/modules.csv`.
- **Pool.** The pool of round 8 without its 5 drawn modules and without
  `product_secondary_unit`, which earlier results named: 280 modules.
- **Draw.** Seed `00012502`, chosen by the second person, one module from
  each of 5 kinds: `website_sale_b2x_alt_price` (e-commerce),
  `stock_lot_condition` (stock), `queue_job_subscribe` (technical),
  `report_qweb_parameter` (reporting), `project_task_default_stage`
  (project).
- **Keys.** Written before Pontix was run on these modules, by one of
  the builders; their SHA-256 was recorded before the run and checked
  after it. 14 keys: 9 required, 4 required in tests, 1 behavior;
  5 negative controls. No second writer.
- **Judging.** All 17 findings were judged by the key writer and by a
  second person: 16 of 17 agreed. The second person marked one unsure:
  the `PTX-P403` (info) on `product.template._get_combination_info`,
  which repeats an override that `PTX-P402` already reports as an error.
  It is counted as not right below. Both had judged the `PTX-M003` right;
  it is wrong (corrected on 28 December 2026).

| Metric | Round 9 |
| --- | --- |
| Recall | 85.7% (12 of 14; 95% CI 60.1%–96.0%) |
| Recall, covered only | 92.3% (12 of 13; 66.7%–98.6%) |
| Deprecation recall | no deprecation keys |
| Precision, errors and warnings | 92.3% (12 of 13; 66.7%–98.6%) |
| Precision, all | 88.2% (15 of 17; 65.7%–96.7%) |
| Negative controls | 5 of 5 not reported (one of them only because its file was not read, see below) |
| Key agreement | not measured (one writer) |

Missed keys:

| Module | Key | Why |
| --- | --- | --- |
| `website_sale_b2x_alt_price` | A template extends `website_sale.product_price` at `//div[@itemprop='offers']`, which 19.0 no longer has: install fails | Covered, missed: the file's root element is `<data>`, which Odoo accepts and Pontix's XML reader skipped, so the whole file went unread |
| `report_qweb_parameter` | Tests render a report that only demo data creates, by its report name with `_render` | Not covered: `PTX-T802` reads `_get_report_from_name`, not `_render` |

One key was found with another severity: `project.group_project_rating`
in `groups=` is reported as an error (`PTX-R601`), while 19.0 only logs a
warning and hides the fields from every user.

Wrong finding: `PTX-M003` on `migrations/18.0.1.0.1`, whose scripts still
run on a database that has an older version of the module.

Right but not in the keys: three `PTX-P403` (info) on overrides whose core
body changed.

### Round 10

- **Pontix** `93c3037`, 9 December 2026, rebuilt from a clean clone of
  that commit. Odoo 18.0 `e297035c02d9`, 19.0 `b558aea35c34`; the OCA commits are
  in `validation/modules.csv`.
- **Pool.** The pool of round 8 without the 17 modules of
  `dikecualikan.json` (the exclusions of round 9, its 5 drawn modules,
  and the modules named while batches 52 and 53 were reviewed): 269
  modules.
- **Draw.** Seed `00010106`, chosen by the second person:
  `fetchmail_thread_default` (technical), `mrp_subcontracting_purchase_link`
  (manufacturing), `stock_location_lockdown` (stock),
  `product_template_multi_link` (e-commerce), `report_context`
  (reporting).
- **Keys.** Written before Pontix was run on these modules, by one of the
  builders; their SHA-256 was recorded before the run and checked after
  it. 16 keys: 6 required, 5 required in tests, 1 data constraint
  (`_sql_constraints`), 3 behavior (2 of them in tests), 1 deprecation;
  5 negative controls. No second writer.
- **Judging.** All 19 findings were judged by the second person. One stays
  unsure and counts as not right: the `PTX-X305` on `string`, which names
  the same `<group>` as the one on `expand`. Three
  verdicts were changed, with the second person's agreement, after
  checking the Odoo source and the OCA port: `PTX-A102` on `read_group`
  from unsure to right (the port moves to `_read_group`), and the two
  `PTX-R601` below from right to wrong.

| Metric | Round 10 |
| --- | --- |
| Recall | 73.3% (11 of 15; 95% CI 48.0%–89.1%) |
| Recall, covered only | 91.7% (11 of 12; 64.6%–98.5%) |
| Deprecation recall | 100% (1 of 1; 20.7%–100%) |
| Precision, errors and warnings | 92.3% (12 of 13; 66.7%–98.6%) |
| Precision, all | 84.2% (16 of 19; 62.4%–94.5%) |
| Negative controls | 5 of 5 not reported |
| Key agreement | not measured (one writer) |

Missed keys:

| Module | Key | Why |
| --- | --- | --- |
| `mrp_subcontracting_purchase_link` | Tests write `product_uom` on `purchase.order.line`, now `product_uom_id` | Covered, missed: the values sit in `(0, 0, {...})` commands built by a list comprehension, which Pontix does not follow |
| `fetchmail_thread_default` | Tests fill `test_mail`'s `MAIL_TEMPLATE` without `date=`, which 19.0's template needs: `KeyError` | Not covered: the content of a string from another module and its `format` arguments are not read |
| `fetchmail_thread_default` | Context key `mail_create_nosubscribe` no longer keeps the author from following in `message_post`; 19.0 reads `mail_post_autofollow_author_skip` | Not covered: what context keys mean is not modeled |
| `stock_location_lockdown` | Tests take `stock.quant.search([])[0]`, which only demo data fills: `IndexError` | Not covered: depends on database content, not on a name that is gone |

Wrong findings: two `PTX-R601` (info) in demo data on
`product.product_product_7_product_template` and
`product.product_product_9_product_template`. Odoo creates these external
ids itself, for the parent record of an `_inherits` model, when it loads
`product.product_product_7` and `product.product_product_9`; Pontix does
not know that rule.

One key was reported twice: `<group expand="1" string="...">` in a
search view gives one `PTX-X305` per attribute. The suggestion on
`stock.move.name` (rename to `inventory_name`, low confidence) is wrong:
the port deletes the value.

Right but not in the keys: four `PTX-P403` (info) on overrides whose
core body changed.

### Round 11

The first round on modules from outside OCA: each comes from another
company that publishes its Odoo modules.

- **Pontix** `bd690d3`, 28 December 2026. Odoo 18.0 `ca60c00be375`, 19.0
  `aa255c890a23`; the companies' commits are in `validation/modules.csv`.
- **Pool.** 1,014 modules of 12 companies: public, under an open source
  licence, with a 19.0 port that changes more than the manifest, and with
  public dependencies. During development Pontix ran over these
  repositories as a whole, to look for crashes and false alarms; modules
  whose findings or code were read then were left out.
- **Draw.** Seed `11001100`, chosen by the second person after the hashes of
  the pool and the script were recorded: one module from each of 10
  companies.
- **Keys.** Written before Pontix ran on these modules, with their SHA-256
  recorded first. 52 keys: 33 required, 3 required for data, 8 required in
  tests, 4 behavior, 4 deprecations; 21 negative controls.
- **Second writer.** The second person wrote keys for `om_hospital` and
  `openeducat_fees` without seeing the first ones, helped by a sandbox: it
  takes the 19.0 port, puts one change back to 18.0, installs the module in
  Odoo 19 and shows what breaks. The first writer built the sandbox, after
  its own keys were fixed. Both named the same 10 causes (10 of 10), and
  differed on the kind or severity of three. Both also missed three about
  demo data in tests, two of them in these modules; they were added when the
  lists were merged, before Pontix ran. Without them, recall is 75.6% (34 of
  45).
- **Judging.** 47 of the 61 findings matched a key. The other 14 were judged
  by both, apart: they agreed on 10. The four differences were settled in
  the Odoo source, two of them also by running Odoo 19. In three the second
  person was right; the fourth, right but double for one and unsure for the
  other, counts as wrong. The second person judged from the sandbox and the
  module's code, not from the Odoo source; the first checked the claims that
  change a number there.

| Metric | Round 11 |
| --- | --- |
| Recall | 75.0% (36 of 48; 95% CI 61.2%–85.1%) |
| Recall, covered only | 100% (36 of 36; 90.4%–100%) |
| Recall, without `PTX-M002` | 68.4% (26 of 38; 52.5%–80.9%) |
| Deprecation recall | 75.0% (3 of 4; 30.1%–95.4%) |
| Precision, errors and warnings | 92.2% (47 of 51; 81.5%–96.9%) |
| Precision, all | 91.8% (56 of 61; 82.2%–96.4%) |
| Negative controls | 21 of 21 not reported |
| Key agreement | 100% (10 of 10; 72.2%–100%), on 2 modules |

Missed keys, all outside what Pontix covered at `bd690d3`:

| Module | Key | Why |
| --- | --- | --- |
| `om_hospital`, `rma` | An action sets `target` to `inline`, which 19.0 no longer accepts: install fails | Removed selection keys were not checked. Covered since by `PTX-F208` |
| `session_redis` | Five keys on how `odoo.http` keeps sessions and what became of `lazy_property` | Framework classes other than models are not read; behavior |
| `openeducat_fees`, `rma` | A product may have no category in 19.0, and the code counts on one | A required field that became optional is not checked |
| `openeducat_fees` | A test expects `search([])` to find demo records | Depends on database content, not on a name that is gone |
| `rma` | `stock.move.name` is gone, read from a method parameter | Pontix cannot tell the parameter's model |
| `rma` | `stock.move.group_id` is gone, read as a key of a values dictionary | Keys read from such dictionaries are not checked |
| `ow_mail` (deprecated) | Routes with `type="json"`, now `jsonrpc` | The route type was not checked. Covered since by `PTX-A102` |

Wrong findings:

| Module | Finding | Why |
| --- | --- | --- |
| `ow_mail`, `rma` | `PTX-M003`: old migration scripts "never run again" | They do where the installed version is older than the folder. Now an info that says so |
| `ow_mail` | `PTX-A101` on `_transient_max_hours` | Still there for transient models, where it is read. Fixed since |
| `rma` | `PTX-F201` on a path through `move_ids_without_package` | Repeats the XPath that `PTX-X301` reports just above it. Fixed since |
| `rma` | `PTX-P403` (info) on `stock.warehouse.write` | Core only tidied the method up; it does the same |

One finding was right with wrong places: `PTX-A102` on `self._context` in
`rma` pointed at 9 lines, 7 of which only read a local copy. Fixed since.
One severity differs from the key: `uom_po_id` in demo data, an error for
Pontix, a warning in the key.

Right but not in the keys: nine `PTX-P403` (info). One of them pointed at a
change every key had missed: in 19.0, linking a contact to a company
without an address fills in the company's address.

## Results

Rounds 1 to 7, which were also used to improve Pontix.

### Per module

| Round | Module | Repository | Keys | Caught | Missed (bug) | Missed (not covered) | Right, not in keys | Wrong | Second writer |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | hr_timesheet_sheet | timesheet | 5 | 5 | 0 | 0 | 0 | 0 | planned |
| 1 | account_check_deposit | account-financial-tools | 2 | 2 | 0 | 0 | 0 | 0 | no |
| 1 | mrp_lot_number_propagation | manufacture | 9 | 9 | 0 | 0 | 0 | 0 | no |
| 2 | pos_edit_order_line | pos | 4 | 3 | 0 | 1 | 0 | 0 | planned |
| 2 | product_contract | contract | 8 | 6 | 0 | 2 | 0 | 1 | no |
| 2 | pos_partner_birthdate | pos | 3 | 2 | 0 | 1 | 0 | 0 | no |
| 3 | project_key | project | 4 | 4 | 0 | 0 | 0 | 0 | no |
| 3 | crm_phonecall | crm | 6 | 6 | 0 | 0 | 1 | 0 | no |
| 3 | stock_move_location | stock-logistics-warehouse | 8 | 8 | 0 | 0 | 0 | 0 | planned |
| 4 | account_payment_order | bank-payment | 9 | 9 | 0 | 0 | 0 | 1 | no |
| 4 | website_sale_product_minimal_price | e-commerce | 6 | 5 | 0 | 1 | 0 | 0 | planned |
| 4 | quality_control_oca | manufacture | 7 | 7 | 0 | 0 | 0 | 0 | no |
| 4 | crm_claim | crm | 3 | 3 | 0 | 0 | 0 | 0 | no |
| 4 | product_set | product-attribute | 5 | 5 | 0 | 0 | 1 | 0 | no |
| 5 | account_asset_management | account-financial-tools | 6 | 4 | 0 | 2 | 0 | 1 | no |
| 5 | website_form_require_legal | website | 4 | 4 | 0 | 0 | 0 | 0 | planned |
| 5 | mrp_multi_level | manufacture | 7 | 7 | 0 | 0 | 1 | 1 | no |
| 5 | contract_line_successor | contract | 1 | 1 | 0 | 0 | 0 | 0 | no |
| 5 | pos_product_display_default_code | pos | 4 | 3 | 0 | 1 | 0 | 0 | no |
| 6 | account_banking_mandate | bank-payment | 5 | 5 | 0 | 0 | 0 | 0 | no |
| 6 | report_csv | reporting-engine | 3 | 2 | 0 | 1 | 0 | 0 | no |
| 6 | mis_builder_budget | mis-builder | 3 | 3 | 0 | 0 | 0 | 0 | planned |
| 6 | crm_lead_to_task | crm | 1 | 1 | 0 | 0 | 0 | 0 | no |
| 6 | stock_secondary_unit | stock-logistics-warehouse | 7 | 6 | 0 | 1 | 2 | 1 | no |
| 7 | account_move_name_sequence | account-financial-tools | 4 | 4 | 0 | 0 | 1 | 1 | no |
| 7 | account_payment_return | account-payment | 3 | 3 | 0 | 0 | 0 | 0 | no |
| 7 | account_tax_balance | account-financial-reporting | 5 | 5 | 0 | 0 | 1 | 0 | planned |
| 7 | purchase_sale_inter_company | multi-company | 8 | 7 | 0 | 1 | 0 | 0 | no |
| 7 | crm_timesheet | timesheet | 3 | 2 | 0 | 1 | 5 | 0 | no |

### Totals

| Metric | Value | 95% interval | Counts |
| --- | --- | --- | --- |
| Recall | 90.6% | 84.3% to 94.6% | 116 of 128 required keys |
| Recall, covered only | 100% | 96.8% to 100% | 116 of 116: all 12 misses are outside what Pontix covers |
| Deprecation recall | 100% | 79.6% to 100% | 15 of 15 keys for warnings |
| Precision, errors and warnings | 96.7% | 92.9% to 98.5% | 174 of 180 findings right |
| Precision, all | 97.5% | 94.6% to 98.8% | 231 of 237 findings right (57 info) |

Of the 180 errors and warnings, 19 are right but not required (deprecated
calls, behavior to review), and 12 are right but
were in no key: the keys missed them (see [Results per module](#per-module)).

A second person judged a random sample of 40 of the 180 findings (seed
20261207, at least one per PTX code) without seeing the first judgments:
38 of 40 agreed at first (95%, 83.5% to 98.6%). The two differences came
from comparing line numbers with the 19.0 port, where code moves; checked
against the change itself, both findings were right, and both judges
agreed on 40 of 40. Two of the 40 are `PTX-M003` findings that both judged
right and that are wrong: two judges who agree can both be mistaken.

### Per PTX code

| Code | Findings (errors and warnings) | Wrong |
| --- | --- | --- |
| PTX-M002 | 29 | 0 |
| PTX-F202 | 27 | 0 |
| PTX-F201 | 25 | 0 |
| PTX-A102 | 18 | 0 |
| PTX-R601 | 12 | 0 |
| PTX-T802 | 10 | 0 |
| PTX-M104 | 8 | 0 |
| PTX-A101 | 8 | 0 |
| PTX-X301 | 8 | 0 |
| PTX-M102 | 7 | 0 |
| PTX-M003 | 6 | 6 |
| PTX-M101 | 4 | 0 |
| PTX-J101 | 4 | 0 |
| PTX-M001 | 3 | 0 |
| PTX-J202, PTX-P401, PTX-P402 | 2 each | 0 |
| PTX-A103, PTX-A104, PTX-J301, PTX-M007, PTX-P403 | 1 each | 0 |

Keys per code are not counted yet: the keys were written per change, and
some name no single code.

### What each code rests on

Findings judged right, info included, of all judged findings of that code.
Only the blind column shows how a code does on modules Pontix had not seen,
and most of its counts are too small to say much.

| Code | Blind rounds 8 to 11 | Rounds 1 to 7 |
| --- | --- | --- |
| PTX-A101 | 1 of 2 | 8 of 8 |
| PTX-A102 | 7 of 7 | 18 of 18 |
| PTX-A103 | - | 1 of 1 |
| PTX-A104 | - | 1 of 1 |
| PTX-D904 | 1 of 1 | - |
| PTX-F201 | 8 of 9 | 25 of 25 |
| PTX-F202 | 9 of 9 | 27 of 27 |
| PTX-J101 | 1 of 1 | 4 of 4 |
| PTX-J102 | 1 of 1 | - |
| PTX-J202 | 3 of 3 | 2 of 2 |
| PTX-J301 | - | 1 of 1 |
| PTX-M001 | - | 3 of 3 |
| PTX-M002 | 25 of 25 | 29 of 29 |
| PTX-M003 | 0 of 3 | 0 of 6 |
| PTX-M007 | 1 of 1 | 1 of 1 |
| PTX-M101 | - | 4 of 4 |
| PTX-M102 | 4 of 4 | 7 of 7 |
| PTX-M104 | 10 of 10 | 8 of 8 |
| PTX-P401 | - | 2 of 2 |
| PTX-P402 | 1 of 1 | 6 of 6 |
| PTX-P403 | 17 of 19 | 54 of 54 |
| PTX-R601 | 1 of 3 | 12 of 12 |
| PTX-T802 | 7 of 7 | 10 of 10 |
| PTX-X301 | 3 of 3 | 8 of 8 |
| PTX-X305 | 4 of 5 | - |

Never judged in a round (24 of 49): `PTX-A105`, `PTX-A106`, `PTX-A107`,
`PTX-D901`, `PTX-D902`, `PTX-D903`, `PTX-D905`, `PTX-F203`, `PTX-F205`,
`PTX-F206`, `PTX-F207`, `PTX-F208`, `PTX-J201`, `PTX-J203`, `PTX-J302`,
`PTX-J401`, `PTX-J402`, `PTX-M004`, `PTX-M005`, `PTX-M006`, `PTX-M103`,
`PTX-P404`, `PTX-R602`, `PTX-X306`.
These rest on their own tests, the Odoo source, and runs on many modules
without keys.

A `PTX-P403` was judged right in rounds 1 to 10 when the core code had
changed, not only when it does something else. Round 11 asked for the
second, and one of its ten failed; the older ones were not judged again.

## False negatives

Every key Pontix missed, with its cause and whether a fix is planned.

Every miss of the current build is outside what Pontix covers. Misses
that were Pontix bugs when a round was run were fixed since, which is why
this table shows none (see [Threats to validity](#threats-to-validity)).

| Module | Key | Cause | Kind | Status |
| --- | --- | --- | --- | --- |
| pos_edit_order_line | POS model methods renamed in JavaScript (`get_order` to `getOrder`, and others) | Logic of JavaScript is not read | not covered | not planned |
| product_contract | `this.action` no longer inherited by the field component | Logic of JavaScript is not read | not covered | not planned |
| product_contract | Many2one values became objects in the web client | Logic of JavaScript is not read | not covered | not planned |
| pos_partner_birthdate | `birthdate_date` is a Luxon date in the 19.0 point of sale | Logic of JavaScript is not read | not covered | not planned |
| website_sale_product_minimal_price | `website.pricelist_id` gone | Records returned by a method of another model are not typed | not covered | recorded |
| account_asset_management | `account.account.deprecated` gone, used in `domain=` of fields | Domains given to Python field definitions are not read | not covered | candidate |
| account_asset_management | `odoo.fields.date` gone (it came from `from datetime import date`) | Names a framework module imports are not followed | not covered | candidate |
| pos_product_display_default_code | Test tours import `@point_of_sale/../tests/...`, moved | JavaScript tests are not read | not covered | candidate |
| report_csv | Demo report reached through `_get_report_from_name` | Only `env.ref` reaches records in tests | not covered | candidate |
| stock_secondary_unit | Decimal precision `Product Unit of Measure` renamed `Product Unit` | Decimal precision names are not checked | not covered | candidate |
| purchase_sale_inter_company | Context key `disable_cancel_warning` no longer read by sale | Behavior, not visible statically | not covered | not planned |
| crm_timesheet | `groups_id` on `cls.user`, set by a test class of another module | Attributes set by classes of other modules are not typed | not covered | recorded |

## False positives

Every finding judged wrong, with its cause.

In rounds 1 to 7, the six `PTX-M003` findings: they said that the scripts of
old migration folders never run again, which is not so for a database with
an older version of the module. The blind rounds list theirs under [Round
9](#round-9), [Round 10](#round-10) and [Round 11](#round-11). Six findings
of `crm_timesheet` (models, fields and methods of
`project_timesheet_time_control`) are right for the module as written but
follow from one renamed dependency: they go away once `depends` names
`hr_timesheet_time_control`, which `PTX-M001` suggests.

## Struck keys

| Module | Key | Why struck |
| --- | --- | --- |
| crm_timesheet | Override of `_compute_partner_id` dropped in the port | The core method is the same in 18.0 and 19.0: OCA dropped it by choice. |
| account_payment_order, account_asset_management, mrp_multi_level, stock_secondary_unit, account_move_name_sequence | Remove the `migrations/18.0.*` folders (5 keys) | Odoo still runs those scripts where the installed version is older than the folder. Struck on 28 December 2026. |

## Across many modules

The keyed modules are few. To see how Pontix behaves on many modules at
once, it also runs on whole OCA repositories, without keys:

- every repository of the dataset, with the OCA repositories they depend
  on given in both versions;
- a random sample of findings, drawn with a recorded seed and stratified
  by PTX code (at least `TODO` per code that appears), is judged by hand
  as above, to estimate precision where no keys exist;
- crashes, timeouts and findings whose message is malformed are counted
  separately.

| | Value |
| --- | --- |
| Repositories | 10 OCA repositories, branch 18.0, without `--deps-to` |
| Modules checked | 813 |
| Findings (errors, warnings, info) | 1391, 946, 928, plus core data |
| Sample judged | `TODO` |
| Wrong in the sample | `TODO` |
| Crashes or timeouts | 0 |

## Runtime and memory

| Run | Modules | Wall time | Peak memory |
| --- | --- | --- | --- |
| One small module (crm_lead_to_task, with crm in both versions) | 1 | 2.37 s | 351 MiB |
| One round (round 7, with 7 repositories in both versions) | 5 | 2.90 s | 394 MiB |
| One OCA repository (sale-workflow) | 181 | 4.18 s | 455 MiB |
| All OCA repositories of the corpus | 813 | 9.63 s | 600 MiB |

Every run reads the Odoo 18.0 and 19.0 sources in full, which is most of
the time of a small run.

Protocol: a release build; one run to warm the file cache, then five runs,
of which the median wall time and the highest peak memory are shown.
Peak memory is the maximum resident set size on Linux and the peak
working set on Windows.

| Machine | Value |
| --- | --- |
| CPU | 2 virtual cores, Intel Xeon at 2.10 GHz |
| Memory | 7 GiB |
| Disk | cloud virtual disk |
| Operating system | Linux 6.18 |

## Reproduce

The files behind the numbers are in [`validation/`](validation):

| File | Content |
| --- | --- |
| `modules.csv` | Round, module, repository, commits, seed and Pontix commit. |
| `keys.csv` | The 102 keys of rounds 8 to 11: place, change, evidence in the Odoo source, kind, expected code, result and why. |
| `controls.csv` | The 35 negative controls of rounds 8 to 11. |
| `findings.csv` | All 351 findings judged in rounds 1 to 11: verdict, what the second judge first said, and why. |
| `count.py` | Counts every rate of rounds 8 to 11, and the table per code, from these files. |

```sh
python3 docs/validation/count.py
```

The files were translated to English for this page. Those of round 11 hold
places, findings and keys only; the companies' code stays in their
repositories. The keys of rounds 1 to
7 are not published: those rounds trained Pontix, and their figures are not
the ones to quote. `regression/run.sh` fetches the commits of rounds 1 to 10 and
runs the current Pontix on them; its report differs from the one a round
judged, since Pontix changed.

## Threats to validity

- **Who writes the keys.** Pontix Labs itself. The second writer and
  the agreement rate measure that bias, and do not remove it. The keys of
  rounds 1 to 7 missed 12 required or useful changes that Pontix found:
  the keys are incomplete too.
- **The rounds trained Pontix.** Rounds 1 to 7 were run during
  development, and each miss that was a Pontix bug was fixed. Their
  recall is therefore higher than on modules Pontix has never seen.
  Rounds from 8 on, drawn at random and kept out of development until
  their result is recorded, give the figure to quote.
- **Chosen modules.** Rounds 1 to 7 were picked by hand; the seeded draw
  starts with round 8.
- **One writer for most modules.** The second writer keyed 2 of the 25 blind
  modules, none in rounds 8 to 10. One port written by the second person
  without Pontix agrees with it, but that module is not blind (see
  [Port by the second writer](#port-by-the-second-writer-not-blind)).
- **The sandbox sees less than a reader.** It tests only what the port
  changed: what the port forgot, JavaScript, and errors no test reaches do
  not show. It was built by the first writer.
- **Both judges can be wrong.** `PTX-M003` was judged right seven times by
  one judge or both before a second look at the Odoo source.
- **Published modules are not client modules.** Round 11 adds modules of
  companies, but still ones they chose to publish; code written for one
  client may use patterns these avoid.
- **The published port is taken as the reference.** A port can miss a required
  change, or make one in an unusual way; keys are checked against the
  Odoo source to limit that, not against OCA alone.
- **Small numbers.** Rates come with their intervals and counts; a
  difference of a few points between two runs may be noise.
- **One upgrade step.** 18.0 to 19.0 only.
- **Static reading only.** Recall says how many required changes Pontix
  reports, not whether the module works once they are made: behavior
  changes (`PTX-P403`) still need testing on a copy of the database.
- **Pontix changes over time.** Each result names the Pontix commit it
  comes from; results of older commits are kept in the history below.

## History

| Date | Pontix commit | Modules | Recall | Precision (errors and warnings) | Notes |
| --- | --- | --- | --- | --- | --- |
| 2026-12-07 | `1d7186a` | 29 | 90.6% (116 of 128) | 96.7% (174 of 180) | First run of this protocol; rounds 1 to 7, also used during development. |
| 2026-12-08 | `a1a7c67` | 5 | 77.8% (14 of 18) | 100% (16 of 16) | Blind round 8, drawn with seed 20261208; keys from one writer. |
| 2026-12-09 | `dac5a90` | 5 | 85.7% (12 of 14) | 92.3% (12 of 13) | Blind round 9, drawn with seed 00012502; keys from one writer. |
| 2026-12-09 | `93c3037` | 5 | 73.3% (11 of 15) | 92.3% (12 of 13) | Blind round 10, drawn with seed 00010106; keys from one writer. |
| 2026-12-10 | `93c3037` | 1 | 100% (10 of 10) | 100% (11 of 11) | Port written by the second writer without Pontix; not blind, not counted. |
| 2026-12-28 | `bd690d3` | 10 | 75.0% (36 of 48) | 92.2% (47 of 51) | Blind round 11, drawn with seed 11001100; modules of 10 companies, two of them with keys from two writers. Older precision figures corrected the same day. |
