mod build;
mod clean;
mod docs;
mod doctor;
mod graph;
mod io;
mod migrate;
mod module_test;
mod modules;
mod new;
mod profiles;
mod qemu;
mod run;
mod test;

use crate::cli::{Cli, Command};

pub fn execute(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::New(args) => new::execute(&cli.project, &args),
        Command::Doctor => doctor::execute(&cli.project),
        Command::Profile { command } => profiles::execute(&cli.project, command),
        Command::Module { command } => modules::execute(&cli.project, command),
        Command::Graph(args) => graph::execute(&cli.project, args.format),
        Command::Build(args) => build::execute(&cli.project, &args).map(|_| ()),
        Command::Run(args) => run::execute(&cli.project, args.no_build),
        Command::Test(args) => test::execute(
            &cli.project,
            args.host_only,
            args.boot_only,
            args.require_qemu,
        ),
        Command::Migrate(args) => migrate::execute(&cli.project, &args),
        Command::Clean => clean::execute(&cli.project),
        Command::Explain { module } => graph::explain(&cli.project, &module),
        Command::Docs(args) => docs::execute(&cli.project, &args.output),
    }
}
