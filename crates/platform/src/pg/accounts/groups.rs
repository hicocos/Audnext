use super::super::Error;
use super::audit;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rights {
    pub library_id: Uuid,
    pub read: bool,
    pub play: bool,
    pub download: bool,
    pub edit: bool,
    pub manage: bool,
    pub publish: bool,
}

impl Rights {
    pub fn valid(&self) -> bool {
        (self.read || !(self.play || self.download))
            && (self.read || self.edit || self.manage || self.publish)
    }
}

pub(crate) async fn list(conn: &mut PgConnection, id: Option<Uuid>) -> Result<Vec<Value>, Error> {
    Ok(sqlx::query_scalar(
        "SELECT jsonb_build_object('group_id',g.group_id,'is_default',g.is_default,'name',g.name,'description',g.description,
             'revision',g.revision,'updated_at',g.updated_at,
             'registration_default',g.group_id=(SELECT default_group_id FROM site_rules),
             'limits',(SELECT to_jsonb(q)-'group_id' FROM access_group_limits q WHERE q.group_id=g.group_id),
             'member_count',(SELECT count(*) FROM access_group_members m WHERE m.group_id=g.group_id),
             'pending_invites',(SELECT count(*) FROM invitations i WHERE i.group_id=g.group_id
                AND i.revoked_at IS NULL AND i.uses<i.max_uses
                AND (i.legacy_until IS NULL OR i.legacy_until>statement_timestamp())),
             'grants',(SELECT COALESCE(jsonb_agg(jsonb_build_object(
                'library_id',r.library_id,'library_name',l.name,'read',r.can_read,'play',r.can_play,
                'edit',r.can_edit,'manage',r.can_manage,'publish',r.can_publish,'download',r.can_download)
                ORDER BY l.name,l.library_id),'[]') FROM access_group_rights r JOIN libraries l USING(library_id)
                WHERE r.group_id=g.group_id))
         FROM access_groups g WHERE retired_at IS NULL AND ($1::uuid IS NULL OR g.group_id=$1)
         ORDER BY g.is_default DESC,g.name,g.group_id"
    ).bind(id).fetch_all(conn).await?)
}

pub(crate) async fn group(conn: &mut PgConnection, id: Uuid) -> Result<Value, Error> {
    list(conn, Some(id)).await?.pop().ok_or(Error::Missing)
}

pub(crate) async fn default_group(conn: &mut PgConnection) -> Result<Uuid, Error> {
    Ok(
        sqlx::query_scalar("SELECT group_id FROM access_groups WHERE is_default")
            .fetch_one(conn)
            .await?,
    )
}

/// Only called when creating a library. Binding a directory to an existing
/// library must never change who can listen to it.
pub(crate) async fn share_new_library(conn: &mut PgConnection, library: Uuid) -> Result<(), Error> {
    let id = default_group(conn).await?;
    lock(conn, id, None).await?;
    sqlx::query(
        "INSERT INTO access_group_rights(group_id,library_id,can_read,can_play,can_download,can_edit,can_manage,can_publish)
         VALUES($1,$2,true,true,false,false,false,false)",
    )
    .bind(id)
    .bind(library)
    .execute(&mut *conn)
    .await?;
    touch(conn, id).await?;
    let ids = lock_members(conn, id).await?;
    refresh(conn, &ids).await
}

/// An operator can explicitly invite readers into a limits-only group or
/// a downloader group. Never grant library administration by invitation.
/// Public registration and automatic referrals use the stricter default.
pub(crate) enum Enrollment {
    Invitation { revision: Option<i64> },
    RegistrationDefault,
}

pub(crate) async fn require_reader_group(
    conn: &mut PgConnection,
    id: Uuid,
    enrollment: Enrollment,
) -> Result<(), Error> {
    let (revision, invitation) = match enrollment {
        Enrollment::Invitation { revision } => (revision, true),
        Enrollment::RegistrationDefault => (None, false),
    };
    // Check rights in a fresh statement after waiting on a concurrent editor.
    lock(conn, id, revision).await?;
    let eligible: bool = sqlx::query_scalar(
        "SELECT COALESCE(
            (SELECT bool_and(can_read AND NOT (can_manage OR can_edit OR can_publish)
                              AND ($2 OR NOT can_download))
             FROM access_group_rights WHERE group_id=$1), is_default OR $2)
         FROM access_groups WHERE group_id=$1",
    )
    .bind(id)
    .bind(invitation)
    .fetch_one(conn)
    .await?;
    if !eligible {
        return Err(Error::Forbidden);
    }
    Ok(())
}

pub(crate) async fn refresh(conn: &mut PgConnection, ids: &[Uuid]) -> Result<(), Error> {
    if !ids.is_empty() {
        sqlx::query("SELECT apply_access_groups($1)")
            .bind(ids)
            .execute(conn)
            .await?;
    }
    Ok(())
}

pub(crate) async fn touch(conn: &mut PgConnection, id: Uuid) -> Result<(), Error> {
    sqlx::query("UPDATE access_groups SET revision=revision+1,updated_at=clock_timestamp() WHERE group_id=$1")
        .bind(id).execute(conn).await?;
    Ok(())
}

async fn lock(conn: &mut PgConnection, id: Uuid, expected: Option<i64>) -> Result<(), Error> {
    let current:i64=sqlx::query_scalar(
        "SELECT revision FROM access_groups WHERE group_id=$1 AND retired_at IS NULL FOR NO KEY UPDATE"
    ).bind(id).fetch_optional(conn).await?.ok_or(Error::Missing)?;
    if expected.is_some_and(|rev| rev != current) {
        return Err(Error::Revision(current));
    }
    Ok(())
}

async fn lock_members(conn: &mut PgConnection, id: Uuid) -> Result<Vec<Uuid>, Error> {
    Ok(sqlx::query_scalar(
        "SELECT u.user_id FROM users u JOIN access_group_members m USING(user_id)
         WHERE m.group_id=$1 ORDER BY u.user_id FOR NO KEY UPDATE OF u",
    )
    .bind(id)
    .fetch_all(conn)
    .await?)
}

async fn revoke_pending(conn: &mut PgConnection, id: Uuid) -> Result<u64, Error> {
    sqlx::query(
        "UPDATE invite_batches SET cancelled_at=clock_timestamp()
        WHERE group_id=$1 AND generated<quantity AND cancelled_at IS NULL",
    )
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(sqlx::query(
        "UPDATE invitations SET revoked_at=clock_timestamp()
         WHERE group_id=$1 AND revoked_at IS NULL AND uses<max_uses AND (legacy_until IS NULL OR legacy_until>clock_timestamp())"
    ).bind(id).execute(conn).await?.rows_affected())
}

fn name_conflict(error: sqlx::Error) -> Error {
    if error
        .as_database_error()
        .is_some_and(|db| db.is_unique_violation())
    {
        Error::Conflict
    } else {
        error.into()
    }
}

pub(crate) async fn save(
    conn: &mut PgConnection,
    actor: Uuid,
    previous: Option<(Uuid, i64)>,
    name: &str,
    description: &str,
    rights: &[Rights],
    limits: Option<Limits>,
) -> Result<Value, Error> {
    let libraries = rights.iter().map(|g| g.library_id).collect::<Vec<_>>();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM libraries WHERE library_id=ANY($1)")
        .bind(&libraries)
        .fetch_one(&mut *conn)
        .await?;
    if count != libraries.len() as i64 {
        return Err(Error::Missing);
    }
    let (id, old) = if let Some((id, revision)) = previous {
        lock(conn, id, Some(revision)).await?;
        let old = group(conn, id).await?;
        if old["registration_default"] == true && old["is_default"] != true && rights.is_empty() {
            return Err(Error::Forbidden);
        }
        if (old["is_default"] == true || old["registration_default"] == true)
            && rights
                .iter()
                .any(|r| !r.read || r.download || r.manage || r.edit || r.publish)
        {
            return Err(Error::Forbidden);
        }
        // Existing browse-only grants may be retained by older installations.
        // New built-in group assignments always include listening.
        if old["is_default"] == true
            && rights.iter().any(|right| {
                !right.play
                    && !old["grants"].as_array().is_some_and(|grants| {
                        grants.iter().any(|grant| {
                            grant["library_id"] == json!(right.library_id) && grant["play"] == false
                        })
                    })
            })
        {
            return Err(Error::Forbidden);
        }
        sqlx::query("UPDATE access_groups SET name=$2,description=$3,revision=revision+1,updated_at=clock_timestamp()
        WHERE group_id=$1").bind(id).bind(name).bind(description).execute(&mut *conn).await.map_err(name_conflict)?;
        (id, Some(old))
    } else {
        let id = sqlx::query_scalar(
            "INSERT INTO access_groups(name,description) VALUES ($1,$2) RETURNING group_id",
        )
        .bind(name)
        .bind(description)
        .fetch_one(&mut *conn)
        .await
        .map_err(name_conflict)?;
        (id, None)
    };
    sqlx::query("DELETE FROM access_group_rights WHERE group_id=$1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO access_group_rights(group_id,library_id,can_read,can_play,can_download,can_edit,can_manage,can_publish)
         SELECT $1,library_id,\"read\",play,download,edit,manage,publish
         FROM jsonb_to_recordset($2::jsonb) AS r(library_id uuid,\"read\" bool,play bool,download bool,edit bool,manage bool,publish bool)"
    ).bind(id).bind(json!(rights)).execute(&mut *conn).await?;
    // Keep limits and grants in the caller's transaction. A stale limits
    // revision must leave the old grants, invitations and members intact.
    if let Some(limits) = limits {
        change_limits(conn, actor, id, &limits).await?;
    }
    let mut result = group(conn, id).await?;
    let mut revoked = 0;
    if old
        .as_ref()
        .is_some_and(|before| before["grants"] != result["grants"])
    {
        // A code must never grant a different set of libraries on redemption.
        revoked = revoke_pending(conn, id).await?;
        result["pending_invites"] = json!(0);
        let ids = lock_members(conn, id).await?;
        refresh(conn, &ids).await?;
    }
    audit(
        conn,
        None,
        Some(actor),
        if previous.is_some() {
            "access_group_updated"
        } else {
            "access_group_created"
        },
        json!({"group_id":id,"name":name,"rights":rights,"revoked_invites":revoked,
        "previous":old.map(|o|o["grants"].clone()),"members":result["member_count"]}),
    )
    .await?;
    Ok(result)
}

pub(crate) async fn retire(
    conn: &mut PgConnection,
    actor: Uuid,
    id: Uuid,
    revision: i64,
) -> Result<(), Error> {
    lock(conn, id, Some(revision)).await?;
    if sqlx::query_scalar::<_, bool>(
        "SELECT g.is_default OR g.group_id=s.default_group_id FROM access_groups g CROSS JOIN site_rules s WHERE g.group_id=$1"
    ).bind(id).fetch_one(&mut *conn).await? {
        return Err(Error::Forbidden);
    }
    let ids = lock_members(conn, id).await?;
    let revoked = revoke_pending(conn, id).await?;
    sqlx::query("DELETE FROM access_group_members WHERE group_id=$1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM access_group_rights WHERE group_id=$1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    let name:String=sqlx::query_scalar(
        "UPDATE access_groups SET retired_at=clock_timestamp(),updated_at=clock_timestamp(),revision=revision+1 WHERE group_id=$1 RETURNING name"
    ).bind(id).fetch_one(&mut *conn).await?;
    refresh(conn, &ids).await?;
    audit(
        conn,
        None,
        Some(actor),
        "access_group_deleted",
        json!({"group_id":id,"name":name,"members":ids.len(),"revoked_invites":revoked}),
    )
    .await
}

#[derive(Deserialize, Serialize, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub(crate) struct Limits {
    pub revision: i64,
    pub device_limit: i32,
    pub playback_limit: i32,
    pub download_limit: i32,
    pub download_seconds: i32,
    pub scan_queue: i32,
    pub transcode_queue: i32,
    pub sync_batch: i32,
    pub admin_batch: i32,
}

impl Limits {
    pub fn valid(&self) -> bool {
        self.revision > 0
            && (1..=100).contains(&self.device_limit)
            && (1..=100).contains(&self.playback_limit)
            && (1..=20).contains(&self.download_limit)
            && (10..=1800).contains(&self.download_seconds)
            && (1..=1000).contains(&self.scan_queue)
            && (1..=1000).contains(&self.transcode_queue)
            && (1..=100).contains(&self.sync_batch)
            && (1..=50).contains(&self.admin_batch)
    }
}

pub(crate) async fn change_limits(
    conn: &mut PgConnection,
    actor: Uuid,
    id: Uuid,
    input: &Limits,
) -> Result<Limits, Error> {
    lock(conn, id, None).await?;
    let old: Limits =
        sqlx::query_as("SELECT * FROM access_group_limits WHERE group_id=$1 FOR UPDATE")
            .bind(id)
            .fetch_one(&mut *conn)
            .await?;
    if old.revision != input.revision {
        return Err(Error::Revision(old.revision));
    }
    let saved: Limits = sqlx::query_as(
        "UPDATE access_group_limits SET revision=revision+1,device_limit=$2,playback_limit=$3,
         download_limit=$4,download_seconds=$5,scan_queue=$6,transcode_queue=$7,sync_batch=$8,
         admin_batch=$9 WHERE group_id=$1 RETURNING *",
    )
    .bind(id)
    .bind(input.device_limit)
    .bind(input.playback_limit)
    .bind(input.download_limit)
    .bind(input.download_seconds)
    .bind(input.scan_queue)
    .bind(input.transcode_queue)
    .bind(input.sync_batch)
    .bind(input.admin_batch)
    .fetch_one(&mut *conn)
    .await?;
    audit(
        conn,
        None,
        Some(actor),
        "access_group_limits_updated",
        json!({"group_id":id, "before":old, "after":saved}),
    )
    .await?;
    Ok(saved)
}

pub(crate) async fn membership(
    conn: &mut PgConnection,
    actor: Uuid,
    id: Uuid,
    revision: i64,
    add: &[Uuid],
    remove: &[Uuid],
) -> Result<Value, Error> {
    lock(conn, id, Some(revision)).await?;
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id FROM users WHERE (user_id=ANY($1) OR user_id=ANY($2)) AND erased_at IS NULL
          AND NOT is_operator ORDER BY user_id FOR NO KEY UPDATE",
    )
    .bind(add)
    .bind(remove)
    .fetch_all(&mut *conn)
    .await?;
    if ids.len() != add.len() + remove.len() {
        return Err(Error::Conflict);
    }
    let removed: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM access_group_members WHERE group_id=$1 AND user_id=ANY($2) RETURNING user_id",
    )
    .bind(id)
    .bind(remove)
    .fetch_all(&mut *conn)
    .await?;
    let added:Vec<Uuid>=sqlx::query_scalar(
        "INSERT INTO access_group_members(group_id,user_id) SELECT $1,unnest($2::uuid[]) ON CONFLICT DO NOTHING RETURNING user_id"
    ).bind(id).bind(add).fetch_all(&mut *conn).await?;
    if !removed.is_empty() || !added.is_empty() {
        touch(conn, id).await?;
        refresh(conn, &ids).await?;
        let updated = group(conn, id).await?;
        audit(
            conn,
            None,
            Some(actor),
            "access_members_changed",
            json!({"group_id":id,"name":updated["name"],"added":added,"removed":removed}),
        )
        .await?;
        return Ok(updated);
    }
    group(conn, id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_validate_all_eight_fields_and_their_own_revision() {
        let fields = [
            ("device_limit", 1, 100),
            ("playback_limit", 1, 100),
            ("download_limit", 1, 20),
            ("download_seconds", 10, 1800),
            ("scan_queue", 1, 1000),
            ("transcode_queue", 1, 1000),
            ("sync_batch", 1, 100),
            ("admin_batch", 1, 50),
        ];
        let mut input = json!({"revision": 1});
        for (field, min, _) in fields {
            input[field] = json!(min);
        }
        let valid = |v: &Value| serde_json::from_value::<Limits>(v.clone()).unwrap().valid();
        assert!(valid(&input));
        for (field, min, max) in fields {
            input[field] = json!(min - 1);
            assert!(!valid(&input), "{field}");
            input[field] = json!(max + 1);
            assert!(!valid(&input), "{field}");
            input[field] = json!(max);
            assert!(valid(&input), "{field}");
        }
        input["revision"] = json!(0);
        assert!(!valid(&input));
    }

    #[test]
    fn read_required_for_media() {
        let mut r = Rights {
            library_id: Uuid::nil(),
            read: false,
            play: false,
            download: false,
            edit: false,
            manage: false,
            publish: false,
        };
        assert!(!r.valid());
        r.manage = true;
        assert!(r.valid());
        r.download = true;
        assert!(!r.valid());
        r.read = true;
        assert!(r.valid());
        r.read = false;
        r.play = true;
        r.download = false;
        assert!(!r.valid());
    }
}
