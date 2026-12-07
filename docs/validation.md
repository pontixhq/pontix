# Validation

How well Pontix finds what an Odoo upgrade breaks, measured on public
modules only. This page gives the method first, then the numbers, then
every miss and every false alarm, so that anyone can check them and run
them again.

> Draft: the method is set; values marked `TODO` are filled in when the
> first full run of this protocol is done.

## Contents

- [What is measured](#what-is-measured)
- [Words used here](#words-used-here)
- [Dataset](#dataset)
- [Writing the keys](#writing-the-keys)
- [Judging](#judging)
- [Bias and independent keys](#bias-and-independent-keys)
- [Metrics](#metrics)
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
to 19.0, so that the 19.0 branch shows what the port needed.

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

| Item | Value |
| --- | --- |
| Odoo source | 18.0 at `TODO`, 19.0 at `TODO` |
| OCA repositories | `TODO` (branch and commit per repository) |
| Pontix | `TODO` (commit) |
| Rounds | `TODO` |
| Modules | `TODO` |
| Keys (required, deprecated, struck) | `TODO` |
| Replaced modules | `TODO`, with reasons |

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

The keys are written by the people who build Pontix, who know what it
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

## Metrics

| Metric | Formula |
| --- | --- |
| Recall | caught required keys / required keys |
| Recall, covered only | caught required keys / (required keys − missed, not covered) |
| Deprecation recall | caught deprecated keys / deprecated keys |
| Precision, errors and warnings | right errors and warnings / errors and warnings |
| Precision, all | right findings / findings, info included |
| Key agreement | keys both writers wrote / keys either wrote |

Each rate is shown with its 95% confidence interval (Wilson score), and
with the counts it comes from, since the dataset is small.

Results are also given per PTX code and per kind of module.

## Results

### Per module

| Round | Module | Repository | Keys | Caught | Missed (bug) | Missed (not covered) | Right, not in keys | Wrong | Second writer |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `TODO` | | | | | | | | | |

### Totals

| Metric | Value | 95% interval | Counts |
| --- | --- | --- | --- |
| Recall | `TODO` | `TODO` | `TODO` |
| Recall, covered only | `TODO` | `TODO` | `TODO` |
| Deprecation recall | `TODO` | `TODO` | `TODO` |
| Precision, errors and warnings | `TODO` | `TODO` | `TODO` |
| Precision, all | `TODO` | `TODO` | `TODO` |
| Key agreement | `TODO` | `TODO` | `TODO` |

### Per PTX code

| Code | Keys | Caught | Findings | Wrong |
| --- | --- | --- | --- | --- |
| `TODO` | | | | |

## False negatives

Every key Pontix missed, with its cause and whether a fix is planned.

| Module | Key | Cause | Kind | Status |
| --- | --- | --- | --- | --- |
| `TODO` | | | bug / not covered | |

## False positives

Every finding judged wrong, with its cause.

| Module | Finding | Cause | Status |
| --- | --- | --- | --- |
| `TODO` | | | |

## Struck keys

| Module | Key | Why struck |
| --- | --- | --- |
| `TODO` | | |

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
| Repositories | `TODO` |
| Modules checked | `TODO` |
| Findings (errors, warnings, info) | `TODO` |
| Sample judged | `TODO` |
| Wrong in the sample | `TODO` (95% interval `TODO`) |
| Crashes or timeouts | `TODO` |

## Runtime and memory

| Run | Modules | Wall time | Peak memory |
| --- | --- | --- | --- |
| One small module | 1 | `TODO` | `TODO` |
| One round | `TODO` | `TODO` | `TODO` |
| One OCA repository | `TODO` | `TODO` | `TODO` |
| All OCA repositories | `TODO` | `TODO` | `TODO` |

Protocol: a release build; one run to warm the file cache, then five runs,
of which the median wall time and the highest peak memory are shown.
Peak memory is the maximum resident set size on Linux and the peak
working set on Windows.

| Machine | Value |
| --- | --- |
| CPU | `TODO` |
| Memory | `TODO` |
| Disk | `TODO` |
| Operating system | `TODO` |

## Reproduce

The keys and judgments are kept as files next to this page, so that the
numbers can be checked and produced again:

| File | Content |
| --- | --- |
| `validation/modules.csv` | Round, module, repository, commits, seed, writer(s), replaced modules and why. |
| `validation/keys.csv` | Module, key id, file, cause, evidence in the Odoo source, kind (required, deprecated), expected PTX code, writer, written at, struck and why. |
| `validation/judgments.csv` | Module, key id or finding, judgment, reason, Pontix commit. |
| `validation/sample.csv` | The corpus sample: seed, finding, judgment, reason. |

`TODO`: the commands that fetch the commits listed above, run Pontix on
each round and count the results.

## Threats to validity

- **Who writes the keys.** Mostly the builders of Pontix; measured with
  the second writer and the agreement rate, not removed.
- **OCA modules are not client modules.** Client code may use patterns
  OCA code avoids, and the reverse.
- **OCA's port is taken as the reference.** A port can miss a required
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
| `TODO` | | | | | |
