use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "custom-os",
    version,
    about = "Build bootable research operating systems from profiles and modules"
)]
pub struct Cli {
    /// OS project directory. Defaults to the current directory.
    #[arg(long, global = true, default_value = ".")]
    pub project: PathBuf,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a standalone OS project from the starter template.
    New(NewArgs),
    /// Inspect host tools, project configuration, and generated state.
    Doctor,
    /// List or select configuration profiles.
    Profile {
        #[command(subcommand)]
        command: ProfileCommand,
    },
    /// List, add, remove, or scaffold modules.
    Module {
        #[command(subcommand)]
        command: ModuleCommand,
    },
    /// Print the resolved dependency and initialization graph.
    Graph(GraphArgs),
    /// Validate configuration and create a kernel plus UEFI boot image.
    Build(BuildArgs),
    /// Boot the current image in QEMU, building it first when needed.
    Run(RunArgs),
    /// Run host, configuration, kernel, and QEMU smoke tests.
    Test(TestArgs),
    /// Migrate a generated v0.1 project to the locked v0.2 format.
    Migrate(MigrateArgs),
    /// Safely remove generated project artifacts.
    Clean,
    /// Explain why a module is active.
    Explain { module: String },
    /// Generate Markdown documentation for the active configuration.
    Docs(DocsArgs),
}

#[derive(Debug, Args)]
pub struct NewArgs {
    /// Lowercase project directory name.
    pub name: String,
    /// Human-readable OS name. Derived from the project name by default.
    #[arg(long)]
    pub display_name: Option<String>,
    /// OS vendor recorded in configuration and artifacts.
    #[arg(long, default_value = "custom-os-user")]
    pub vendor: String,
    /// Parent directory in which the project directory is created.
    #[arg(long)]
    pub destination: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct MigrateArgs {
    /// Validate the migration and print its changes without modifying the project.
    #[arg(long)]
    pub check: bool,
}

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    List,
    Use { profile: String },
}

#[derive(Debug, Subcommand)]
pub enum ModuleCommand {
    List,
    /// Print the resolved module graph (alias of `custom-os graph`).
    Graph(GraphArgs),
    /// Enable a built-in or project-local module by name.
    Add {
        module: String,
    },
    /// Validate and install a built-in, local-path, or Git module source.
    Install {
        source: String,
    },
    Remove {
        module: String,
    },
    New {
        name: String,
        /// Create an independent schema-2 module outside an OS project.
        #[arg(long)]
        external: bool,
    },
    /// Resolve the active module graph and write custom-os.lock.
    Lock,
    /// Verify installed module identities against custom-os.lock.
    Verify {
        name: Option<String>,
        #[arg(long, conflicts_with = "name")]
        all: bool,
    },
    /// Populate the locked Git module cache without changing selectors.
    Fetch {
        #[arg(long)]
        offline: bool,
    },
    /// Refresh one or all configured Git selectors and rewrite custom-os.lock.
    Update {
        name: Option<String>,
    },
    /// Inspect a module source without changing the project.
    Check {
        source: String,
        #[arg(long)]
        offline: bool,
    },
    /// Compile an external module in an isolated OS harness and optionally boot it.
    Test {
        source: String,
        /// Disable network access for source and Cargo resolution.
        #[arg(long)]
        offline: bool,
        /// Build the generated harness but skip its QEMU boot.
        #[arg(long)]
        host_only: bool,
        /// Fail when QEMU or OVMF is unavailable.
        #[arg(long, conflicts_with = "host_only")]
        require_qemu: bool,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_new_defaults_to_an_internal_scaffold() {
        let cli = Cli::try_parse_from(["custom-os", "module", "new", "metrics"]).unwrap();

        assert!(matches!(
            cli.command,
            Command::Module {
                command: ModuleCommand::New {
                    name,
                    external: false,
                },
            } if name == "metrics"
        ));
    }

    #[test]
    fn module_new_accepts_the_external_flag() {
        let cli =
            Cli::try_parse_from(["custom-os", "module", "new", "metrics", "--external"]).unwrap();

        assert!(matches!(
            cli.command,
            Command::Module {
                command: ModuleCommand::New {
                    name,
                    external: true,
                },
            } if name == "metrics"
        ));
    }

    #[test]
    fn parses_source_aware_module_commands() {
        let install = Cli::try_parse_from([
            "custom-os",
            "module",
            "install",
            "git+https://example.com/modules/greeting?tag=v1.0.0",
        ])
        .unwrap();
        assert!(matches!(
            install.command,
            Command::Module {
                command: ModuleCommand::Install { source },
            } if source.ends_with("?tag=v1.0.0")
        ));

        let verify = Cli::try_parse_from(["custom-os", "module", "verify", "greeting"]).unwrap();
        assert!(matches!(
            verify.command,
            Command::Module {
                command: ModuleCommand::Verify {
                    name: Some(name),
                    all: false,
                },
            } if name == "greeting"
        ));

        let fetch = Cli::try_parse_from(["custom-os", "module", "fetch", "--offline"]).unwrap();
        assert!(matches!(
            fetch.command,
            Command::Module {
                command: ModuleCommand::Fetch { offline: true },
            }
        ));

        let update = Cli::try_parse_from(["custom-os", "module", "update"]).unwrap();
        assert!(matches!(
            update.command,
            Command::Module {
                command: ModuleCommand::Update { name: None },
            }
        ));

        let check =
            Cli::try_parse_from(["custom-os", "module", "check", "../greeting", "--offline"])
                .unwrap();
        assert!(matches!(
            check.command,
            Command::Module {
                command: ModuleCommand::Check {
                    source,
                    offline: true,
                },
            } if source == "../greeting"
        ));

        let test = Cli::try_parse_from([
            "custom-os",
            "module",
            "test",
            "../greeting",
            "--offline",
            "--host-only",
        ])
        .unwrap();
        assert!(matches!(
            test.command,
            Command::Module {
                command: ModuleCommand::Test {
                    source,
                    offline: true,
                    host_only: true,
                    require_qemu: false,
                },
            } if source == "../greeting"
        ));

        let graph =
            Cli::try_parse_from(["custom-os", "module", "graph", "--format", "dot"]).unwrap();
        assert!(matches!(
            graph.command,
            Command::Module {
                command: ModuleCommand::Graph(GraphArgs {
                    format: GraphFormat::Dot,
                }),
            }
        ));
    }

    #[test]
    fn verify_rejects_a_name_together_with_all() {
        let error = Cli::try_parse_from(["custom-os", "module", "verify", "greeting", "--all"])
            .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn parses_read_only_migration_check() {
        let cli = Cli::try_parse_from(["custom-os", "migrate", "--check"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Migrate(MigrateArgs { check: true })
        ));
    }

    #[test]
    fn parses_locked_offline_reproducible_build() {
        let cli = Cli::try_parse_from([
            "custom-os",
            "build",
            "--locked",
            "--offline",
            "--reproducible",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Build(BuildArgs {
                debug: false,
                locked: true,
                offline: true,
                reproducible: true,
            })
        ));
    }

    #[test]
    fn reproducible_build_rejects_debug_mode() {
        let error =
            Cli::try_parse_from(["custom-os", "build", "--debug", "--reproducible"]).unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    }

    #[test]
    fn module_test_rejects_required_qemu_when_boot_is_disabled() {
        let error = Cli::try_parse_from([
            "custom-os",
            "module",
            "test",
            ".",
            "--host-only",
            "--require-qemu",
        ])
        .unwrap_err();
        assert_eq!(error.kind(), clap::error::ErrorKind::ArgumentConflict);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum GraphFormat {
    Text,
    Json,
    Dot,
}

#[derive(Debug, Args)]
pub struct GraphArgs {
    #[arg(long, value_enum, default_value_t = GraphFormat::Text)]
    pub format: GraphFormat,
}

#[derive(Debug, Args)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "each bool is an independent user-facing build flag"
)]
pub struct BuildArgs {
    /// Build the kernel with debug optimization settings.
    #[arg(long, conflicts_with = "reproducible")]
    pub debug: bool,
    /// Require custom-os.lock to match without updating resolution.
    #[arg(long)]
    pub locked: bool,
    /// Disable network access for module and Cargo resolution.
    #[arg(long)]
    pub offline: bool,
    /// Enforce deterministic release-build inputs and metadata.
    #[arg(long)]
    pub reproducible: bool,
}

#[derive(Debug, Args)]
pub struct RunArgs {
    /// Reuse the last verified image instead of building first.
    #[arg(long)]
    pub no_build: bool,
}

#[derive(Debug, Args)]
pub struct TestArgs {
    /// Skip the QEMU boot smoke test.
    #[arg(long)]
    pub host_only: bool,
    /// Run only the generated-image QEMU smoke test.
    #[arg(long, conflicts_with = "host_only")]
    pub boot_only: bool,
    /// Fail instead of reporting `OPTIONAL_MISSING` when QEMU or OVMF is absent.
    #[arg(long)]
    pub require_qemu: bool,
}

#[derive(Debug, Args)]
pub struct DocsArgs {
    /// Output Markdown path relative to the project root.
    #[arg(long, default_value = "docs/CONFIGURATION.generated.md")]
    pub output: PathBuf,
}
