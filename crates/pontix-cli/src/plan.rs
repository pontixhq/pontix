//! `pontix plan`: checks the inputs, scans, and writes the report.

use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use pontix_core::{Finding, ModuleName, OdooVersion, Severity};
use pontix_index::{Addons, ScanOptions, framework, scan_with};
use pontix_parsers::release_version;

use crate::output::{self, Notice, Roots};
use crate::{FailOn, Format, PlanArgs};

/// Largest `odoo/release.py` Pontix reads. The real one is a few KiB.
const MAX_RELEASE_SIZE: u64 = 1024 * 1024;

/// Exit code for input Pontix cannot work with.
pub(crate) fn input_error() -> ExitCode {
    ExitCode::from(2)
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Outcome {
    /// Whether a finding reached `--fail-on`.
    pub(crate) failed: bool,
}

impl Outcome {
    /// 0, or 1 when a finding reached `--fail-on`.
    pub(crate) fn exit_code(self) -> ExitCode {
        if self.failed {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        }
    }
}

/// Runs the plan and writes the report where `--output` says.
pub(crate) fn run(args: &PlanArgs) -> Result<Outcome, String> {
    let color = args.output.is_none()
        && args.format == Format::Text
        && std::io::stdout().is_terminal()
        && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        // The Windows console shows colors only once asked to; where it
        // cannot, the report goes without them.
        && enable_ansi_support::enable_ansi_support().is_ok();
    let (rendered, outcome) = plan(args, color)?;
    match &args.output {
        Some(file) => fs::write(file, rendered)
            .map_err(|error| format!("cannot write {}: {error}", file.display()))?,
        None => print!("{rendered}"),
    }
    Ok(outcome)
}

/// Checks the inputs, scans, and renders the report.
pub(crate) fn plan(args: &PlanArgs, color: bool) -> Result<(String, Outcome), String> {
    if args.from.next() != Some(args.to) {
        let next = args
            .from
            .next()
            .map_or("nothing yet".to_string(), |next| next.series().to_string());
        return Err(format!(
            "Pontix upgrades one version at a time: from {} it goes to {next}, not {}",
            args.from.series(),
            args.to.series()
        ));
    }
    check_core(&args.core_from, args.from, "--core-from")?;
    check_core(&args.core_to, args.to, "--core-to")?;
    let folders = [
        ("--addons", &args.addons),
        ("--deps", &args.deps),
        ("--deps-to", &args.deps_to),
        ("--ported", &args.ported),
    ];
    for (flag, dirs) in folders {
        if let Some(dir) = dirs.iter().find(|dir| !dir.is_dir()) {
            return Err(format!("{flag} {} is not a folder", dir.display()));
        }
    }
    if args.deps.is_empty() && !args.deps_to.is_empty() {
        return Err(
            "--deps-to needs --deps: the same modules in the version upgraded from".to_string(),
        );
    }
    if let Some(dir) = args.ported.iter().find(|dir| args.addons.contains(dir)) {
        return Err(format!(
            "--ported {} is an --addons folder too: --addons takes the modules as they are now",
            dir.display()
        ));
    }
    // Every module of the addons folders is upgraded with the others, so a
    // dependency between them is not reported as missing. `--modules` only
    // narrows which ones the report is about.
    let found = custom_modules(&args.addons, args.from);
    let selected: Vec<ModuleName> = if args.modules.is_empty() {
        found.clone()
    } else {
        let mut chosen = Vec::new();
        for name in &args.modules {
            let name = ModuleName::new(name.trim());
            if !found.contains(&name) {
                return Err(format!("module {name} is not in the --addons folders"));
            }
            chosen.push(name);
        }
        chosen
    };
    if selected.is_empty() {
        return Err("no Odoo module in the --addons folders".to_string());
    }

    eprintln!(
        "pontix: checking {} module(s) for Odoo {} -> {}",
        selected.len(),
        args.from.series(),
        args.to.series()
    );
    if !args.deps.is_empty() && args.deps_to.is_empty() {
        eprintln!(
            "pontix: no --deps-to: the --deps modules are taken as unchanged in {}",
            args.to.series()
        );
    }
    // The custom modules come first, as in Odoo's addons path, so a
    // dependency of the same name does not hide one.
    let deps_to = if args.deps_to.is_empty() {
        &args.deps
    } else {
        &args.deps_to
    };
    let paths = |core: &Path, deps: &[PathBuf]| -> Vec<PathBuf> {
        [core.join("odoo").join("addons"), core.join("addons")]
            .into_iter()
            .filter(|path| path.is_dir())
            .chain(args.addons.iter().cloned())
            .chain(deps.iter().cloned())
            .collect()
    };
    // Only the custom modules are checked, so only their code is read.
    let options = ScanOptions {
        read_code_in: &args.addons,
    };
    let mut source = scan_with(&paths(&args.core_from, &args.deps), args.from, options);
    let mut target = scan_with(&paths(&args.core_to, deps_to), args.to, options);
    source.framework = framework(&args.core_from);
    target.framework = framework(&args.core_to);
    let in_deps: Vec<ModuleName> = custom_modules(&args.deps, args.from)
        .into_iter()
        .filter(|name| !found.contains(name))
        .collect();
    // Without their target version, dependencies upgrade with the custom
    // modules, unchanged and not reported on: the version they have now
    // would not install in the target.
    let mut upgraded = found.clone();
    if args.deps_to.is_empty() {
        upgraded.extend(in_deps.iter().cloned());
    }
    let third_party: &[ModuleName] = if args.deps_to.is_empty() {
        &[]
    } else {
        &in_deps
    };
    let scan = pontix_scan::scan_with(
        &source,
        &target,
        &upgraded,
        &pontix_scan::ScanOptions {
            third_party,
            ..pontix_scan::ScanOptions::default()
        },
    );
    let mut report = pontix_scan::report(&scan);
    // The report is about the chosen modules and the core they install.
    let needed = dependencies(&source, &selected);
    report.findings.retain(|finding| {
        if upgraded.contains(&finding.module) {
            selected.contains(&finding.module)
        } else {
            needed.contains(&finding.module)
        }
    });
    let mut notices = notices(&source, &selected, args.from, args.to);
    if !args.ported.is_empty() {
        let in_port = with_ports(&mut target, args);
        let ported = pontix_scan::compare_port(&source, &target, &upgraded, &in_port, &selected);
        // What the upgrade breaks in the old modules is what the ports fixed.
        report
            .findings
            .retain(|finding| !selected.contains(&finding.module));
        report
            .findings
            .extend(pontix_scan::report(&ported.scan).findings);
        notices = ported
            .notes
            .into_iter()
            .map(|(module, message)| Notice { module, message })
            .collect();
    }

    let roots = Roots {
        addons: &args.addons,
        deps: &args.deps,
        deps_to: &args.deps_to,
        ported: &args.ported,
        core_from: &args.core_from,
        core_to: &args.core_to,
        from: args.from,
        to: args.to,
    };
    let rendered = match args.format {
        Format::Text => output::text(
            &report,
            &selected,
            &in_deps,
            &notices,
            &roots,
            output::Style {
                color,
                core_data: args.core_data,
            },
        ),
        Format::Json => output::json(&report, &selected, &in_deps, &notices, &roots),
    };
    let failed = args
        .fail_on
        .is_some_and(|level| fails(&report.findings, &selected, level));
    Ok((rendered, Outcome { failed }))
}

/// Puts the modules of the `--ported` folders in `target`, in place of the
/// old ones, and gives their names. Core wins over a port of the same name,
/// as it comes first in Odoo's addons path.
fn with_ports(target: &mut Addons, args: &PlanArgs) -> Vec<ModuleName> {
    // Their methods are not compared, so no code is read.
    let options = ScanOptions {
        read_code_in: &args.addons,
    };
    let ported = scan_with(&args.ported, args.to, options);
    let ports: Vec<_> = ported
        .modules
        .into_iter()
        .filter(|port| {
            !target
                .modules
                .iter()
                .any(|module| module.name == port.name && module.path.starts_with(&args.core_to))
        })
        .collect();
    let names: Vec<ModuleName> = ports.iter().map(|port| port.name.clone()).collect();
    target
        .modules
        .retain(|module| !names.contains(&module.name));
    target.modules.extend(ports);
    target.diagnostics.extend(ported.diagnostics);
    names
}

/// Whether a finding of the modules being checked is at least `level`.
/// Core and dependency data never fail a run: those changes come with every
/// upgrade, whatever the code does.
fn fails(findings: &[Finding], selected: &[ModuleName], level: FailOn) -> bool {
    let worst = match level {
        FailOn::Error => Severity::Error,
        FailOn::Warning => Severity::Warning,
    };
    findings
        .iter()
        .any(|finding| selected.contains(&finding.module) && finding.severity <= worst)
}

/// The modules `selected` need, through `depends`, themselves included.
fn dependencies(addons: &Addons, selected: &[ModuleName]) -> Vec<ModuleName> {
    let mut needed: Vec<ModuleName> = Vec::new();
    let mut pending: Vec<ModuleName> = selected.to_vec();
    while let Some(name) = pending.pop() {
        if needed.contains(&name) {
            continue;
        }
        if let Some(module) = addons.modules.iter().find(|module| module.name == name) {
            pending.extend(module.manifest.depends.iter().cloned());
        }
        // Odoo 19 treats an empty `depends` as `base`; `base` is always in.
        needed.push(name);
    }
    if !needed.iter().any(|name| name.as_str() == "base") {
        needed.push(ModuleName::new("base"));
    }
    needed
}

/// The tree must hold the Odoo version the flag says, as its
/// `odoo/release.py` tells.
fn check_core(core: &Path, expected: OdooVersion, flag: &str) -> Result<(), String> {
    let release = core.join("odoo").join("release.py");
    let not_odoo = || {
        format!(
            "{flag} {} is not an Odoo source tree: odoo/release.py is missing or unreadable",
            core.display()
        )
    };
    let size = fs::metadata(&release).map_err(|_| not_odoo())?.len();
    if size > MAX_RELEASE_SIZE {
        return Err(not_odoo());
    }
    let text = fs::read_to_string(&release).map_err(|_| not_odoo())?;
    let found =
        release_version(&text).and_then(|(major, minor)| OdooVersion::from_release(major, minor));
    match found {
        Some(version) if version == expected => Ok(()),
        Some(version) => Err(format!(
            "{flag} {} holds Odoo {}, not {}",
            core.display(),
            version.series(),
            expected.series()
        )),
        None => Err(format!(
            "{flag} {}: Pontix cannot tell which Odoo version odoo/release.py describes",
            core.display()
        )),
    }
}

/// Every module directory in the folders: one with a manifest Odoo
/// reads in `version`, readable or not, in folder order and then by name.
fn custom_modules(addons: &[PathBuf], version: OdooVersion) -> Vec<ModuleName> {
    let mut found = Vec::new();
    for dir in addons {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .filter(|entry| {
                version
                    .manifest_file_names()
                    .iter()
                    .any(|manifest| entry.path().join(manifest).is_file())
            })
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .collect();
        names.sort();
        for name in names {
            let name = ModuleName::new(name);
            if !found.contains(&name) {
                found.push(name);
            }
        }
    }
    found
}

/// Modules whose manifest version is not of the version they upgrade from:
/// they may not be migrated to it yet, or are ported already.
fn notices(
    source: &Addons,
    upgrading: &[ModuleName],
    from: OdooVersion,
    to: OdooVersion,
) -> Vec<Notice> {
    source
        .modules
        .iter()
        .filter(|module| upgrading.contains(&module.name))
        .filter_map(|module| {
            let written = module.manifest.version.as_deref().unwrap_or("1.0");
            let fits = from
                .adapt_module_version(written)
                .is_some_and(|adapted| from.is_own_series(&adapted));
            let (from, series) = (from.series(), to.series());
            let message = if to.is_own_series(written) {
                format!("manifest version {written} is a {series} version: the module looks ported already, and the findings are what is left")
            } else {
                format!("manifest version {written} is not a {from} version: the module may not be migrated to {from} yet")
            };
            (!fits).then(|| Notice {
                module: module.name.clone(),
                message,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
