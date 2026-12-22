//! The operator switch only offers a subscription. Spend at most the specific
//! price approved by the reader, after expiry, through the shared ledger.
use super::*;
use pg::accounts::{
    self,
    membership::{self, ApplyError, Change, Operation},
};

impl Poll<'_> {
    pub(super) async fn renew_due(&self, state: &mut State) -> Result<bool, Error> {
        let mut conn = self.runtime.pg().acquire().await?;
        let next:Option<(Uuid,Uuid,i64)>=sqlx::query_as(
            "SELECT b.flow_id,b.user_id,b.chat_id FROM telegram_registrations b JOIN users u USING(user_id)
             JOIN site_rules s ON s.singleton
             WHERE b.bot_id=$1 AND b.auto_renew_limit IS NOT NULL AND b.community_frozen_at IS NULL AND b.community_grace_until IS NULL
               AND (b.auto_renew_after IS NULL OR b.auto_renew_after<=now())
               AND u.erased_at IS NULL AND u.disabled_at IS NULL AND NOT u.is_operator
               AND u.membership_expires_at<=now() AND u.membership_expires_at+interval '168 hours'>now()
               AND s.points_enabled AND NOT s.maintenance ORDER BY u.membership_expires_at LIMIT 1"
        ).bind(self.binding.bot).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
        let Some((flow, user, chat)) = next else {
            return Ok(false);
        };
        drop(conn);
        if !self.check_delivery(state, chat, flow).await? {
            return Ok(false);
        }
        let mut conn = self.runtime.pg().acquire().await?;
        let mut tx = conn.begin().await.map_err(pg::Error::from)?;
        let active:bool=sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM telegram_settings WHERE singleton AND running AND revision=$1
               AND poller=$2 AND lease_until>now() FOR SHARE)"
        ).bind(self.settings.revision).bind(self.id).fetch_one(&mut *tx).await.map_err(pg::Error::from)?;
        if !active {
            return Err(pg::Error::Conflict.into());
        }
        renew_one(&mut tx, user, flow).await?;
        tx.commit().await.map_err(pg::Error::from)?;
        Ok(true)
    }
}

pub(in crate::http::telegram) async fn renew_one(
    conn: &mut PgConnection,
    user: Uuid,
    flow: Uuid,
) -> Result<(), pg::Error> {
    accounts::lock_user(conn, user).await?;
    let policy = membership::locked_policy(conn).await?;
    if !policy.enabled || accounts::rules(conn).await?.maintenance {
        return Ok(());
    }
    let limit:Option<i64>=sqlx::query_scalar(
        "UPDATE telegram_registrations b SET auto_renew_after=now()+interval '1 hour' FROM users u
         WHERE b.user_id=u.user_id AND b.user_id=$1 AND b.flow_id=$2 AND b.auto_renew_limit IS NOT NULL
           AND (b.auto_renew_after IS NULL OR b.auto_renew_after<=now()) AND b.community_frozen_at IS NULL AND b.community_grace_until IS NULL
           AND u.erased_at IS NULL AND u.disabled_at IS NULL AND NOT u.is_operator
           AND u.membership_expires_at<=now() AND u.membership_expires_at+interval '168 hours'>now()
         RETURNING b.auto_renew_limit"
    ).bind(user).bind(flow).fetch_optional(&mut *conn).await?;
    let Some(limit) = limit else { return Ok(()) };
    let key = Uuid::new_v4();
    let op = Operation {
        user,
        actor: user,
        key,
        request_id: None,
        change: Change::Renew {
            days: 30,
            max_points: limit,
        },
    };
    match membership::apply(conn, op, None).await {
        Ok(receipt) => {
            sqlx::query(
                "INSERT INTO telegram_outbox(flow_id,kind,renewed_until) VALUES($1,'renewed',$2)",
            )
            .bind(flow)
            .bind(receipt.membership_expires_at)
            .execute(&mut *conn)
            .await?;
            accounts::audit(
                conn,
                Some(user),
                Some(user),
                "telegram_auto_renewed",
                json!({"idempotency_key":key,"points":policy.price(30)}),
            )
            .await?;
        }
        Err(
            ApplyError::Insufficient
            | ApplyError::PriceChanged
            | ApplyError::Disabled
            | ApplyError::Store(pg::Error::Credentials),
        ) => (),
        Err(ApplyError::Store(err)) => return Err(err),
        Err(_) => return Err(pg::Error::Schema),
    }
    Ok(())
}
