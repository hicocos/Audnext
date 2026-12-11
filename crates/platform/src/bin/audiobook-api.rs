use std::io::{self, Read};

use anyhow::{Context, Result, bail, ensure};
use audiobook_platform::{
    config::{self, Config},
    http::Runtime,
    pg::{self, accounts, identity},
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
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => {
            let config = Config::from_env()?;
            let origin = config::origin()?;
            let runtime = Runtime::new(config, false)?;
            let address = config::listen("AB_API_LISTEN", "127.0.0.1:8081")?;
            ensure!(
                address.ip().is_loopback(),
                "API listener must be loopback behind Nginx"
            );
            let listener = TcpListener::bind(address)
                .await
                .context("bind API listener")?;
            service::serve(runtime, listener, Some(origin)).await
        }
        [command] if command == "migrate" => pg::migrate(None).await,
        [command, flag, version] if command == "migrate" && flag == "--through" => {
            pg::migrate(Some(
                version
                    .parse()
                    .context("migration version must be an integer")?,
            ))
            .await
        }
        [command, username, rest @ ..] if command == "bootstrap-user" => {
            let operator = match rest {
                [] => false,
                [flag] if flag == "--operator" => true,
                _ => bail!("usage: audiobook-api bootstrap-user USERNAME [--operator]"),
            };
            bootstrap(username, operator).await
        }
        [command, username] if matches!(command.as_str(), "admin-enrollment" | "account-reset") => {
            let mut conn = pg::migration_connection().await?;
            let account = identity::account(&mut conn, username)
                .await
                .map_err(|error| anyhow::anyhow!("could not read account ({})", error.category()))?
                .context("account unavailable")?;
            let purpose = if command == "admin-enrollment" {
                "enrollment"
            } else {
                "password"
            };
            let code = accounts::mint(&mut conn, account.user_id, None, purpose)
                .await
                .map_err(|error| {
                    anyhow::anyhow!("could not issue recovery code ({})", error.category())
                })?;
            println!("{code}");
            Ok(())
        }
        [command] if command == "metrics-token" => {
            let mut conn = pg::migration_connection().await?;
            let code = accounts::metrics_token(&mut conn).await.map_err(|error| {
                anyhow::anyhow!("could not issue metrics credential ({})", error.category())
            })?;
            println!("{code}");
            Ok(())
        }
        [command] if command == "revoke-metrics" => {
            let mut conn = pg::migration_connection().await?;
            accounts::revoke_metrics(&mut conn).await.map_err(|error| {
                anyhow::anyhow!(
                    "could not revoke metrics credentials ({})",
                    error.category()
                )
            })
        }
        [command, args @ ..] if command == "abs-import" => scan::abs_import::cli(args).await,
        [command, username, name, path] if command == "add-library" => {
            let library = scan::register(
                scan::LibraryRegistration::Create {
                    operator: username,
                    name,
                },
                std::path::Path::new(path),
                false,
            )
            .await?;
            println!("{library}");
            Ok(())
        }
        [command, library, path, flags @ ..] if command == "register-root" => {
            ensure!(
                flags.is_empty() || flags == ["--trust-local-moves"],
                "invalid register-root flag"
            );
            scan::register(
                scan::LibraryRegistration::Existing(uuid::Uuid::parse_str(library)?),
                std::path::Path::new(path),
                !flags.is_empty(),
            )
            .await?;
            Ok(())
        }
        _ => bail!(
            "usage: audiobook-api [migrate [--through N] | bootstrap-user USERNAME [--operator] | admin-enrollment USERNAME | account-reset USERNAME | metrics-token | revoke-metrics | add-library USERNAME DISPLAY_NAME PATH | register-root LIBRARY_ID PATH [--trust-local-moves] | abs-import preview|apply ...]"
        ),
    }
}

async fn bootstrap(username: &str, operator: bool) -> Result<()> {
    ensure!(
        (1..=128).contains(&username.chars().count()) && !username.contains('\0'),
        "username must contain 1–128 characters"
    );
    let mut raw = Vec::new();
    io::stdin()
        .take(4_098)
        .read_to_end(&mut raw)
        .context("read password from standard input")?;
    let text = std::str::from_utf8(&raw).context("password must be UTF-8")?;
    let password = text.strip_suffix('\n').unwrap_or(text);
    ensure!(
        (12..=1_024).contains(&password.chars().count()) && !password.contains(['\n', '\r', '\0']),
        "bootstrap password must contain 12–1024 characters on one line"
    );
    let hash = identity::hash_password(password.as_bytes())?;
    let mut conn = pg::migration_connection().await?;
    let id = identity::create_account(&mut conn, username, &hash, operator)
        .await
        .map_err(|error| {
            if matches!(error, pg::Error::Conflict) {
                anyhow::anyhow!(
                    "account already exists or administrator initialization is complete"
                )
            } else {
                anyhow::anyhow!("could not create account ({})", error.category())
            }
        })?;
    tracing::info!(event = "account_created", user_id = %id, operator);
    Ok(())
}
