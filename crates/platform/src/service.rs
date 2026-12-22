use std::{
    fs::{self, File},
    future::IntoFuture,
    io,
    os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use tokio::{
    net::{TcpListener, UnixListener},
    signal::unix::{SignalKind, signal},
    sync::watch,
    task::JoinSet,
    time::{Instant, sleep, timeout_at},
};

use crate::http::{self, Runtime};

pub fn run_process(main: impl Future<Output = Result<()>>) {
    crate::init_logging();
    let result = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(32)
        .enable_all()
        .build()
        .context("create Tokio runtime")
        .and_then(|runtime| {
            let result = runtime.block_on(main);
            runtime.shutdown_timeout(Duration::from_millis(100));
            result
        });
    if let Err(error) = result {
        tracing::error!(event = "process_failed", reason = %error);
        std::process::exit(1);
    }
}

pub async fn serve(runtime: Runtime, listener: TcpListener, origin: Option<String>) -> Result<()> {
    let service = if origin.is_some() { "api" } else { "worker" };
    let app = if origin.is_some() {
        std::env::var_os("AB_APP_SOCKET_DIR")
            .filter(|dir| !dir.is_empty())
            .map(|dir| AppSocket::bind(Path::new(&dir)))
            .transpose()?
    } else {
        None
    };
    let routes = http::router(runtime.clone(), origin.clone())?;
    let mut sigterm = signal(SignalKind::terminate()).context("register SIGTERM handler")?;
    let mut sigint = signal(SignalKind::interrupt()).context("register SIGINT handler")?;
    let (stop, shutdown) = watch::channel(false);
    let mut tasks = JoinSet::new();
    if let Some(origin) = origin {
        supervise(
            &mut tasks,
            "release checks",
            http::releases::run(runtime.clone(), stop.subscribe()),
        );
        supervise(
            &mut tasks,
            "Telegram bot",
            http::telegram::run(runtime.clone(), origin, stop.subscribe()),
        );
    } else {
        supervise(
            &mut tasks,
            "scanner",
            crate::scan::run(runtime.clone(), stop.subscribe()),
        );
        if runtime.config().thumbnail_prebuild {
            supervise(
                &mut tasks,
                "cover thumbnails",
                crate::thumbnails::worker::run(runtime.clone(), stop.subscribe()),
            );
        }
        supervise(
            &mut tasks,
            "derived media",
            crate::derived::run(runtime.clone(), stop.subscribe()),
        );
        supervise(
            &mut tasks,
            "account exports",
            crate::pg::accounts::exports(runtime.clone(), stop.subscribe()),
        );
        supervise(
            &mut tasks,
            "reader mail",
            crate::pg::reader_email::run(runtime.clone(), stop.subscribe()),
        );
        if runtime.notification_relay().is_some() {
            supervise(
                &mut tasks,
                "notification relay",
                crate::pg::notifications::run(runtime.clone(), stop.subscribe()),
            );
        }
    }
    if runtime.download_edge().is_some() {
        let runtime = runtime.clone();
        let closing = stop.subscribe();
        supervise(&mut tasks, "download observer", async move {
            if let Some(edge) = runtime.download_edge() {
                edge.run(runtime.pg(), closing).await;
            }
            Ok(())
        });
    }
    let notice = runtime.config().drain_notice;
    let app_routes = app
        .as_ref()
        .map(|_| routes.clone().layer(axum::Extension(http::AppChannel)));
    let server = async {
        let public = axum::serve(listener, routes)
            .with_graceful_shutdown(drain(shutdown.clone(), notice))
            .into_future();
        let trusted = async {
            if let Some(((socket, _guard), routes)) = app.zip(app_routes) {
                axum::serve(socket, routes)
                    .with_graceful_shutdown(drain(shutdown, notice))
                    .await?;
            }
            Ok(())
        };
        tokio::try_join!(public, trusted).map(|_| ())
    };
    tokio::pin!(server);
    tracing::info!(event = "listening", service);
    // A listener must not keep reporting healthy after an essential loop
    // returns or panics. Drain the remaining tasks, then fail the process so
    // the service manager can restart it. An API may have no background tasks.
    let mut listener_done = false;
    let outcome = tokio::select! {
        result = &mut server => {
            listener_done = true;
            result.context("HTTP listener stopped").and_then(|_| anyhow::bail!("HTTP listener exited unexpectedly"))
        },
        failure = unexpected_exit(&mut tasks) => Err(failure),
        _ = sigterm.recv() => Ok(()),
        _ = sigint.recv() => Ok(()),
    };
    runtime.begin_drain();
    let deadline = Instant::now() + runtime.config().drain;
    tracing::info!(
        event = "draining",
        service,
        deadline_ms = runtime.config().drain.as_millis() as u64
    );
    stop.send_replace(true);
    match timeout_at(deadline, async {
        if !listener_done {
            server.await?;
        }
        while let Some(task) = tasks.join_next().await {
            task.context("background task failed during shutdown")??;
        }
        runtime.pg().close().await;
        Ok::<(), anyhow::Error>(())
    })
    .await
    {
        Ok(result) => {
            result?;
            tracing::info!(event = "drained", service);
        }
        Err(_) => tracing::warn!(event = "drain_deadline_reached", service),
    }
    outcome
}

fn supervise(
    tasks: &mut JoinSet<Result<&'static str>>,
    name: &'static str,
    task: impl Future<Output = Result<()>> + Send + 'static,
) {
    tasks.spawn(async move {
        task.await.with_context(|| format!("{name} task failed"))?;
        Ok(name)
    });
}

async fn unexpected_exit(tasks: &mut JoinSet<Result<&'static str>>) -> anyhow::Error {
    match tasks.join_next().await {
        None => std::future::pending().await,
        Some(Ok(Ok(name))) => anyhow::anyhow!("{name} exited unexpectedly"),
        Some(Ok(Err(error))) => error,
        Some(Err(error)) => {
            anyhow::Error::new(error).context("background task terminated unexpectedly")
        }
    }
}

async fn drain(mut shutdown: watch::Receiver<bool>, notice: Duration) {
    let _ = shutdown.changed().await;
    sleep(notice).await;
}

struct AppSocket {
    path: PathBuf,
    _lock: File,
}

impl AppSocket {
    fn bind(directory: &Path) -> Result<(UnixListener, Self)> {
        let uid = unsafe { libc::geteuid() };
        let metadata = directory
            .symlink_metadata()
            .context("inspect App socket directory")?;
        ensure!(
            directory.is_absolute()
                && metadata.is_dir()
                && metadata.uid() == uid
                && metadata.mode() & 0o027 == 0,
            "App socket directory must be absolute, owned by the API and private to the edge group"
        );
        let lock = File::open(directory).context("open App socket directory")?;
        lock.try_lock().context("lock App socket directory")?;
        let path = directory.join("app.sock");
        match path.symlink_metadata() {
            Ok(metadata) => {
                ensure!(
                    metadata.file_type().is_socket() && metadata.uid() == uid,
                    "refusing to replace unexpected App socket path"
                );
                fs::remove_file(&path).context("remove stale App socket")?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("inspect App socket"),
        }
        let listener = UnixListener::bind(&path).context("bind App socket")?;
        let guard = Self { path, _lock: lock };
        fs::set_permissions(&guard.path, fs::Permissions::from_mode(0o660))
            .context("restrict App socket permissions")?;
        Ok((listener, guard))
    }
}

impl Drop for AppSocket {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn early_background_exit_is_observed_without_a_shutdown_signal() {
        let mut tasks = JoinSet::new();
        supervise(&mut tasks, "keep running", std::future::pending());
        supervise(&mut tasks, "scanner", async { Ok(()) });
        assert_eq!(
            unexpected_exit(&mut tasks).await.to_string(),
            "scanner exited unexpectedly"
        );
        assert_eq!(tasks.len(), 1);
        supervise(&mut tasks, "exports", async {
            anyhow::bail!("test failure")
        });
        let error = unexpected_exit(&mut tasks).await;
        assert_eq!(error.to_string(), "exports task failed");
        assert_eq!(error.root_cause().to_string(), "test failure");
        supervise(&mut tasks, "failed task", async { panic!("test panic") });
        let error = unexpected_exit(&mut tasks).await;
        assert!(
            error
                .downcast_ref::<tokio::task::JoinError>()
                .unwrap()
                .is_panic()
        );
    }
}
