use ring::hmac;
use sqlx::{PgConnection, types::Json};
use uuid::Uuid;

use super::{Api, Channel, Principal, Problem, Session, pg, playback, session_key, store};

pub(super) struct Start {
    pub item: Uuid,
    pub revision: i64,
    pub position: store::Position,
    pub direct: bool,
}

// An ABS client can repeat /play before it receives the first response.
// The random target is stable for this play only. The server key lets us
// reproduce the same ticket without storing it or exposing a database ID.
fn ticket(key: &hmac::Key, family: Uuid, target: Uuid) -> Uuid {
    let mut mac = hmac::Context::with_key(key);
    mac.update(b"audnext:abs:play-ticket:v1");
    mac.update(family.as_bytes());
    mac.update(target.as_bytes());
    let tag = mac.sign();
    uuid::Builder::from_random_bytes(tag.as_ref()[..16].try_into().unwrap()).into_uuid()
}

impl Start {
    fn mode(&self) -> &'static str {
        if self.direct { "direct" } else { "transcode" }
    }

    // lock_write serializes this lookup and creation on the user row. A
    // shared ABS device can represent multiple independent signed-in apps.
    async fn pending(
        &self,
        conn: &mut PgConnection,
        principal: &Principal,
        key: &hmac::Key,
    ) -> Result<Option<(Uuid, Uuid)>, pg::Error> {
        let row: Option<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT s.session_id,s.target_id
             FROM playback_sessions s
             JOIN abs_playback_logins a USING(session_id)
             JOIN playback_branch_progress p USING(session_id)
             WHERE s.user_id=$1 AND s.device_id=$2 AND a.family_id=$3
               AND s.item_id=$4 AND s.version_id=$5 AND s.media_channel='audiobookshelf'
               AND s.playback_mode=$6 AND s.initial_base_revision=$7 AND s.start_position=$8
               AND NOT s.closed AND s.target_id IS NOT NULL
               AND LEAST(s.active_until,s.sync_deadline_at)>statement_timestamp()
               AND p.next_sequence=1 AND p.conflict_id IS NULL AND p.branch_mode='progress'
               AND NOT (SELECT maintenance FROM site_rules)
             ORDER BY s.sync_deadline_at DESC LIMIT 1 FOR NO KEY UPDATE OF s",
        )
        .bind(principal.user_id)
        .bind(principal.device_id)
        .bind(principal.family_id)
        .bind(self.item)
        .bind(self.position.media_version_id)
        .bind(self.mode())
        .bind(self.revision)
        .bind(Json(self.position))
        .fetch_optional(conn)
        .await?;
        Ok(row.and_then(|(id, target)| {
            let token = ticket(key, principal.family_id, target);
            // A legacy ticket or one issued before key rotation cannot be
            // reproduced. A successful new start will replace it instead.
            (session_key(token) == id).then_some((token, id))
        }))
    }

    // ABS players can start a new book or resume after a sync without sending
    // /close. Retire the previous tickets in the same transaction as admission
    // so a failed start leaves the old player usable. Include suspended sessions
    // to prevent delayed syncs from reactivating them. Migrated sessions can
    // have more than one owner, and must not be closed for another login.
    async fn admit(
        &self,
        conn: &mut PgConnection,
        principal: &Principal,
        key: &hmac::Key,
    ) -> Result<Option<(Uuid, Uuid)>, pg::Error> {
        let pending = self.pending(conn, principal, key).await?;
        sqlx::query(
            "UPDATE playback_sessions s
             SET closed=true,target_id=NULL,target_position=NULL,target_job_id=NULL
             FROM abs_playback_logins a
             WHERE s.user_id=$1 AND s.device_id=$2 AND a.family_id=$3
               AND a.session_id=s.session_id AND s.media_channel='audiobookshelf'
               AND NOT s.closed AND s.sync_deadline_at>statement_timestamp()
               AND s.session_id IS DISTINCT FROM $4
               AND NOT EXISTS (SELECT FROM abs_playback_logins other
                               WHERE other.session_id=s.session_id AND other.family_id<>a.family_id)",
        )
        .bind(principal.user_id)
        .bind(principal.device_id)
        .bind(principal.family_id)
        .bind(pending.map(|(_, id)| id))
        .execute(&mut *conn)
        .await?;
        if pending.is_none() {
            pg::accounts::playback_admission(conn, principal.user_id).await?;
        }
        Ok(pending)
    }

    pub(super) async fn open(
        &self,
        api: &Api,
        conn: &mut PgConnection,
        principal: &Principal,
    ) -> Result<(Uuid, Session), Problem> {
        if let Some((token, id)) = self.admit(conn, principal, &api.invite_key).await? {
            let session = playback::load(conn, principal, id, false).await?;
            playback::active(&session)?;
            return Ok((token, session));
        }

        let target = Uuid::new_v4();
        let token = ticket(&api.invite_key, principal.family_id, target);
        let session = store::create_session(
            conn,
            principal,
            self.item,
            self.revision,
            self.position,
            store::SessionOptions {
                session_id: session_key(token),
                channel: Channel::Audiobookshelf.name(),
                target,
                mode: self.mode(),
                hls: !self.direct,
                mp4: false,
                formats: None,
            },
        )
        .await?;
        if !self.direct {
            super::super::hls::prepare(api, conn, &session, self.position.book_ms, false).await?;
        }
        Ok((token, session))
    }
}

#[cfg(test)]
mod tests;
