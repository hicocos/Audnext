use std::{
    collections::{HashMap, HashSet},
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use serde::Deserialize;
use sqlx::{Connection, PgConnection};
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
    sync::watch,
};
use uuid::Uuid;

use super::{Error, Pg, accounts};

const ROTATED_JOURNALS: u8 = 4;

pub(crate) struct Edge {
    path: PathBuf,
    id: String,
    boot: Uuid,
    ready: AtomicBool,
}

pub(crate) struct Transfer<'a> {
    pub id: Uuid,
    pub edge: &'a str,
    pub boot: Uuid,
    pub pid: i32,
    pub start: i64,
}

#[derive(Deserialize)]
struct Ending {
    id: Uuid,
    status: String,
    complete: bool,
    bytes: i64,
}

impl Edge {
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let Some(path) = std::env::var_os("AB_NGINX_DOWNLOAD_LOG") else {
            return Ok(None);
        };
        let path = PathBuf::from(path);
        anyhow::ensure!(path.is_absolute(), "AB_NGINX_DOWNLOAD_LOG must be absolute");
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        let machine = std::fs::read_to_string("/etc/machine-id").unwrap_or_default();
        let fallback_id = format!("{}:{}", machine.trim(), path.display());
        let id = std::env::var("AB_NGINX_EDGE_ID").unwrap_or(fallback_id);
        anyhow::ensure!(!id.is_empty() && id.len() <= 512, "invalid edge identity");
        Ok(Some(Self {
            path,
            id,
            boot: Uuid::parse_str(boot.trim())?,
            ready: AtomicBool::new(false),
        }))
    }

    pub async fn transfer(&self, id: Uuid, pid: i32) -> io::Result<Transfer<'_>> {
        // Require the journal and the real Nginx worker before handing off any bytes.
        if !self.ready.load(Ordering::Acquire) {
            return Err(io::Error::other("download journal observer unavailable"));
        }
        let metadata = tokio::fs::metadata(&self.path).await?;
        if !metadata.is_file() {
            return Err(io::Error::other("download journal unavailable"));
        }
        let start = process_start(pid)
            .await?
            .ok_or_else(|| io::Error::other("edge worker unavailable"))?;
        Ok(Transfer {
            id,
            edge: &self.id,
            boot: self.boot,
            pid,
            start,
        })
    }

    pub async fn run(&self, pg: &Pg, mut stop: watch::Receiver<bool>) {
        let mut journal = Journal::new(&self.path);
        let mut ticks = tokio::time::interval(Duration::from_millis(250));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut sweep_after = 0;
        loop {
            tokio::select! {
                _ = stop.changed() => return,
                _ = ticks.tick() => {}
            }
            let collected = journal.collect(self, pg).await;
            self.ready.store(collected.is_ok(), Ordering::Release);
            if let Err(error) = collected {
                tracing::debug!(event="download_journal_read_delayed", reason=%error);
            }
            if sweep_after == 0 {
                if let Err(error) = self.reap_workers(pg).await {
                    tracing::debug!(
                        event = "download_worker_reap_delayed",
                        reason = error.category()
                    );
                }
                if let Err(error) = journal.retry_missing(self, pg).await {
                    tracing::debug!(
                        event = "download_completion_retry_delayed",
                        reason = error.category()
                    );
                }
            }
            sweep_after = (sweep_after + 1) % 8;
        }
    }

    async fn reap_workers(&self, pg: &Pg) -> Result<(), Error> {
        let workers: Vec<(Uuid, i32, i64)> = sqlx::query_as(
            "SELECT DISTINCT boot_id,worker_pid,worker_start FROM download_transfers WHERE edge_id=$1",
        ).bind(&self.id).fetch_all(&mut *pg.acquire().await?).await?;
        for (boot, pid, start) in workers {
            let retired = boot != self.boot
                || process_start(pid)
                    .await
                    .is_ok_and(|value| value != Some(start));
            if !retired {
                continue;
            }
            let ids: Vec<Uuid> = sqlx::query_scalar(
                "SELECT request_id FROM download_transfers WHERE edge_id=$1 AND boot_id=$2 AND worker_pid=$3 AND worker_start=$4 LIMIT 256",
            ).bind(&self.id).bind(boot).bind(pid).bind(start).fetch_all(&mut *pg.acquire().await?).await?;
            self.finish(
                pg,
                &ids.into_iter()
                    .map(|id| Ending {
                        id,
                        status: String::new(),
                        complete: false,
                        bytes: 0,
                    })
                    .collect::<Vec<_>>(),
            )
            .await?;
        }
        Ok(())
    }

    async fn finish<'a>(
        &self,
        pg: &Pg,
        events: impl IntoIterator<Item = &'a Ending>,
    ) -> Result<HashSet<Uuid>, Error> {
        let mut results = HashMap::new();
        for (index, event) in events.into_iter().enumerate() {
            let sent = (event.complete && event.status == "200").then_some(event.bytes);
            let entry = results.entry(event.id).or_insert((index, sent));
            if entry.1.is_none() && sent.is_some() {
                *entry = (index, sent);
            }
        }
        let mut finished = HashSet::new();
        if results.is_empty() {
            return Ok(finished);
        }
        let ids = results.keys().copied().collect::<Vec<_>>();
        let mut conn = pg.acquire().await?;
        let affected: Vec<(Uuid, Vec<Uuid>)> = sqlx::query_as(
            "SELECT user_id,array_agg(request_id) FROM download_transfers
             WHERE edge_id=$1 AND request_id=ANY($2) GROUP BY user_id ORDER BY user_id",
        )
        .bind(&self.id)
        .bind(&ids)
        .fetch_all(&mut *conn)
        .await?;
        for (user, requests) in affected {
            end_transfers(&mut conn, &self.id, &requests, user, &results).await?;
            finished.extend(requests);
        }
        Ok(finished)
    }
}

async fn end_transfers(
    conn: &mut PgConnection,
    edge: &str,
    requests: &[Uuid],
    user: Uuid,
    results: &HashMap<Uuid, (usize, Option<i64>)>,
) -> Result<(), Error> {
    let mut tx = conn.begin().await?;
    accounts::lock_user(&mut tx, user).await?;
    #[derive(sqlx::FromRow)]
    struct Finished {
        request_id: Uuid,
        device_id: Uuid,
        version_id: Uuid,
        abs_family_id: Option<Uuid>,
        full_bytes: Option<i64>,
    }
    let transfers: Vec<Finished> = sqlx::query_as(
        "DELETE FROM download_transfers WHERE request_id=ANY($1) AND edge_id=$2 AND user_id=$3
         RETURNING request_id,device_id,version_id,abs_family_id,full_bytes",
    )
    .bind(requests)
    .bind(edge)
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    // Parallel range requests share one reservation. Apply the last journal
    // record for each lease, irrespective of UUID or DELETE RETURNING order.
    let mut leases = HashMap::new();
    for transfer in transfers {
        let (index, sent) = results[&transfer.request_id];
        let key = (
            transfer.device_id,
            transfer.version_id,
            transfer.abs_family_id,
        );
        let last = leases.entry(key).or_insert((index, false));
        if index >= last.0 {
            *last = (
                index,
                transfer.full_bytes.is_some() && transfer.full_bytes == sent,
            );
        }
    }
    for ((device, version, family), (_, complete)) in leases {
        if complete {
            sqlx::query(
                "DELETE FROM download_leases WHERE (user_id,device_id,version_id)=($1,$2,$3)
                 AND abs_family_id IS NOT DISTINCT FROM $4
                 AND NOT EXISTS (SELECT FROM download_transfers WHERE (user_id,device_id,version_id)=($1,$2,$3)
                     AND abs_family_id IS NOT DISTINCT FROM $4)",
            ).bind(user).bind(device).bind(version).bind(family).execute(&mut *tx).await?;
        } else {
            sqlx::query(
                "UPDATE download_leases SET expires_at=clock_timestamp()+make_interval(secs=>s.download_seconds)
                 FROM account_limits($1) s WHERE (user_id,device_id,version_id)=($1,$2,$3)
                   AND abs_family_id IS NOT DISTINCT FROM $4",
            ).bind(user).bind(device).bind(version).bind(family).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn process_start(pid: i32) -> io::Result<Option<i64>> {
    if pid <= 0 {
        return Ok(None);
    }
    let raw = match tokio::fs::read_to_string(format!("/proc/{pid}/stat")).await {
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let (name, fields) = raw
        .rsplit_once(") ")
        .ok_or_else(|| io::Error::other("invalid proc stat"))?;
    if !name.ends_with("(nginx") || fields.starts_with("Z ") {
        return Ok(None);
    }
    fields
        .split_ascii_whitespace()
        .nth(19)
        .and_then(|field| field.parse().ok())
        .map(Some)
        .ok_or_else(|| io::Error::other("missing worker start time"))
}

struct Journal {
    paths: Vec<PathBuf>,
    files: Vec<JournalFile>,
    unmatched: Vec<(Ending, Instant)>,
}

impl Journal {
    fn new(path: &Path) -> Self {
        let mut paths = vec![path.to_owned()];
        paths.extend((1..=ROTATED_JOURNALS).map(|generation| {
            let mut name = path.as_os_str().to_owned();
            name.push(format!(".{generation}"));
            PathBuf::from(name)
        }));
        Self {
            paths,
            files: Vec::new(),
            unmatched: Vec::new(),
        }
    }

    async fn collect(&mut self, edge: &Edge, pg: &Pg) -> anyhow::Result<()> {
        let mut observed = Vec::with_capacity(self.paths.len());
        let mut failure = None;
        // A renamed file can keep receiving new records until every Nginx worker reopens.
        // Poll every retained generation, moving its cursor with the inode on rename.
        for (index, path) in self.paths.iter().enumerate() {
            match follow(path, &mut self.files, &mut observed).await {
                Ok(()) => {}
                Err(error) if index > 0 && error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    failure.get_or_insert_with(|| anyhow::Error::from(error));
                }
            }
        }
        self.files = observed;
        for file in &mut self.files {
            if let Err(error) = file.collect(edge, pg, &mut self.unmatched).await {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    async fn retry_missing(&mut self, edge: &Edge, pg: &Pg) -> Result<(), Error> {
        self.unmatched
            .retain(|(_, at)| at.elapsed() < Duration::from_secs(65));
        let done = edge
            .finish(pg, self.unmatched.iter().map(|(event, _)| event))
            .await?;
        self.unmatched
            .retain(|(event, _)| !done.contains(&event.id));
        Ok(())
    }
}

async fn follow(
    path: &Path,
    previous: &mut Vec<JournalFile>,
    observed: &mut Vec<JournalFile>,
) -> io::Result<()> {
    let named = tokio::fs::metadata(path).await?;
    if !named.is_file() {
        return Err(io::Error::other("download journal is not a file"));
    }
    let inode = (named.dev(), named.ino());
    if observed.iter().any(|entry| entry.inode == inode) {
        return Ok(());
    }
    if let Some(index) = previous.iter().position(|entry| entry.inode == inode) {
        observed.push(previous.swap_remove(index));
    } else {
        let file = File::open(path).await?;
        let opened = file.metadata().await?;
        if (opened.dev(), opened.ino()) == inode {
            observed.push(JournalFile {
                file,
                inode,
                offset: 0,
            });
        }
    }
    Ok(())
}

struct JournalFile {
    file: File,
    inode: (u64, u64),
    offset: u64,
}

impl JournalFile {
    async fn collect(
        &mut self,
        edge: &Edge,
        pg: &Pg,
        unmatched: &mut Vec<(Ending, Instant)>,
    ) -> anyhow::Result<()> {
        let length = self.file.metadata().await?.len();
        if length == self.offset {
            return Ok(());
        }
        if length < self.offset {
            self.offset = 0;
        }
        self.file.seek(io::SeekFrom::Start(self.offset)).await?;
        let mut buffer = [0; 16384];
        let count = self.file.read(&mut buffer).await?;
        if let Some(end) = buffer[..count].iter().rposition(|&b| b == b'\n') {
            let events = buffer[..end]
                .split(|&b| b == b'\n')
                .map(serde_json::from_slice::<Ending>)
                .collect::<Result<Vec<_>, _>>()?;
            let done = edge
                .finish(pg, &events)
                .await
                .map_err(|error| anyhow::anyhow!(error.category()))?;
            // If the peer disconnected before the authorization transaction returned,
            // its access-log event can arrive before that transaction's insert commits.
            let now = Instant::now();
            let pending = events.into_iter().filter(|event| {
                (!event.complete || event.status.starts_with('5')) && !done.contains(&event.id)
            });
            unmatched.extend(pending.map(|event| (event, now)));
            let excess = unmatched.len().saturating_sub(4096);
            unmatched.drain(..excess);
            self.offset += (end + 1) as u64;
        } else {
            anyhow::ensure!(count < buffer.len(), "oversized download completion record");
        }
        Ok(())
    }
}
