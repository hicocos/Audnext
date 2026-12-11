use anyhow::{Context, Result, ensure};
use audiobook_platform::{
    config::{self, Config},
    http::Runtime,
    scan, service,
};
use tokio::net::TcpListener;

fn main() {
    if let Some(status) = scan::probe_supervisor_cli() {
        std::process::exit(status);
    }
    service::run_process(run());
}

async fn run() -> Result<()> {
    ensure!(std::env::args_os().len() == 1, "usage: audiobook-worker");
    scan::validate_settings()?;
    let runtime = Runtime::new(Config::from_env()?, true)?;
    let address = config::listen("AB_WORKER_LISTEN", "127.0.0.1:8082")?;
    ensure!(
        address.ip().is_loopback(),
        "worker probe address must be loopback"
    );
    let listener = TcpListener::bind(address)
        .await
        .context("bind worker probe listener")?;
    service::serve(runtime, listener, None).await
}
