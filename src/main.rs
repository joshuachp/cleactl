use clap::Parser;
use tracing_subscriber::EnvFilter;

use cleactl::cli::external::ExternalCommandExitError;
use cleactl::cli::{Cli, run};

#[tokio::main]
async fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    if let Err(err) = run(cli).await {
        if let Some(exit_err) = err.downcast_ref::<ExternalCommandExitError>() {
            std::process::exit(exit_err.code);
        }
        eprintln!("Error: {err:?}");
        std::process::exit(1);
    }
    Ok(())
}
