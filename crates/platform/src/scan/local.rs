//! Notification-driven book updates. This path has no authority to mark
//! missing entries, infer a move, or certify coverage of a whole root.
use std::{
    collections::BTreeSet,
    fs::File,
    path::{Path, PathBuf},
};

use tokio::sync::watch;

use super::{
    Counts, FileDiagnostic, FileDiagnostics, Inventory, ScanInput,
    automation::{self, CHANGED, RECONCILE},
    files::{self, DirectoryReader, Entry},
    prepare, publish_observed, stage_group, store,
};
use crate::pg::{Error, Pg};

// Locate the same uppermost book boundary as Checkpoint::make_groups.
// Only read immediate ancestors and their disc directories, never unrelated
// books. New folders may have no scan_location yet.
fn owner(
    pin: &File,
    path: &Path,
    remaining: &mut usize,
    stop: &watch::Receiver<bool>,
) -> Result<PathBuf, Error> {
    let parents: Vec<_> = path
        .ancestors()
        .skip(1)
        .take_while(|p| !p.as_os_str().is_empty())
        .collect();
    for dir in parents.into_iter().rev() {
        let mut todo = vec![dir.to_owned()];
        while let Some(current) = todo.pop() {
            let mut reader =
                DirectoryReader::open(pin, &current).map_err(|_| Error::Scan(RECONCILE))?;
            loop {
                let (entries, done) = reader
                    .page((*remaining).clamp(1, 512), stop)
                    .map_err(|_| Error::Scan("SCAN_DIRECTORY_UNREADABLE"))?;
                *remaining = remaining
                    .checked_sub(entries.len())
                    .ok_or(Error::Scan("SCAN_ENTRY_LIMIT"))?;
                if !files::directory_matches(
                    pin,
                    current.to_str().ok_or(Error::Scan(RECONCILE))?,
                    &reader.stamp,
                ) {
                    return Err(Error::Scan(RECONCILE));
                }
                for entry in entries {
                    match entry {
                        Entry::Track(_) => return Ok(dir.to_owned()),
                        Entry::Directory(name)
                            if current == dir && files::disc_name(Path::new(&name)) =>
                        {
                            todo.push(dir.join(name));
                        }
                        _ => {}
                    }
                }
                if done {
                    break;
                }
            }
        }
    }
    Ok(path.to_owned())
}

async fn paths_for_job(
    pg: &Pg,
    input: ScanInput<'_>,
    paths: &[String],
) -> Result<Vec<String>, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT coalesce((
            SELECT l.relative_path FROM scan_locations l
            WHERE l.root_id=$1 AND l.path_claimed AND l.state<>'missing'
              AND (l.relative_path=p OR starts_with(p,l.relative_path||'/'))
            ORDER BY length(l.relative_path) LIMIT 1
         ),p) AS path FROM unnest($2::text[]) p ORDER BY path",
    )
    .bind(input.root.root_id)
    .bind(paths)
    .fetch_all(&mut *conn)
    .await?)
}

async fn needs_root(pg: &Pg, input: ScanInput<'_>, path: &str) -> Result<bool, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT FROM scan_locations WHERE root_id=$1
        AND path_claimed AND state<>'missing' AND starts_with(relative_path,$2||'/'))",
    )
    .bind(input.root.root_id)
    .bind(path)
    .fetch_one(&mut *conn)
    .await?)
}

pub(super) async fn scan(
    pg: &Pg,
    input: ScanInput<'_>,
    paths: &[String],
    stop: &mut watch::Receiver<bool>,
    counts: &mut Counts,
) -> Result<Option<&'static str>, Error> {
    let paths = paths_for_job(pg, input, paths).await?;
    let mut diagnostics = FileDiagnostics::new();
    let mut issue = None;
    let mut needs_reconcile = false;
    let mut seen = BTreeSet::new();
    let mut remaining = input.settings.scan_entries;
    for path in paths {
        if *stop.borrow() {
            return Ok(None);
        }
        let pin = input
            .directory
            .try_clone()
            .map_err(|_| Error::Scan("ROOT_OFFLINE"))?;
        let cancel = stop.clone();
        let result = tokio::task::spawn_blocking(move || {
            let mut available = remaining;
            let path = owner(&pin, Path::new(&path), &mut available, &cancel)?;
            let group = path.to_str().ok_or(Error::Scan(RECONCILE))?;
            let inventory =
                Inventory::scoped(&pin, group, &mut available, &cancel).map_err(|_| {
                    Error::Scan(if available == 0 {
                        "SCAN_ENTRY_LIMIT"
                    } else {
                        RECONCILE
                    })
                })?;
            Ok::<_, Error>((inventory, available))
        })
        .await
        .map_err(|_| Error::Scan("SCAN_DIRECTORY_UNREADABLE"))?;
        let (inventory, left) = match result {
            Ok(result) => result,
            Err(Error::Scan(RECONCILE)) => {
                needs_reconcile = true;
                continue;
            }
            Err(error) => return Err(error),
        };
        remaining = left;
        if !seen.insert(inventory.group.clone()) {
            continue;
        }
        if inventory.paths.is_empty()
            || !inventory.book_boundary()
            || needs_root(pg, input, &inventory.group).await?
        {
            needs_reconcile = true;
            continue;
        }
        if inventory.changed(input.directory)
            || automation::active(pg, input)
                .await?
                .contains(&inventory.group)
        {
            counts.postponed.push(inventory.group);
            counts.books.pending += 1;
            continue;
        }
        if !inventory.current(input.directory) {
            return Err(Error::Scan("SCAN_DIRECTORY_UNREADABLE"));
        }
        counts.enumerated += inventory.total;
        store::progress(pg, input.job, counts, false).await?;
        let mut files = FileDiagnostics::new();
        let prepared = prepare(pg, input, &inventory, stop, counts, &mut files).await?;
        if *stop.borrow() {
            return Ok(None);
        }
        if inventory.changed(input.directory)
            || files.values().any(|issue| issue.code == CHANGED)
            || automation::active(pg, input)
                .await?
                .contains(&inventory.group)
        {
            counts.postponed.push(inventory.group);
            counts.books.pending += 1;
            continue;
        }
        if !inventory.current(input.directory) {
            return Err(Error::Scan("SCAN_DIRECTORY_UNREADABLE"));
        }
        let Some(mut data) = prepared else {
            counts.books.pending += 1;
            diagnostics.insert(
                inventory.group.clone(),
                FileDiagnostic {
                    state: "pending",
                    code: "SIDECAR_UNREADABLE",
                },
            );
            issue = Some("SIDECAR_UNREADABLE");
            continue;
        };
        if input.root.trust_local_moves
            && stage_group(pg, input.root, &inventory, &mut data)
                .await?
                .is_some()
        {
            needs_reconcile = true;
            continue;
        }
        if files.is_empty()
            && let Some(code) = data.diagnostic
        {
            files.insert(
                inventory.group.clone(),
                FileDiagnostic {
                    state: data.state,
                    code,
                },
            );
        }
        if !publish_observed(pg, input, &inventory, data, counts).await? {
            counts.postponed.push(inventory.group);
        } else {
            diagnostics.extend(files);
        }
    }
    if needs_reconcile {
        issue.get_or_insert(RECONCILE);
    } else if !counts.postponed.is_empty() {
        issue.get_or_insert(CHANGED);
    }
    if input.root.open().is_err() {
        return Err(Error::Scan("ROOT_OFFLINE"));
    }
    let walked = input.settings.scan_entries - remaining;
    let mut conn = pg.acquire_for_scan().await?;
    sqlx::query("UPDATE scan_runs SET walked_entries=$4 WHERE job_id=$1 AND root_id=$2 AND execution_generation=$3")
        .bind(input.job.job_id).bind(input.root.root_id).bind(input.job.generation)
        .bind(walked as i64).execute(&mut *conn).await?;
    drop(conn);
    store::finish_target(
        pg,
        input.job,
        input.root,
        if issue.is_some() {
            "interrupted"
        } else {
            "complete"
        },
        &diagnostics,
    )
    .await?;
    Ok(issue)
}
