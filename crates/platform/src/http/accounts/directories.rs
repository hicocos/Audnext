use super::{Api, Problem, admin, id, lock_admin_write, typed_input, uuid};
use crate::{
    pg::{self, accounts, catalog},
    scan::{cover, files},
};
use axum::{
    Json, Router,
    extract::{
        Path, Query, Request, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderMap, StatusCode},
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::Connection;
use std::{
    collections::BTreeSet,
    env,
    fs::{self, File},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::{Path as FsPath, PathBuf},
};
use uuid::Uuid;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/scan-directories", get(browse))
        .route("/api/v1/admin/scan-roots", post(bind))
        .route(
            "/api/v1/operations/libraries/{library_id}/roots",
            get(roots),
        )
        .route(
            "/api/v1/operations/libraries/{library_id}/roots/{root_id}",
            delete(detach),
        )
}

fn configured() -> Option<PathBuf> {
    let base = PathBuf::from(env::var_os("AB_SCAN_BASE_DIR")?);
    (base.is_absolute() && base.parent().is_some() && base.to_str().is_some()).then_some(base)
}

fn valid_path(path: &str) -> bool {
    path.len() <= 3072
        && (path.is_empty()
            || path.split('/').all(|segment| {
                !segment.is_empty()
                    && segment.len() <= 255
                    && !segment.starts_with('.')
                    && !segment.contains('\\')
                    && !segment.chars().any(char::is_control)
            }))
}

struct Candidate {
    base: PathBuf,
    folder: String,
    dev: String,
    ino: String,
    marker: Uuid,
    marker_root: Option<String>,
    handle: File,
}
impl Candidate {
    fn pin(&self) -> String {
        cover::path_hash(&catalog::digest(&(
            &self.folder,
            &self.dev,
            &self.ino,
            self.marker,
            &self.marker_root,
        )))
    }
}

fn inspect(base: &FsPath, path: &str) -> anyhow::Result<Candidate> {
    anyhow::ensure!(valid_path(path), "invalid relative directory");
    // Open the configured directory first, without following symlinks. Each
    // descendant is resolved relative to its fd, never by canonicalizing input.
    let anchor = files::absolute(base)?;
    let base_marker = files::root_marker(&anchor)?;
    let base = base.canonicalize()?;
    anyhow::ensure!(base.parent().is_some(), "invalid base");
    let handle = files::relative(&anchor, FsPath::new(path), true)?;
    let meta = handle.metadata()?;
    let (marker, marker_root) = if path.is_empty() {
        (base_marker, None)
    } else if files::read_small(&handle, FsPath::new(files::MARKER), 40)?.is_some() {
        (files::root_marker(&handle)?, None)
    } else {
        (
            base_marker,
            Some(
                base.to_str()
                    .ok_or_else(|| anyhow::anyhow!("base encoding"))?
                    .to_owned(),
            ),
        )
    };
    let folder = if path.is_empty() {
        base.clone()
    } else {
        base.join(path)
    };
    let folder = folder
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("directory encoding"))?
        .to_owned();
    anyhow::ensure!(folder.len() <= 2048, "directory path too long");
    Ok(Candidate {
        base,
        folder,
        dev: meta.dev().to_string(),
        ino: meta.ino().to_string(),
        marker,
        marker_root,
        handle,
    })
}

fn unavailable() -> Problem {
    Problem::Domain(
        StatusCode::CONFLICT,
        "SCAN_DIRECTORY_UNAVAILABLE",
        "无法读取目录或书库标记，请检查媒体目录配置、挂载和读取权限",
    )
}
async fn candidate(path: String) -> Result<Candidate, Problem> {
    if !valid_path(&path) {
        return Err(Problem::InvalidFields);
    }
    let base = configured().ok_or_else(unavailable)?;
    tokio::task::spawn_blocking(move || inspect(&base, &path))
        .await
        .map_err(|_| unavailable())?
        .map_err(|_| unavailable())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Browse {
    #[serde(default)]
    path: String,
    cursor: Option<String>,
}

fn directory_changed() -> Problem {
    Problem::Domain(
        StatusCode::CONFLICT,
        "SCAN_DIRECTORY_CHANGED",
        "目录已经变化，请重新选择",
    )
}

fn browse_page(
    current: Candidate,
    page: Browse,
    bound: &[(String, String)],
) -> Result<Json<Value>, Problem> {
    const PAGE: usize = 256;
    let pin = current.pin();
    let stamp = || {
        current
            .handle
            .metadata()
            .map(files::Stamp::from)
            .map_err(|_| unavailable())
    };
    let before = stamp()?;
    let version = cover::path_hash(&catalog::digest(&(&pin, before.key())));
    let mut after = "";
    if let Some(cursor) = &page.cursor {
        let (key, name) = cursor.split_once(':').ok_or(Problem::InvalidFields)?;
        if name.is_empty() || name.contains('/') || !valid_path(name) {
            return Err(Problem::InvalidFields);
        }
        if key != version {
            return Err(directory_changed());
        }
        after = name;
    }
    // Filesystem iteration is unordered. Keep only the next page (and a
    // lookahead) in memory, but count audio and eligible folders across the entire directory.
    let mut names = BTreeSet::<String>::new();
    let mut audio = 0u64;
    let mut folders = 0usize;
    let dir = fs::read_dir(format!("/proc/self/fd/{}", current.handle.as_raw_fd()))
        .map_err(|_| unavailable())?;
    for entry in dir {
        let entry = entry.map_err(|_| unavailable())?;
        let kind = entry.file_type().map_err(|_| unavailable())?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !valid_path(&name) {
            continue;
        }
        if kind.is_file() && files::audio(FsPath::new(&name)) {
            audio += 1;
        }
        if !kind.is_dir() || files::relative(&current.handle, FsPath::new(&name), true).is_err() {
            continue;
        }
        folders += 1;
        if name.as_str() <= after
            || (names.len() > PAGE && names.last().is_some_and(|last| &name >= last))
        {
            continue;
        }
        names.insert(name);
        if names.len() > PAGE + 1 {
            names.pop_last();
        }
    }
    if stamp()? != before {
        return Err(directory_changed());
    }
    let next = (names.len() > PAGE).then(|| {
        names.pop_last();
        format!("{version}:{}", names.last().expect("full page"))
    });
    let overlap = |folder: &FsPath| {
        bound
            .iter()
            .find(|(other, _)| folder.starts_with(other) || FsPath::new(other).starts_with(folder))
            .map(|(_, name)| name.as_str())
    };
    let folder = FsPath::new(&current.folder);
    let items: Vec<_> = names
        .into_iter()
        .map(|name| json!({"name":name, "overlap":overlap(&folder.join(&name))}))
        .collect();
    Ok(Json(
        json!({"base":current.base,"path":page.path,"absolute_path":current.folder,"pin":pin,
        "overlap":overlap(folder),"items":items,"audio_files":audio,"total_pages":folders.div_ceil(PAGE),
        "truncated":next.is_some(),"next_cursor":next}),
    ))
}

async fn browse(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<Browse>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let Query(page) = query.map_err(|_| Problem::Invalid)?;
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let bound:Vec<(String,String)>=sqlx::query_as(
        "SELECT r.absolute_path,l.name FROM library_roots r JOIN libraries l USING(library_id) WHERE detached_at IS NULL"
    ).fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
    drop(conn);
    let current = candidate(page.path.clone()).await?;
    tokio::task::spawn_blocking(move || browse_page(current, page, &bound))
        .await
        .map_err(|_| unavailable())?
}

async fn roots(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let library = id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    catalog::authorized_library(&mut conn, principal.user_id, library, true).await?;
    let list:Vec<Value>=sqlx::query_scalar(
        "SELECT jsonb_build_object('root_id',r.root_id,
            'path',CASE WHEN $2 THEN r.absolute_path ELSE regexp_replace(r.absolute_path,'^.*/','') END,
            'availability',r.availability,'coverage',r.scan_coverage,'reconciled_at',r.reconciled_at,
            'pending',(SELECT to_jsonb(c)-'root_id' FROM scan_change_status c WHERE c.root_id=r.root_id),
            'configured_at',r.configured_at,'item_count',(SELECT count(*) FROM scan_locations l WHERE l.root_id=r.root_id))
         FROM library_roots r WHERE r.library_id=$1 AND r.detached_at IS NULL ORDER BY r.absolute_path"
    ).bind(library).bind(principal.is_operator).fetch_all(&mut *conn).await.map_err(pg::Error::from)?;
    let active:Option<Uuid>=sqlx::query_scalar(
        "SELECT job_id FROM scan_jobs WHERE kind='scan' AND library_id=$1 AND state IN ('queued','retry_wait','running','cancel_requested')
         ORDER BY started_at DESC NULLS LAST,submitted_at LIMIT 1"
    ).bind(library).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
    let automatic:bool=sqlx::query_scalar(
        "SELECT enabled AND NOT (SELECT paused FROM operations_queue) AND EXISTS(
          SELECT FROM scan_workers WHERE claiming_until>now() AND reconcile_seconds>0) FROM scan_automation")
        .fetch_one(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(
        json!({"library_id":library,"items":list,"active_job":active,"automatic":automatic,
         "can_bind":principal.is_operator && configured().is_some()}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bind {
    default_group_access: Option<bool>,
    library_id: Option<Uuid>,
    name: Option<String>,
    path: String,
    pin: String,
}

async fn bind(
    State(api): State<Api>,
    request: Request,
) -> Result<(StatusCode, Json<Value>), Problem> {
    let headers = request.headers().clone();
    let input = typed_input::<Bind>(request).await?;
    let name = input.name.as_deref().map(str::trim);
    if name.is_some() == input.library_id.is_some()
        || (input.library_id.is_some() && input.default_group_access.is_some())
        || name.is_some_and(|n| {
            n.is_empty() || n.chars().count() > 256 || n.chars().any(char::is_control)
        })
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    if let Some(library) = input.library_id {
        catalog::authorized_library(&mut conn, principal.user_id, library, true).await?;
    }
    let dir = candidate(input.path).await?;
    if input.pin != dir.pin() {
        return Err(directory_changed());
    }
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let root: Option<Uuid> =
        sqlx::query_scalar("SELECT bind_scan_directory($1,$2,$3,$4,$5,$6,$7,$8)")
            .bind(principal.user_id)
            .bind(input.library_id)
            .bind(name)
            .bind(&dir.folder)
            .bind(dir.dev)
            .bind(dir.ino)
            .bind(dir.marker)
            .bind(dir.marker_root)
            .fetch_one(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    let root = root.ok_or(Problem::Domain(
        StatusCode::CONFLICT,
        "SCAN_ROOT_CONFLICT",
        "目录范围重叠、书库重名或有未完成的扫描，请刷新后重试",
    ))?;
    let library: Uuid = sqlx::query_scalar("SELECT library_id FROM library_roots WHERE root_id=$1")
        .bind(root)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    let share = name.is_some() && input.default_group_access.unwrap_or(true);
    if share {
        accounts::groups::share_new_library(&mut tx, library).await?;
    }
    let result = json!({"library_id":library,"root_id":root,"path":dir.folder,
        "created_library":name.is_some(),"default_group_access":share});
    accounts::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "scan_root_bound",
        result.clone(),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok((StatusCode::CREATED, Json(result)))
}

async fn detach(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<StatusCode, Problem> {
    let Path((library, root)) = path.map_err(|_| Problem::Invalid)?;
    let (library, root) = (uuid(&library)?, uuid(&root)?);
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    catalog::authorized_library(&mut tx, principal.user_id, library, true).await?;
    let detached: bool = sqlx::query_scalar("SELECT detach_scan_directory($1,$2,$3)")
        .bind(principal.user_id)
        .bind(library)
        .bind(root)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    if !detached {
        return Err(Problem::Domain(
            StatusCode::CONFLICT,
            "SCAN_ROOT_IN_USE",
            "目录已关联书目、正在扫描或绑定已变更",
        ));
    }
    accounts::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "scan_root_detached",
        json!({"library_id":library,"root_id":root}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accept_only_normal_relative_names() {
        for name in ["", "文学/新书", "Shelf 1/children's tales"] {
            assert!(valid_path(name));
        }
        for name in [
            "/", "/tmp", ".", "..", "a/.", "a/..", "temp//a", "a/", "a\\b", "a\0b", ".private",
            "x/\n",
        ] {
            assert!(!valid_path(name));
        }
    }
}
