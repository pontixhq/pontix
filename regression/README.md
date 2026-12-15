# Regression

`run.sh` runs Pontix on the modules of the blind validation rounds
([validation.md](../docs/validation.md)) and compares every finding with
the snapshots in `snapshots/`. A change in what Pontix reports, or how,
fails the run and prints the difference.

- `sources.txt` pins Odoo and the OCA repositories, by commit. Every run
  uses all of them as dependencies, so a round's snapshot is not its
  report from the validation round: it only guards against changes.
- `rounds.txt` lists the modules analyzed together in each run.
- `snapshots/<run>.txt` holds one sorted line per finding: code, severity,
  scope, module, subject, places, evidence and message; then the notices.

```sh
bash regression/run.sh target/release/pontix ~/regression-sources
```

When a change of the report is intended, rewrite the snapshots and commit
them with the change, so the diff shows what it does:

```sh
bash regression/run.sh --update target/release/pontix ~/regression-sources
```

The first run clones about 1.5 GB. Needs bash, git and python3 (Linux,
macOS, or Git Bash on Windows).
