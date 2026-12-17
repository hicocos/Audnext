use std::{fs::File, path::Path};

use futures_util::TryStreamExt;
use sqlx::{Connection, PgConnection, Postgres, Transaction, types::Json};
use tokio::sync::watch;

use super::{
    MoveEvidence, ScanInput, StagedGroup,
    automation::{self, ActivePaths},
    execution::{Execution, guard},
    files::{self, DirectoryReader, Entry, Inventory, Root},
    previous_names_released, sources_match,
    store::{FileDiagnostics, guard_root},
};
use crate::pg::{Error, Pg};

const PAGE: i64 = 32;

#[derive(Clone, Copy)]
pub(super) struct Checkpoint<'a> {
    pub pg: &'a Pg,
    pub job: Execution,
    pub root: &'a Root,
}

#[derive(sqlx::FromRow)]
struct Directory {
    dir_id: i64,
    path: String,
    depth: i16,
    stamp: Option<String>,
    cursor: i64,
    entries: i64,
    epoch: i32,
    done: bool,
}

#[derive(sqlx::FromRow)]
pub(super) struct Group {
    pub group_id: i64,
    pub group_path: String,
    pub dir_id: i64,
    pub leaf_name: Option<String>,
    pub directory: String,
    pub stamp: String,
    pub has_origin: bool,
    pub identity: Option<Vec<u8>>,
}

struct Segment {
    entries: i32,
    cursor: i64,
    done: bool,
    stamp: String,
    children: Vec<String>,
    tracks: Vec<String>,
}

impl Checkpoint<'_> {
    pub async fn guard(self, tx: &mut Transaction<'_, Postgres>) -> Result<(), Error> {
        guard(tx, self.job).await?;
        guard_root(tx, self.root).await
    }

    async fn init(self) -> Result<(), Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        self.guard(&mut tx).await?;
        sqlx::query(
            "INSERT INTO scan_inventory_work(job_id,root_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO scan_inventory_dirs(job_id,root_id,name,path,depth)
            VALUES($1,$2,'','',0) ON CONFLICT DO NOTHING",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .execute(&mut *tx)
        .await?;
        guard(&mut tx, self.job).await?;
        Ok(tx.commit().await?)
    }

    async fn directories(self, after: i64) -> Result<Vec<Directory>, Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        Ok(sqlx::query_as(
            "SELECT dir_id,path,depth,stamp,cursor,entries,epoch,done FROM scan_inventory_dirs
             WHERE job_id=$1 AND root_id=$2 AND dir_id>$3 AND stamp IS NOT NULL ORDER BY dir_id LIMIT $4")
            .bind(self.job.job_id).bind(self.root.root_id).bind(after).bind(PAGE)
            .fetch_all(&mut *conn).await?)
    }

    async fn pending(self, after: i64) -> Result<Option<Directory>, Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        // Parents have smaller IDs. An invalidated directory is visited
        // before any descendants that might be removed by its new enumeration.
        Ok(sqlx::query_as(
            "SELECT dir_id,path,depth,stamp,cursor,entries,epoch,done FROM scan_inventory_dirs
             WHERE job_id=$1 AND root_id=$2 AND NOT done AND dir_id>$3 ORDER BY dir_id LIMIT 1",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .bind(after)
        .fetch_optional(&mut *conn)
        .await?)
    }

    async fn reset(self, directory: &Directory) -> Result<(), Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        self.guard(&mut tx).await?;
        sqlx::query("DELETE FROM scan_inventory_tracks WHERE dir_id=$1")
            .bind(directory.dir_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "UPDATE scan_inventory_dirs SET stamp=NULL,cursor=0,entries=0,track_count=0,done=false,epoch=epoch+1
                     WHERE dir_id=$1",
        )
        .bind(directory.dir_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE scan_inventory_work SET entries=entries-$3 WHERE job_id=$1 AND root_id=$2",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .bind(directory.entries)
        .execute(&mut *tx)
        .await?;
        guard(&mut tx, self.job).await?;
        Ok(tx.commit().await?)
    }

    async fn record(
        self,
        tx: &mut Transaction<'_, Postgres>,
        peak: i32,
        initial: bool,
    ) -> Result<i64, Error> {
        Ok(sqlx::query_scalar(
            "UPDATE scan_runs r SET walked_entries=w.entries,inventory_slices=w.slices,
              enumeration_buffer_peak=greatest(r.enumeration_buffer_peak,$4),
              reused_entries=CASE WHEN $5 THEN w.entries ELSE r.reused_entries END
             FROM scan_inventory_work w WHERE r.job_id=$1 AND r.root_id=$2
               AND r.execution_generation=$3 AND w.job_id=$1 AND w.root_id=$2 RETURNING w.entries",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .bind(self.job.generation)
        .bind(peak)
        .bind(initial)
        .fetch_one(&mut **tx)
        .await?)
    }

    async fn initial_progress(self) -> Result<i64, Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        self.guard(&mut tx).await?;
        let entries = self.record(&mut tx, 0, true).await?;
        guard(&mut tx, self.job).await?;
        tx.commit().await?;
        Ok(entries)
    }

    async fn save(self, directory: &Directory, segment: Segment) -> Result<i64, Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        self.guard(&mut tx).await?;
        if !segment.children.is_empty() {
            sqlx::query(
                "INSERT INTO scan_inventory_dirs(job_id,root_id,parent_id,name,path,depth,seen_epoch)
                 SELECT $1,$2,$3,name,CASE WHEN $4='' THEN name ELSE $4||'/'||name END,$5,$6
                 FROM unnest($7::text[]) name
                 ON CONFLICT (parent_id,name) DO UPDATE SET seen_epoch=excluded.seen_epoch
                 WHERE scan_inventory_dirs.seen_epoch<>excluded.seen_epoch")
                .bind(self.job.job_id).bind(self.root.root_id).bind(directory.dir_id)
                .bind(&directory.path).bind(directory.depth+1).bind(directory.epoch).bind(segment.children)
                .execute(&mut *tx).await?;
        }
        let track_count = segment.tracks.len() as i32;
        if track_count > 0 {
            sqlx::query("INSERT INTO scan_inventory_tracks(dir_id,name) SELECT $1,name FROM unnest($2::text[]) name")
                .bind(directory.dir_id).bind(segment.tracks).execute(&mut *tx).await?;
        }
        let removed: i64 = if segment.done && directory.epoch > 1 {
            let removed = sqlx::query_scalar(
                "WITH RECURSIVE removed AS (
                   SELECT dir_id,entries FROM scan_inventory_dirs WHERE parent_id=$1 AND seen_epoch<>$2
                   UNION ALL SELECT d.dir_id,d.entries FROM scan_inventory_dirs d JOIN removed p ON d.parent_id=p.dir_id
                 ) SELECT coalesce(sum(entries),0)::bigint FROM removed")
                .bind(directory.dir_id).bind(directory.epoch).fetch_one(&mut *tx).await?;
            sqlx::query("DELETE FROM scan_inventory_dirs WHERE parent_id=$1 AND seen_epoch<>$2")
                .bind(directory.dir_id)
                .bind(directory.epoch)
                .execute(&mut *tx)
                .await?;
            removed
        } else {
            0
        };
        sqlx::query("UPDATE scan_inventory_dirs SET stamp=$2,cursor=$3,entries=entries+$4::int,done=$5,track_count=track_count+$6::int WHERE dir_id=$1")
            .bind(directory.dir_id).bind(segment.stamp).bind(segment.cursor).bind(segment.entries)
            .bind(segment.done).bind(track_count).execute(&mut *tx).await?;
        sqlx::query(
            "UPDATE scan_inventory_work SET entries=entries+$3::int-$4::bigint,slices=slices+($3::int>0)::int
                     WHERE job_id=$1 AND root_id=$2",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .bind(segment.entries)
        .bind(removed)
        .execute(&mut *tx)
        .await?;
        let entries = self.record(&mut tx, segment.entries, false).await?;
        guard(&mut tx, self.job).await?;
        tx.commit().await?;
        Ok(entries)
    }

    pub async fn walk(
        self,
        input: ScanInput<'_>,
        skipped: &mut ActivePaths,
        stop: &watch::Receiver<bool>,
    ) -> Result<bool, Error> {
        let pin = input.directory;
        let cap = input.settings.scan_entries;
        let slice = input.settings.enumeration_slice;
        self.init().await?;
        let hot = automation::active(self.pg, input).await?;
        if hot.covers_directory("") {
            return Err(Error::Scan(automation::CHANGED));
        }
        let mut after = 0;
        while !*stop.borrow() {
            let records = self.directories(after).await?;
            if records.is_empty() {
                break;
            }
            for directory in records {
                after = directory.dir_id;
                let path = Path::new(&directory.path);
                let current = if directory.done {
                    files::directory_matches(
                        pin,
                        &directory.path,
                        directory.stamp.as_deref().unwrap_or(""),
                    )
                } else {
                    DirectoryReader::open(pin, path).is_ok_and(|mut reader| {
                        directory.stamp.as_deref() == Some(&reader.stamp)
                            && reader.restartable
                            && reader.resume(directory.cursor).is_ok()
                    })
                };
                if !current {
                    self.reset(&directory).await?;
                }
            }
        }

        let mut entries = self.initial_progress().await? as usize;
        if entries > cap {
            return Err(Error::Scan("SCAN_ENTRY_LIMIT"));
        }
        // Leave a skipped directory unfinished in the durable checkpoint.
        // A replacement worker will reconsider it. Only this attempt's
        // cursor advances, allowing independent siblings to be enumerated.
        let mut after = 0;
        while !*stop.borrow() {
            let Some(directory) = self.pending(after).await? else {
                return Ok(true);
            };
            after = directory.dir_id;
            if hot.covers_directory(&directory.path) || skipped.covers_directory(&directory.path) {
                skipped.postpone(&directory.path);
                continue;
            }
            let can_skip = input.automatic && directory.depth > 0;
            let mut reader = match DirectoryReader::open(pin, Path::new(&directory.path)) {
                Ok(reader) => reader,
                Err(error)
                    if can_skip
                        && matches!(
                            error.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) =>
                {
                    skipped.postpone(&directory.path);
                    continue;
                }
                Err(_) => return Err(Error::Scan("SCAN_DIRECTORY_UNREADABLE")),
            };
            if let Some(stamp) = &directory.stamp
                && (&reader.stamp != stamp || reader.resume(directory.cursor).is_err())
            {
                return Ok(false);
            }
            loop {
                // Peek only when the exact hard cap was reached, to distinguish
                // a complete directory from an additional, uncovered entry.
                let remaining = cap.saturating_sub(entries);
                let limit = slice.min(remaining).max(1);
                let stop = stop.clone();
                let Ok((next, Ok((records, done)))) = tokio::task::spawn_blocking(move || {
                    let result = reader.page(limit, &stop);
                    (reader, result)
                })
                .await
                else {
                    return Ok(false);
                };
                reader = next;
                if records.len() > remaining {
                    return Err(Error::Scan("SCAN_ENTRY_LIMIT"));
                }
                if !files::directory_matches(pin, &directory.path, &reader.stamp) {
                    if files::directory_changed(pin, &directory.path, &reader.stamp) {
                        if can_skip {
                            skipped.postpone(&directory.path);
                            break;
                        }
                        return Err(Error::Scan(automation::CHANGED));
                    }
                    return Err(Error::Scan("SCAN_DIRECTORY_UNREADABLE"));
                }
                let mut segment = Segment {
                    entries: records.len() as i32,
                    cursor: reader.cookie,
                    done,
                    stamp: reader.stamp.clone(),
                    children: Vec::new(),
                    tracks: Vec::new(),
                };
                for record in records {
                    match record {
                        Entry::Directory(name) => segment.children.push(name),
                        Entry::Track(name) => segment.tracks.push(name),
                        Entry::Other => {}
                    }
                }
                entries = self.save(&directory, segment).await? as usize;
                if done {
                    break;
                }
            }
        }
        Ok(false)
    }

    pub(super) async fn changed_on(
        self,
        conn: &mut PgConnection,
        pin: &File,
    ) -> Result<bool, Error> {
        let mut dirs=sqlx::query_as::<_,(String,String)>(
            "SELECT path,stamp FROM scan_inventory_dirs WHERE job_id=$1 AND root_id=$2 AND stamp IS NOT NULL")
            .bind(self.job.job_id).bind(self.root.root_id).fetch(conn);
        while let Some((path, stamp)) = dirs.try_next().await? {
            if files::directory_changed(pin, &path, &stamp) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub async fn current(self, pin: &File, stop: &watch::Receiver<bool>) -> Result<bool, Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        self.current_on(&mut conn, pin, Some(stop)).await
    }

    pub(super) async fn current_on(
        self,
        conn: &mut PgConnection,
        pin: &File,
        stop: Option<&watch::Receiver<bool>>,
    ) -> Result<bool, Error> {
        let mut dirs = sqlx::query_as::<_, (String, Option<String>, bool)>(
            "SELECT path,stamp,done FROM scan_inventory_dirs
             WHERE job_id=$1 AND root_id=$2 ORDER BY dir_id",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .fetch(conn);
        while let Some((path, stamp, done)) = dirs.try_next().await? {
            if stop.is_some_and(|stop| *stop.borrow())
                || !done
                || !stamp.is_some_and(|stamp| files::directory_matches(pin, &path, &stamp))
            {
                return Ok(false);
            }
        }
        Ok(!stop.is_some_and(|stop| *stop.borrow()))
    }

    pub async fn make_groups(self) -> Result<i64, Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        self.guard(&mut tx).await?;
        sqlx::query("DELETE FROM scan_inventory_groups WHERE job_id=$1 AND root_id=$2")
            .bind(self.job.job_id)
            .bind(self.root.root_id)
            .execute(&mut *tx)
            .await?;
        // ABS roots contain independent files. Elsewhere the first folder
        // containing audio owns its subtree, including numbered discs. Build
        // the candidate set before walking it so getdents order never matters.
        sqlx::query(
            "WITH RECURSIVE candidates AS MATERIALIZED (
                SELECT DISTINCT CASE WHEN d.depth>1 AND d.name ~* '^(cd|disc|disk)[[:space:]]*[0-9]{1,3}$'
                               THEN d.parent_id ELSE d.dir_id END AS dir_id
                FROM scan_inventory_dirs d
                WHERE d.job_id=$1 AND d.root_id=$2 AND d.parent_id IS NOT NULL
                  AND d.done AND d.track_count>0
             ), walk(dir_id) AS (
                SELECT dir_id FROM scan_inventory_dirs WHERE job_id=$1 AND root_id=$2 AND parent_id IS NULL
                UNION ALL
                SELECT d.dir_id FROM walk w JOIN scan_inventory_dirs d ON d.parent_id=w.dir_id
                WHERE d.done AND NOT EXISTS (SELECT FROM candidates c WHERE c.dir_id=w.dir_id)
             )
             INSERT INTO scan_inventory_groups(job_id,root_id,dir_id,group_path,leaf_name,path_hash)
             SELECT $1,$2,dir_id,path,leaf,sha256(convert_to(path,'UTF8')) FROM (
                SELECT d.dir_id,t.name AS path,t.name AS leaf FROM scan_inventory_dirs d
                  JOIN scan_inventory_tracks t USING(dir_id)
                  WHERE d.job_id=$1 AND d.root_id=$2 AND d.parent_id IS NULL AND d.track_count>0
                UNION ALL
                SELECT d.dir_id,d.path,NULL FROM walk JOIN candidates USING(dir_id)
                  JOIN scan_inventory_dirs d USING(dir_id)
             ) observed ORDER BY path COLLATE \"C\"")
            .bind(self.job.job_id).bind(self.root.root_id).execute(&mut *tx).await?;
        let tracks = sqlx::query_scalar(
            "SELECT coalesce(sum(track_count),0)::bigint FROM scan_inventory_dirs
             WHERE job_id=$1 AND root_id=$2 AND done",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .fetch_one(&mut *tx)
        .await?;
        guard(&mut tx, self.job).await?;
        tx.commit().await?;
        Ok(tracks)
    }

    pub async fn groups(self, after: i64, staged_only: bool) -> Result<Vec<Group>, Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        Ok(sqlx::query_as(
            "SELECT g.group_id,g.group_path,g.dir_id,g.leaf_name,d.path AS directory,d.stamp,
                    g.origin_id IS NOT NULL AS has_origin,g.move_identity AS identity
             FROM scan_inventory_groups g JOIN scan_inventory_dirs d USING(dir_id)
             WHERE g.job_id=$1 AND g.root_id=$2 AND g.group_id>$3 AND (NOT $4 OR g.staged)
             ORDER BY g.group_id LIMIT $5",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .bind(after)
        .bind(staged_only)
        .bind(PAGE)
        .fetch_all(&mut *conn)
        .await?)
    }

    pub async fn book(self, group: &Group, limit: usize) -> Result<Inventory, Error> {
        if let Some(leaf) = &group.leaf_name {
            return Ok(Inventory {
                group: group.group_path.clone(),
                paths: vec![leaf.clone()],
                directories: vec![(group.directory.clone(), group.stamp.clone())],
                total: 1,
            });
        }
        let mut conn = self.pg.acquire_for_scan().await?;
        let members: Vec<(i64, String, String)> = sqlx::query_as(
            "WITH RECURSIVE members AS (
                SELECT dir_id,path,stamp FROM scan_inventory_dirs WHERE dir_id=$1
                UNION ALL SELECT d.dir_id,d.path,d.stamp FROM members m
                    JOIN scan_inventory_dirs d ON d.parent_id=m.dir_id
             ) SELECT dir_id,path,stamp FROM members ORDER BY path COLLATE \"C\"",
        )
        .bind(group.dir_id)
        .fetch_all(&mut *conn)
        .await?;
        let ids: Vec<_> = members.iter().map(|m| m.0).collect();
        let mut paths: Vec<String> = sqlx::query_scalar(
            "SELECT d.path||'/'||t.name FROM scan_inventory_tracks t JOIN scan_inventory_dirs d USING(dir_id)
             WHERE t.dir_id=ANY($1) ORDER BY d.path COLLATE \"C\",t.name LIMIT $2",
        )
        .bind(&ids)
        .bind(i64::try_from(limit).ok().and_then(|n| n.checked_add(1)))
        .fetch_all(&mut *conn)
        .await?;
        let total = if paths.len() <= limit {
            paths.len() as i64
        } else {
            sqlx::query_scalar("SELECT count(*) FROM scan_inventory_tracks WHERE dir_id=ANY($1)")
                .bind(&ids)
                .fetch_one(&mut *conn)
                .await?
        };
        files::sort_tracks(&mut paths);
        Ok(Inventory {
            group: group.group_path.clone(),
            directories: members
                .into_iter()
                .map(|(_, path, stamp)| (path, stamp))
                .collect(),
            paths,
            total,
        })
    }

    pub async fn stage(
        self,
        group: &Group,
        plan: &StagedGroup,
        paths: &[String],
    ) -> Result<(), Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        self.guard(&mut tx).await?;
        sqlx::query(
            "UPDATE scan_inventory_groups SET staged=true,move_identity=$2,origin_id=$3,evidence=$4,ordered_files=$5
             WHERE group_id=$1")
            .bind(group.group_id).bind(&plan.identity)
            .bind(plan.movement.as_ref().map(|plan| plan.origin.location_id))
            .bind(plan.movement.as_ref().map(Json))
            .bind(plan.movement.as_ref().map(|_| Json(paths)))
            .execute(&mut *tx).await?;
        guard(&mut tx, self.job).await?;
        Ok(tx.commit().await?)
    }

    pub async fn mark_staged_for_recheck(self) -> Result<i64, Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        self.guard(&mut tx).await?;
        let updated=sqlx::query(
            "UPDATE scan_locations l SET diagnostic='SOURCE_SET_CHANGED' FROM scan_inventory_groups g
             WHERE g.job_id=$1 AND g.root_id=$2 AND g.staged AND l.root_id=g.root_id
               AND l.relative_path=g.group_path AND l.path_claimed AND l.state<>'missing'
               AND l.diagnostic IS DISTINCT FROM 'SOURCE_SET_CHANGED'")
            .bind(self.job.job_id).bind(self.root.root_id).execute(&mut *tx).await?;
        guard(&mut tx, self.job).await?;
        tx.commit().await?;
        Ok(updated.rows_affected() as i64)
    }

    pub async fn relocate(self, stop: &watch::Receiver<bool>) -> Result<Option<i64>, Error> {
        let mut conn = self.pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        self.guard(&mut tx).await?;
        let Ok(pin) = self.root.open() else {
            return Ok(None);
        };
        sqlx::query(
            "UPDATE scan_inventory_groups SET origin_id=NULL,evidence=NULL,ordered_files=NULL
             WHERE job_id=$1 AND root_id=$2 AND origin_id IS NOT NULL AND move_identity IN (
                 SELECT move_identity FROM scan_inventory_groups WHERE job_id=$1 AND root_id=$2 AND origin_id IS NOT NULL
                 GROUP BY move_identity HAVING count(*)>1)")
            .bind(self.job.job_id).bind(self.root.root_id).execute(&mut *tx).await?;

        let mut after = 0;
        let mut moves = 0;
        while !*stop.borrow() {
            let Some(plan) = self.next_move(&mut tx, after).await? else {
                break;
            };
            after = plan.group_id;
            let evidence = &plan.evidence.0;
            match previous_names_released(&pin, evidence) {
                Ok(false) => {
                    sqlx::query("UPDATE scan_inventory_groups SET origin_id=NULL,evidence=NULL,ordered_files=NULL WHERE group_id=$1")
                        .bind(after).execute(&mut *tx).await?;
                    continue;
                }
                Ok(true) => {}
                Err(_) => return Ok(None),
            }
            if !plan.paths_current(&pin) {
                return Ok(None);
            }
            moves += 1;
        }
        if *stop.borrow() {
            return Ok(None);
        }
        if moves == 0 {
            tx.commit().await?;
            return Ok(Some(0));
        }

        let mut displaced = sqlx::query_as::<_, (Json<Vec<String>>, Json<Vec<String>>)>(
            "SELECT l.files,g.ordered_files
             FROM scan_inventory_groups g JOIN scan_locations l
               ON l.root_id=g.root_id AND l.relative_path=g.group_path AND l.path_claimed
             WHERE g.job_id=$1 AND g.root_id=$2 AND g.origin_id IS NOT NULL
               AND NOT EXISTS (SELECT FROM scan_inventory_groups src
                  WHERE src.job_id=$1 AND src.root_id=$2 AND src.origin_id=l.location_id)",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .fetch(&mut *tx);
        let mut displacements = 0;
        while let Some((old, incoming)) = displaced.try_next().await? {
            if *stop.borrow()
                || !old
                    .iter()
                    .all(|path| incoming.contains(path) || files::missing(&pin, path))
            {
                return Ok(None);
            }
            displacements += 1;
        }
        drop(displaced);

        sqlx::query(
            "WITH incoming AS (
                SELECT origin_id,group_path FROM scan_inventory_groups
                WHERE job_id=$1 AND root_id=$2 AND origin_id IS NOT NULL
             ), affected AS (
                SELECT l.location_id,l.state,EXISTS(SELECT FROM incoming n WHERE n.origin_id=l.location_id) AS moving
                FROM scan_locations l WHERE l.root_id=$2 AND
                  (EXISTS (SELECT FROM incoming n WHERE n.origin_id=l.location_id)
                   OR (l.path_claimed AND EXISTS (SELECT FROM incoming n WHERE n.group_path=l.relative_path)))
             ), cleared AS (
                UPDATE scan_locations l SET path_claimed=false,state='missing',diagnostic=NULL FROM affected a
                WHERE l.location_id=a.location_id
                RETURNING l.location_id,l.relative_path,l.version_id,l.files,l.state,a.state AS old_state,a.moving
             ) INSERT INTO scan_location_history(location_id,generation,relative_path,version_id,files,state)
               SELECT location_id,$3,relative_path,version_id,files,state FROM cleared
               WHERE NOT moving AND old_state<>'missing'")
            .bind(self.job.job_id).bind(self.root.root_id).bind(self.root.generation).execute(&mut *tx).await?;
        let assigned = sqlx::query(
            "WITH moved AS (
                UPDATE scan_locations l SET relative_path=g.group_path,files=g.ordered_files,path_claimed=true,state='available'
                FROM scan_inventory_groups g
                WHERE g.job_id=$1 AND g.root_id=$2 AND l.location_id=g.origin_id
                RETURNING l.location_id,l.relative_path,l.version_id,l.files,l.state
             ) INSERT INTO scan_location_history(location_id,generation,relative_path,version_id,files,state)
               SELECT location_id,$3,relative_path,version_id,files,state FROM moved")
            .bind(self.job.job_id).bind(self.root.root_id).bind(self.root.generation).execute(&mut *tx).await?;
        if assigned.rows_affected() != moves || self.root.open().is_err() || *stop.borrow() {
            return Ok(None);
        }
        // A catalog statement can wait after the first filesystem checks.
        // Confirm the same observations before making the move visible.
        let mut after = 0;
        while let Some(plan) = self.next_move(&mut tx, after).await? {
            after = plan.group_id;
            if *stop.borrow()
                || !plan.paths_current(&pin)
                || !matches!(previous_names_released(&pin, &plan.evidence), Ok(true))
            {
                return Ok(None);
            }
        }
        guard(&mut tx, self.job).await?;
        tx.commit().await?;
        Ok(Some(assigned.rows_affected() as i64 + displacements))
    }

    async fn next_move(
        self,
        tx: &mut Transaction<'_, Postgres>,
        after: i64,
    ) -> Result<Option<MoveRow>, Error> {
        Ok(sqlx::query_as(
            "SELECT g.group_id,g.evidence,g.ordered_files,d.path AS directory,d.stamp,
                    old_dir.path AS old_dir,old_dir.stamp AS old_stamp
             FROM scan_inventory_groups g JOIN scan_inventory_dirs d USING(dir_id)
             LEFT JOIN scan_inventory_groups old ON old.job_id=g.job_id AND old.root_id=g.root_id
                AND (g.evidence->'origin'->>'path_claimed')::boolean
                AND old.path_hash=sha256(convert_to(g.evidence->'origin'->>'relative_path','UTF8'))
                AND old.group_path=g.evidence->'origin'->>'relative_path' 
             LEFT JOIN scan_inventory_dirs old_dir ON old_dir.dir_id=old.dir_id
             WHERE g.job_id=$1 AND g.root_id=$2 AND g.group_id>$3 AND g.origin_id IS NOT NULL
             ORDER BY g.group_id LIMIT 1",
        )
        .bind(self.job.job_id)
        .bind(self.root.root_id)
        .bind(after)
        .fetch_optional(&mut **tx)
        .await?)
    }

    pub async fn diagnostics(self, diagnostics: &FileDiagnostics) -> Result<(), Error> {
        if diagnostics.is_empty() {
            return Ok(());
        }
        let mut conn = self.pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        self.guard(&mut tx).await?;
        sqlx::query(
            "INSERT INTO scan_run_files(job_id,root_id,execution_generation,path,path_hash,state,code)
             SELECT $1,$2,$3,d.key,sha256(convert_to(d.key,'UTF8')),d.value->>'state',d.value->>'code'
             FROM jsonb_each($4) d ON CONFLICT (job_id,root_id,execution_generation,path_hash)
                 DO UPDATE SET state=excluded.state,code=excluded.code")
             .bind(self.job.job_id).bind(self.root.root_id).bind(self.job.generation)
             .bind(Json(diagnostics)).execute(&mut *tx).await?;
        guard(&mut tx, self.job).await?;
        Ok(tx.commit().await?)
    }
}

#[derive(sqlx::FromRow)]
struct MoveRow {
    group_id: i64,
    evidence: Json<MoveEvidence>,
    ordered_files: Json<Vec<String>>,
    directory: String,
    stamp: String,
    old_dir: Option<String>,
    old_stamp: Option<String>,
}

impl MoveRow {
    fn paths_current(&self, pin: &File) -> bool {
        self.ordered_files.len() == self.evidence.stamps.len()
            && files::directory_matches(pin, &self.directory, &self.stamp)
            && sources_match(
                pin,
                &self.ordered_files,
                &self.evidence.stamps,
                &self.evidence.sidecars,
            )
            && self
                .evidence
                .directories
                .iter()
                .all(|(path, stamp)| files::directory_matches(pin, path, stamp))
            && self
                .old_dir
                .as_deref()
                .zip(self.old_stamp.as_deref())
                .is_none_or(|(path, stamp)| files::directory_matches(pin, path, stamp))
    }
}

pub(super) async fn cleanup(
    runtime: &crate::http::Runtime,
    mut stop: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    use std::time::{Duration, Instant};

    let mut batch = 4096_i64;
    while !*stop.borrow() {
        let mut delay = Duration::from_secs(2);
        if runtime.worker_database_ready() {
            let started = Instant::now();
            match reap(runtime.pg(), batch).await {
                Ok(true) => {
                    // Drain sustained backlogs faster, but yield the pool
                    // between short transactions, especially on slow disks.
                    if started.elapsed() > Duration::from_millis(100) {
                        batch = (batch / 2).max(512);
                        delay = Duration::from_millis(150);
                    } else {
                        batch = (batch * 2).min(16384);
                        delay = Duration::from_millis(40);
                    }
                }
                Ok(false) => batch = 4096,
                Err(error) => {
                    batch = (batch / 2).max(512);
                    tracing::warn!(
                        event = "scan_inventory_cleanup_failed",
                        cause = error.category()
                    );
                }
            }
        }
        tokio::select! {
            _ = stop.wait_for(|s| *s) => break,
            _ = tokio::time::sleep(delay) => {}
        }
    }
    Ok(())
}

async fn reap(pg: &Pg, batch: i64) -> Result<bool, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let mut tx = conn.begin().await?;
    let work: Option<(uuid::Uuid, uuid::Uuid)> = sqlx::query_as(
        "SELECT w.job_id,w.root_id FROM scan_inventory_work w JOIN scan_jobs j USING(job_id)
         WHERE j.state IN ('succeeded','failed','cancelled','deferred') ORDER BY j.ended_at,w.root_id
         LIMIT 1 FOR UPDATE OF w SKIP LOCKED",
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((job, root)) = work {
        // Bound cleanup by physical rows in this statement. A self-join on
        // (dir_id,name) with stale planner stats can repeatedly scan a new
        // library. The parent work row is locked and the job is terminal.
        let groups = sqlx::query("DELETE FROM scan_inventory_groups WHERE group_id IN (
            SELECT group_id FROM scan_inventory_groups WHERE job_id=$1 AND root_id=$2 ORDER BY group_id LIMIT 4096)")
            .bind(job).bind(root).execute(&mut *tx).await?;
        // Match the (dir_id, name) primary key. Without this ordering a
        // freshly restored database can choose a sequential scan for the
        // LIMIT, walking millions of unrelated rows to find the next page.
        let tracks = sqlx::query(
            "DELETE FROM scan_inventory_tracks WHERE ctid=ANY(ARRAY(
            SELECT t.ctid FROM scan_inventory_tracks t WHERE t.dir_id=ANY(ARRAY(
                SELECT dir_id FROM scan_inventory_dirs WHERE job_id=$1 AND root_id=$2))
            ORDER BY t.dir_id,t.name LIMIT $3))",
        )
        .bind(job)
        .bind(root)
        .bind(batch)
        .execute(&mut *tx)
        .await?;
        if groups.rows_affected() == 4096 || tracks.rows_affected() == batch as u64 {
            tx.commit().await?;
            return Ok(true);
        }
        // All remaining children have greater IDs. Never cascade past rows
        // deliberately selected for this bounded cleanup page.
        sqlx::query(
            "DELETE FROM scan_inventory_dirs WHERE dir_id IN (
            SELECT d.dir_id FROM scan_inventory_dirs d WHERE d.job_id=$1 AND d.root_id=$2
              AND NOT EXISTS (SELECT FROM scan_inventory_dirs child WHERE child.parent_id=d.dir_id)
            ORDER BY d.dir_id DESC LIMIT 4096)",
        )
        .bind(job)
        .bind(root)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM scan_inventory_work w WHERE job_id=$1 AND root_id=$2
              AND NOT EXISTS (SELECT FROM scan_inventory_dirs d WHERE d.job_id=w.job_id AND d.root_id=w.root_id)")
            .bind(job).bind(root).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(work.is_some())
}
