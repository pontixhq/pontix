//! The `pontix` command line tool.
#![forbid(unsafe_code)]

mod output;
mod plan;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use pontix_core::OdooVersion;

#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Predicts what an Odoo upgrade breaks in custom modules, with evidence
/// from the Odoo source of both versions.
#[derive(Debug, Parser)]
#[command(name = "pontix", version = pontix_core::VERSION)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Checks custom modules for an upgrade to the next Odoo version.
    Plan(PlanArgs),
}

/// What `pontix plan` checks, and how it reports.
#[derive(Debug, Clone, clap::Args)]
pub(crate) struct PlanArgs {
    /// The Odoo version the modules run on now, such as 18.0.
    #[arg(long = "from", value_name = "VERSION", value_parser = version)]
    pub(crate) from: OdooVersion,
    /// The Odoo version to upgrade to: the next one, such as 19.0.
    #[arg(long, value_name = "VERSION", value_parser = version)]
    pub(crate) to: OdooVersion,
    /// The Odoo source tree of the version upgraded from.
    #[arg(long, value_name = "DIR", value_parser = path)]
    pub(crate) core_from: PathBuf,
    /// The Odoo source tree of the version upgraded to.
    #[arg(long, value_name = "DIR", value_parser = path)]
    pub(crate) core_to: PathBuf,
    /// A folder of custom modules to check. Repeat it for several.
    #[arg(long, value_name = "DIR", required = true, value_parser = path)]
    pub(crate) addons: Vec<PathBuf>,
    /// A folder of third-party modules the custom ones depend on, such as an
    /// OCA repository, in the version upgraded from. They are not upgraded.
    /// Repeat it for several.
    #[arg(long, value_name = "DIR", value_parser = path)]
    pub(crate) deps: Vec<PathBuf>,
    /// The same third-party modules in the version upgraded to. A module in
    /// --deps that none of these folders has is gone from that version.
    /// Without it, they are taken as unchanged.
    #[arg(long = "deps-to", value_name = "DIR", value_parser = path)]
    pub(crate) deps_to: Vec<PathBuf>,
    /// A folder with the --addons modules already ported to the version
    /// upgraded to. The report then says what the ports do to the data the
    /// old modules stored, instead of what the upgrade breaks in them.
    /// Repeat it for several.
    #[arg(long, value_name = "DIR", value_parser = path)]
    pub(crate) ported: Vec<PathBuf>,
    /// Only these modules, comma separated. Default: every module in the
    /// addons folders.
    #[arg(long, value_name = "NAMES", value_delimiter = ',')]
    pub(crate) modules: Vec<String>,
    /// How to write the report.
    #[arg(long, value_enum, default_value_t = Format::Text)]
    pub(crate) format: Format,
    /// How much of what core (and third-party dependencies) do to data the
    /// text report lists: a count per module, or every finding. The JSON
    /// report always lists every finding.
    #[arg(long, value_enum, value_name = "HOW", default_value_t = CoreData::Summary)]
    pub(crate) core_data: CoreData,
    /// Writes the report to this file instead of the screen.
    #[arg(long, value_name = "FILE", value_parser = path)]
    pub(crate) output: Option<PathBuf>,
    /// Exits with code 1 when a finding is at least this severe, for CI.
    #[arg(long, value_enum, value_name = "SEVERITY")]
    pub(crate) fail_on: Option<FailOn>,
}

/// How a report is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum Format {
    /// For people.
    Text,
    /// For tools and AI agents, with a schema version.
    Json,
}

/// How much core data the text report lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum CoreData {
    /// A count per module, by PTX code.
    Summary,
    /// Every finding.
    Full,
}

/// The least severe finding that fails the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub(crate) enum FailOn {
    /// Errors only.
    Error,
    /// Errors and warnings.
    Warning,
}

fn version(written: &str) -> Result<OdooVersion, String> {
    OdooVersion::parse(written)
        .ok_or_else(|| format!("Pontix does not know Odoo {written}; it knows 18.0, 19.0 and 20.0"))
}

/// A folder or file given on the command line. A leading `~` stands for
/// the home folder, as `~/odoo/18.0` or `~\odoo\18.0`: PowerShell and cmd
/// pass it through as written, and shells leave it alone after `=`.
fn path(written: &str) -> Result<PathBuf, String> {
    expand_home(written, std::env::home_dir())
}

fn expand_home(written: &str, home: Option<PathBuf>) -> Result<PathBuf, String> {
    let Some(rest) = written.strip_prefix('~') else {
        return Ok(PathBuf::from(written));
    };
    // `~user/...` names another user's home: left as written.
    let rest = match rest.chars().next() {
        None => "",
        Some('/' | '\\') => &rest[1..],
        Some(_) => return Ok(PathBuf::from(written)),
    };
    let home = home.ok_or_else(|| {
        format!(
            "{written}: the home folder is unknown, so ~ cannot be expanded; give the full path"
        )
    })?;
    Ok(if rest.is_empty() {
        home
    } else {
        home.join(rest)
    })
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Plan(args) => match plan::run(&args) {
            Ok(outcome) => outcome.exit_code(),
            Err(error) => {
                eprintln!("error: {error}");
                plan::input_error()
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::Parser;

    use super::{Cli, Command, expand_home};

    #[test]
    fn a_leading_tilde_is_the_home_folder() {
        let home = || Some(PathBuf::from("/home/kaff"));
        let expand = |written: &str| expand_home(written, home()).expect("expanded");
        assert_eq!(expand("~"), PathBuf::from("/home/kaff"));
        assert_eq!(
            expand("~/odoo/18.0"),
            PathBuf::from("/home/kaff").join("odoo/18.0")
        );
        assert_eq!(expand("~\\odoo"), PathBuf::from("/home/kaff").join("odoo"));
        // Not a home folder: left as written.
        assert_eq!(expand("~other/odoo"), PathBuf::from("~other/odoo"));
        assert_eq!(expand("odoo/~/18.0"), PathBuf::from("odoo/~/18.0"));
        assert_eq!(expand("/srv/odoo"), PathBuf::from("/srv/odoo"));
        assert!(expand_home("~/odoo", None).is_err());
        assert_eq!(
            expand_home("/srv/odoo", None),
            Ok(PathBuf::from("/srv/odoo"))
        );
    }

    #[test]
    fn every_path_option_expands_the_tilde() {
        let Some(home) = std::env::home_dir() else {
            return;
        };
        let cli = Cli::try_parse_from([
            "pontix",
            "plan",
            "--from=18.0",
            "--to=19.0",
            "--core-from=~/core/18.0",
            "--core-to",
            "~/core/19.0",
            "--addons",
            "~/custom",
            "--deps",
            "~/oca/18.0",
            "--deps-to",
            "~/oca/19.0",
            "--ported",
            "~/ported",
            "--output",
            "~/plan.json",
        ])
        .expect("valid arguments");
        let Command::Plan(args) = cli.command;
        assert_eq!(args.core_from, home.join("core/18.0"));
        assert_eq!(args.core_to, home.join("core/19.0"));
        assert_eq!(args.addons, [home.join("custom")]);
        assert_eq!(args.deps, [home.join("oca/18.0")]);
        assert_eq!(args.deps_to, [home.join("oca/19.0")]);
        assert_eq!(args.ported, [home.join("ported")]);
        assert_eq!(args.output, Some(home.join("plan.json")));
    }
}
