pub(crate) mod verification;

use chrono::{DateTime, Utc};
use ring::hmac;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{Connection, PgConnection};
use uuid::Uuid;

use super::{Error, Rules, audit, groups, identity};
use crate::pg::reader_email;
use groups::Enrollment;

// Keep every transaction and response small regardless of the total requested.
pub(crate) const PAGE: i64 = 200;

#[derive(Deserialize, PartialEq, sqlx::FromRow)]
#[serde(deny_unknown_fields)]
pub(crate) struct Issue {
    pub quantity: i64,
    #[serde(default)]
    pub note: String,
    pub group_id: Option<Uuid>,
    pub group_revision: Option<i64>,
    pub membership_days: Option<i32>,
    pub kind: String,
    #[serde(default = "one")]
    pub max_uses: i32,
    #[serde(default = "one")]
    pub per_user_limit: i32,
    pub designated_username: Option<String>,
    #[serde(skip)]
    pub target_user_id: Option<Uuid>,
    pub redeem_until: Option<DateTime<Utc>>,
}
fn one() -> i32 {
    1
}

impl Issue {
    pub fn valid(&self) -> bool {
        (1..=9_007_199_254_740_991).contains(&self.quantity)
            && (1..=10_000).contains(&self.max_uses)
            && (1..=self.max_uses).contains(&self.per_user_limit)
            && match self.kind.as_str() {
                "renewal" => self.group_id.is_none(),
                "invite" => {
                    self.per_user_limit == 1
                        && (self.designated_username.is_none()
                            || (self.quantity == 1 && self.max_uses == 1))
                }
                _ => false,
            }
            && self.designated_username.as_ref().is_none_or(|s| {
                (1..=128).contains(&s.chars().count()) && !s.chars().any(char::is_control)
            })
            && self.note.chars().count() <= 64
            && !self.note.chars().any(char::is_control)
            && self.group_id.is_some() == self.group_revision.is_some()
            && self.group_revision.is_none_or(|revision| revision > 0)
            && self
                .membership_days
                .is_none_or(|days| (1..=3650).contains(&days))
    }
}

#[derive(sqlx::FromRow)]
struct Batch {
    batch_id: Uuid,
    created_by: Uuid,
    generated: i64,
    cancelled: bool,
    // Existing batches retain their original grant when resumed after upgrade.
    library_id: Option<Uuid>,
    #[sqlx(flatten)]
    issue: Issue,
}

#[derive(Serialize)]
pub(crate) struct Progress {
    batch_id: Uuid,
    generated: i64,
    quantity: i64,
}

impl Batch {
    fn progress(&self) -> Progress {
        Progress {
            batch_id: self.batch_id,
            generated: self.generated,
            quantity: self.issue.quantity,
        }
    }
}

async fn batch(conn: &mut PgConnection, id: Uuid) -> Result<Option<Batch>, Error> {
    Ok(sqlx::query_as(
        "SELECT *,cancelled_at IS NOT NULL AS cancelled FROM invite_batches WHERE batch_id=$1",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?)
}

// The HTTP write lock serializes retries by this administrator. A UUID is a
// receipt for a request, never a secret and never sufficient to redeem a code.
pub(crate) async fn issue(
    conn: &mut PgConnection,
    actor: Uuid,
    id: Uuid,
    mut input: Issue,
    key: &hmac::Key,
) -> Result<Progress, Error> {
    if input.kind == "invite" {
        if input.group_id.is_none() {
            input.group_id = Some(groups::default_group(conn).await?);
        }
    } else if let Some(name) = input.designated_username.take() {
        let account = identity::account(conn, &name)
            .await?
            .filter(|a| a.active && !a.is_operator)
            .ok_or(Error::Missing)?;
        input.target_user_id = Some(account.user_id);
    }
    if let Some(previous) = batch(conn, id).await? {
        return if previous.created_by == actor && previous.issue == input && !previous.cancelled {
            Ok(previous.progress())
        } else {
            Err(Error::Reused)
        };
    }
    if let Some(group) = input.group_id {
        groups::require_reader_group(
            conn,
            group,
            Enrollment::Invitation {
                revision: input.group_revision,
            },
        )
        .await?;
    }
    if let Some(target) = input.target_user_id {
        let renewable: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM users WHERE user_id=$1 AND NOT is_operator
                AND disabled_at IS NULL AND erased_at IS NULL
                AND membership_expires_at+interval '168 hours'>clock_timestamp())",
        )
        .bind(target)
        .fetch_one(&mut *conn)
        .await?;
        if !renewable {
            return Err(Error::Missing);
        }
    }
    if input.redeem_until.is_some_and(|t| t <= Utc::now()) {
        return Err(Error::Conflict);
    }
    let inserted = sqlx::query(
        "INSERT INTO invite_batches(batch_id,created_by,note,quantity,group_id,group_revision,membership_days,
          kind,max_uses,per_user_limit,designated_username,target_user_id,redeem_until)
         VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) ON CONFLICT DO NOTHING"
    ).bind(id).bind(actor).bind(&input.note).bind(input.quantity)
        .bind(input.group_id).bind(input.group_revision).bind(input.membership_days)
        .bind(&input.kind).bind(input.max_uses).bind(input.per_user_limit)
        .bind(&input.designated_username).bind(input.target_user_id).bind(input.redeem_until)
        .execute(&mut *conn).await?;
    if inserted.rows_affected() != 1 {
        return Err(Error::Reused);
    }
    append(
        conn,
        Batch {
            batch_id: id,
            created_by: actor,
            generated: 0,
            cancelled: false,
            library_id: None,
            issue: input,
        },
        key,
    )
    .await
}

pub(crate) async fn resume(
    conn: &mut PgConnection,
    actor: Uuid,
    id: Uuid,
    offset: i64,
    key: &hmac::Key,
) -> Result<Progress, Error> {
    let current = batch(conn, id).await?.ok_or(Error::Missing)?;
    if current.created_by != actor {
        return Err(Error::Forbidden);
    }
    if current.cancelled || offset > current.generated {
        return Err(Error::Conflict);
    }
    if offset < current.generated || current.generated == current.issue.quantity {
        return Ok(current.progress());
    }
    // Same lock order as group edits. A change to rights also cancels
    // incomplete batches, even when every previously issued code was used.
    if let Some(group) = current.issue.group_id {
        groups::require_reader_group(conn, group, Enrollment::Invitation { revision: None })
            .await?;
    }
    append(conn, current, key).await
}

async fn append(
    conn: &mut PgConnection,
    mut batch: Batch,
    key: &hmac::Key,
) -> Result<Progress, Error> {
    let input = &batch.issue;
    if input.redeem_until.is_some_and(|t| t <= Utc::now()) {
        return Err(Error::Conflict);
    }
    let count = PAGE.min(input.quantity - batch.generated);
    let first = batch.generated + 1;
    batch.generated = sqlx::query_scalar(
        "UPDATE invite_batches SET generated=generated+$2
         WHERE batch_id=$1 AND generated=$3 AND cancelled_at IS NULL RETURNING generated",
    )
    .bind(batch.batch_id)
    .bind(count)
    .bind(batch.generated)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(Error::Conflict)?;
    let ids: Vec<_> = (0..count).map(|_| Uuid::new_v4()).collect();
    let renewal = input.kind == "renewal";
    let digests: Vec<Vec<u8>> = ids
        .iter()
        .map(|&id| {
            if renewal {
                identity::renewal_digest(&identity::renewal_code(key, id))
                    .map(|d| d.to_vec())
                    .ok_or(Error::Schema)
            } else {
                Ok(identity::digest(&identity::invitation_code(key, id)).to_vec())
            }
        })
        .collect::<Result<_, _>>()?;
    if renewal {
        sqlx::query(
            "INSERT INTO renewal_codes(voucher_id,token_hash,created_by,batch_id,position,days,max_uses,expires_at)
             SELECT id,digest,$3,$4,$5::bigint+(ordinal-1),$6,$7,$8
             FROM unnest($1::uuid[],$2::bytea[]) WITH ORDINALITY AS code(id,digest,ordinal)"
        ).bind(&ids).bind(&digests).bind(batch.created_by).bind(batch.batch_id).bind(first)
            .bind(input.membership_days).bind(input.max_uses).bind(input.redeem_until).execute(&mut *conn).await?;
    } else {
        sqlx::query(
            "INSERT INTO invitations (invite_id,token_hash,created_by,batch_id,position,library_id,group_id,membership_days,can_download,max_uses,legacy_until)
             SELECT id,digest,$3,$4,$5::bigint+(ordinal-1),$6,$7,$8,false,$9,$10
             FROM unnest($1::uuid[],$2::bytea[]) WITH ORDINALITY AS code(id,digest,ordinal)"
        ).bind(&ids).bind(&digests).bind(batch.created_by).bind(batch.batch_id).bind(first)
            .bind(batch.library_id).bind(input.group_id).bind(input.membership_days).bind(input.max_uses)
            .bind(input.redeem_until).execute(&mut *conn).await?;
    }
    audit(conn,None,Some(batch.created_by),if renewal{"renewal_codes_created"}else{"invite_created"},json!({
        "batch_id":batch.batch_id,"quantity":count,"first":first,"code_ids":ids,
        "library_id":batch.library_id,"group_id":input.group_id,"membership_days":input.membership_days,
        "max_uses":input.max_uses,"per_user_limit":input.per_user_limit,"redeem_until":input.redeem_until
    })).await?;
    if let Some(group) = input.group_id {
        groups::touch(conn, group).await?;
    }
    Ok(batch.progress())
}

#[cfg_attr(test, derive(Debug))]
pub(crate) enum JoinError {
    Closed,
    Required,
    Invalid,
    Revoked,
    Used,
    Designated,
    NameTaken,
    EmailRequired,
    EmailInvalid,
    EmailDisabled,
    Store(Error),
}

impl From<Error> for JoinError {
    fn from(error: Error) -> Self {
        Self::Store(error)
    }
}
impl From<sqlx::Error> for JoinError {
    fn from(error: sqlx::Error) -> Self {
        Self::Store(error.into())
    }
}

fn registration(site: &Rules, invited: bool) -> Result<(), JoinError> {
    if site.maintenance {
        return Err(Error::Maintenance.into());
    }
    match site.registration.as_str() {
        "closed" => Err(JoinError::Closed),
        "invite" if !invited => Err(JoinError::Required),
        _ => Ok(()),
    }
}

#[derive(sqlx::FromRow)]
struct Grant {
    batch_id: Uuid,
    invite_id: Uuid,
    status: String,
    library_id: Option<Uuid>,
    group_id: Option<Uuid>,
    membership_days: Option<i32>,
}

async fn grant(conn: &mut PgConnection, digest: &[u8]) -> Result<Grant, JoinError> {
    let entry: Grant = sqlx::query_as(
        "SELECT batch_id,invite_id,status,library_id,group_id,membership_days
         FROM invite_state WHERE token_hash=$1",
    )
    .bind(digest)
    .fetch_optional(conn)
    .await?
    .ok_or(JoinError::Invalid)?;
    match entry.status.as_str() {
        "active" => Ok(entry),
        "used" => Err(JoinError::Used),
        _ => Err(JoinError::Revoked),
    }
}

pub(crate) async fn validate(conn: &mut PgConnection, digest: &[u8]) -> Result<(), JoinError> {
    preview(conn, digest).await.map(|_| ())
}

pub(crate) async fn preview(
    conn: &mut PgConnection,
    digest: &[u8],
) -> Result<Option<i32>, JoinError> {
    let site = super::rules(conn).await?;
    registration(&site, true)?;
    Ok(grant(conn, digest).await?.membership_days)
}

async fn redeem(
    conn: &mut PgConnection,
    digest: &[u8],
    username: &str,
) -> Result<Grant, JoinError> {
    let entry = grant(conn, digest).await?;
    let allowed: bool = sqlx::query_scalar(
        "SELECT designated_username IS NULL OR designated_username COLLATE library_name_order=$2
           FROM invite_batches WHERE batch_id=$1 AND kind='invite'",
    )
    .bind(entry.batch_id)
    .bind(username)
    .fetch_one(&mut *conn)
    .await?;
    if !allowed {
        return Err(JoinError::Designated);
    }
    if let Some(group) = entry.group_id {
        groups::require_reader_group(conn, group, Enrollment::Invitation { revision: None })
            .await
            .map_err(|err| match err {
                Error::Forbidden | Error::Missing => JoinError::Revoked,
                other => other.into(),
            })?;
    }
    let result = sqlx::query(
        "UPDATE invitations SET uses=uses+1, revision=revision+1 WHERE invite_id=$1 AND uses<max_uses
           AND disabled_at IS NULL AND revoked_at IS NULL AND (legacy_until IS NULL OR legacy_until>clock_timestamp())",
    )
    .bind(entry.invite_id)
    .execute(&mut *conn)
    .await?;
    if result.rows_affected() == 0 {
        // A concurrent revoke or redemption finished while the update waited.
        grant(conn, digest).await?;
        return Err(JoinError::Revoked);
    }
    Ok(entry)
}

pub(crate) async fn join(
    conn: &mut PgConnection,
    username: &str,
    hash: &str,
    invite: Option<&[u8]>,
    email: verification::Email<'_>,
    telegram: Option<crate::pg::telegram::Proof>,
) -> Result<Uuid, JoinError> {
    let mut tx = conn.begin().await?;
    let pending =
        crate::pg::telegram::registration(&mut tx, telegram, Some(username), true).await?;
    let invite = match pending.as_ref() {
        Some(draft) => draft.invitation(invite)?,
        None => invite,
    };
    let site: Rules = sqlx::query_as("SELECT * FROM site_rules FOR SHARE")
        .fetch_one(&mut *tx)
        .await?;
    registration(&site, invite.is_some())?;
    let policy = reader_email::Policy::lock(&mut tx).await?;
    if let Some(address) = email.address {
        policy.email_filter.check(address)?;
    }
    let verified = policy.registration_email_required;
    if verified && !verification::verify(&mut tx, &email).await? {
        tx.commit().await?;
        return Err(JoinError::EmailInvalid);
    }
    if !verified && email.code.is_some() {
        return Err(JoinError::EmailDisabled);
    }
    let (invite_id, batch_id, library, group, membership_days) = if let Some(code) = invite {
        let grant = redeem(&mut tx, code, username).await?;
        (
            Some(grant.invite_id),
            Some(grant.batch_id),
            grant.library_id,
            grant.group_id,
            grant.membership_days,
        )
    } else {
        groups::require_reader_group(
            &mut tx,
            site.default_group_id,
            Enrollment::RegistrationDefault,
        )
        .await?;
        (None, None, None, Some(site.default_group_id), None)
    };
    let user = identity::create_user(&mut tx, username, hash, false)
        .await
        .map_err(|error| {
            if matches!(error, Error::Conflict) {
                JoinError::NameTaken
            } else {
                error.into()
            }
        })?;
    if let Some(library) = library {
        sqlx::query("INSERT INTO library_grants(user_id,library_id,can_read) VALUES($1,$2,true)")
            .bind(user)
            .bind(library)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(group) = group {
        sqlx::query("INSERT INTO access_group_members(group_id,user_id) VALUES($1,$2)")
            .bind(group)
            .bind(user)
            .execute(&mut *tx)
            .await?;
        groups::touch(&mut tx, group).await?;
        groups::refresh(&mut tx, &[user]).await?;
    }
    audit(
        &mut tx,
        Some(user),
        Some(user),
        "account_joined",
        json!({"invite_id": invite_id, "batch_id": batch_id, "membership_days": membership_days, "library_id": library, "group_id":group, "rules_version": site.version}),
    )
    .await?;
    if let Some(days) = membership_days {
        sqlx::query(
            "UPDATE users SET membership_expires_at=clock_timestamp()+make_interval(days=>$2)
             WHERE user_id=$1",
        )
        .bind(user)
        .bind(days)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(address) = email.address {
        reader_email::register(&mut tx, user, address, verified).await?;
    }
    if let Some(draft) = pending {
        crate::pg::telegram::finish(&mut tx, &draft, user, true).await?;
    }
    if let Some(invite) = invite_id {
        reward_referral(&mut tx, invite, user).await?;
    }
    tx.commit().await?;
    Ok(user)
}

// Only the successful, single-use registration transaction can settle its
// referral. Never turn a missing/ineligible inviter into a failed registration.
async fn reward_referral(conn: &mut PgConnection, invite: Uuid, reader: Uuid) -> Result<(), Error> {
    use super::membership::{self, ApplyError, Change, Operation};
    let row: Option<(Uuid, i32)> = sqlx::query_as(
        "SELECT r.referrer,r.reward FROM telegram_referrals r JOIN users u ON u.user_id=r.referrer
         WHERE r.invite_id=$1 AND r.referrer<>$2 AND r.reward>0 AND NOT u.is_operator
          AND u.disabled_at IS NULL AND u.erased_at IS NULL AND telegram_access_allowed(u.user_id)
          AND (u.membership_expires_at IS NULL OR u.membership_expires_at>clock_timestamp())
          AND EXISTS (SELECT FROM telegram_registrations b WHERE b.user_id=$2)",
    )
    .bind(invite)
    .bind(reader)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((user, reward)) = row else {
        return Ok(());
    };
    let op = Operation {
        user,
        actor: user,
        key: invite,
        request_id: None,
        change: Change::Adjust {
            delta: i64::from(reward),
            reason: "好友邀请注册奖励".into(),
        },
    };
    match membership::apply(conn, op, None).await {
        Ok(_) => {
            sqlx::query(
                "INSERT INTO telegram_outbox(flow_id,kind,referral_id)
                 SELECT b.flow_id,'referral',$2 FROM telegram_registrations b JOIN telegram_settings t USING(bot_id)
                 WHERE t.running AND b.user_id=$1 ON CONFLICT DO NOTHING"
            ).bind(user).bind(invite).execute(conn).await?;
            Ok(())
        }
        Err(
            ApplyError::Disabled | ApplyError::BalanceLimit | ApplyError::Store(Error::Conflict),
        ) => Ok(()),
        Err(ApplyError::Store(err)) => Err(err),
        Err(_) => Err(Error::Schema),
    }
}

#[cfg(test)]
mod tests;
