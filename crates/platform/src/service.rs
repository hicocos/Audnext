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
    let routes = http::router(runtime.clone(), origin)?;
    let mut sigterm = signal(SignalKind::terminate()).context("register SIGTERM handler")?;
    let mut sigint = signal(SignalKind::interrupt()).context("register SIGINT handler")?;
    let (stop, shutdown) = watch::channel(false);
    let worker = (service == "worker").then(|| {
        let runtime = runtime.clone();
        let scan_stop = stop.subscribe();
        let derived_stop = stop.subscribe();
        let notification_stop = stop.subscribe();
        let reader_email_stop = stop.subscribe();
        let export_stop = stop.subscribe();
        tokio::spawn(async move {
            tokio::try_join!(
                crate::scan::run(runtime.clone(), scan_stop),
                crate::derived::run(runtime.clone(), derived_stop),
                crate::pg::accounts::exports(runtime.clone(), export_stop),
                crate::pg::reader_email::run(runtime.clone(), reader_email_stop),
                crate::pg::notifications::run(runtime, notification_stop),
            )?;
            Ok::<(), anyhow::Error>(())
        })
    });
    let edge_task = runtime.download_edge().is_some().then(|| {
        let runtime = runtime.clone();
        let closing = stop.subscribe();
        tokio::spawn(async move {
            if let Some(edge) = runtime.download_edge() {
                edge.run(runtime.pg(), closing).await;
            }
        })
    });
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
    tokio::select! {
        result = &mut server => return result.context("HTTP listener stopped"),
        _ = sigterm.recv() => {},
        _ = sigint.recv() => {},
    }
    runtime.begin_drain();
    let deadline = Instant::now() + runtime.config().drain;
    tracing::info!(
        event = "draining",
        service,
        deadline_ms = runtime.config().drain.as_millis() as u64
    );
    stop.send_replace(true);
    match timeout_at(deadline, async {
        server.await?;
        if let Some(worker) = worker {
            worker
                .await
                .context("scan worker terminated unexpectedly")??;
        }
        if let Some(observer) = edge_task {
            observer
                .await
                .context("download observer terminated unexpectedly")?;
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
    Ok(())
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
