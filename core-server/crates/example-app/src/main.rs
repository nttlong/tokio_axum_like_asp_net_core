use std::process::ExitCode;
use unvs::web::{Config, ConfigLoader};

struct Args {
    command: Command,
    config: String,
}

#[derive(PartialEq, Eq)]
enum Command {
    Serve,
    PrintConfig,
}

fn parse_args() -> Result<Args, String> {
    let mut command = Command::Serve;
    let mut config = std::env::var("APP_CONFIG").unwrap_or_else(|_| "application.yaml".to_owned());
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "serve" => command = Command::Serve,
            "print-config" => command = Command::PrintConfig,
            "--config" | "-c" => {
                config = args
                    .next()
                    .ok_or_else(|| "--config needs a file path".to_owned())?;
            }
            other => {
                return Err(format!(
                    "unknown argument `{other}`; usage: example-app [serve|print-config] [--config FILE]"
                ));
            }
        }
    }
    Ok(Args { command, config })
}

fn load(path: &str) -> Result<Config, Box<dyn std::error::Error>> {
    Ok(ConfigLoader::new().file(path).load()?)
}

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args = parse_args()?;
    let config = load(&args.config)?;
    match args.command {
        Command::PrintConfig => {
            print!("{}", config.redacted_yaml());
            Ok(())
        }
        Command::Serve => {
            let host: String = config.get_or("server.host", "0.0.0.0".to_owned())?;
            let port: u16 = config.get_or("server.port", 8080)?;
            let server = example_app::build_server(&host, port, config);
            server.run()?;
            Ok(())
        }
    }
}
