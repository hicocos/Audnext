//! Per-reader, per-album intro and outro lengths. Nothing here moves the cursor.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    expected_revision: i64,
    intro_seconds: i16,
    outro_seconds: i16,
}

impl Change {
    fn validate(&self) -> Result<(), Problem> {
        valid_revision(self.expected_revision)?;
        if !(0..=180).contains(&self.intro_seconds) || !(0..=180).contains(&self.outro_seconds) {
            return Err(Problem::InvalidFields);
        }
        Ok(())
    }
}

pub(super) async fn get(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, Problem> {
    let item = path_id(path)?;
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    store::playable_book(&mut conn, principal.user_id, item, false).await?;
    let (revision, intro, outro): (i64, i16, i16) = sqlx::query_as(
        "SELECT revision,intro_seconds,outro_seconds FROM user_skip_settings
         WHERE user_id=$1 AND item_id=$2",
    )
    .bind(principal.user_id)
    .bind(item)
    .fetch_optional(&mut *conn)
    .await
    .map_err(pg::Error::from)?
    .unwrap_or_default();
    Ok(Json(json!({
        "item_id":item, "revision":revision, "intro_seconds":intro, "outro_seconds":outro
    })))
}

pub(super) async fn set(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let item = path_id(path)?;
    let headers = request.headers().clone();
    let (cmd, digest) = input::<Change>(request).await?;
    cmd.validate()?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    store::playable_book(&mut tx, principal.user_id, item, true).await?;
    let receipt = Receipt::new(
        &headers,
        &principal,
        "setSkipSettings",
        item.to_string(),
        digest,
    )?;
    if let Some(value) = receipt.lookup(&mut tx).await? {
        return Ok(Json(value));
    }

    sqlx::query(
        "INSERT INTO user_skip_settings(user_id,item_id) VALUES($1,$2) ON CONFLICT DO NOTHING",
    )
    .bind(principal.user_id)
    .bind(item)
    .execute(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let updated: Option<i64> = sqlx::query_scalar(
        "UPDATE user_skip_settings SET revision=revision+1,intro_seconds=$4,outro_seconds=$5
         WHERE user_id=$1 AND item_id=$2 AND revision=$3 RETURNING revision",
    )
    .bind(principal.user_id)
    .bind(item)
    .bind(cmd.expected_revision)
    .bind(cmd.intro_seconds)
    .bind(cmd.outro_seconds)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let Some(revision) = updated else {
        let current = sqlx::query_scalar(
            "SELECT revision FROM user_skip_settings WHERE user_id=$1 AND item_id=$2",
        )
        .bind(principal.user_id)
        .bind(item)
        .fetch_one(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
        return Err(Problem::Revision(current));
    };
    let result = json!({
        "item_id":item, "revision":revision,
        "intro_seconds":cmd.intro_seconds, "outro_seconds":cmd.outro_seconds
    });
    receipt.save(&mut tx, &result).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_lengths_are_whole_seconds_with_independent_limits() {
        for (intro, outro, valid) in [
            (0, 0, true),
            (180, 180, true),
            (-1, 1, false),
            (1, 181, false),
        ] {
            assert_eq!(
                Change {
                    expected_revision: 0,
                    intro_seconds: intro,
                    outro_seconds: outro
                }
                .validate()
                .is_ok(),
                valid
            );
        }
        for body in [
            json!({"intro_seconds":10, "outro_seconds":20}),
            json!({"expected_revision":0, "intro_seconds":2.5, "outro_seconds":20}),
            json!({"expected_revision":0, "intro_seconds":1, "outro_seconds":20, "user_id":"other"}),
        ] {
            assert!(serde_json::from_value::<Change>(body).is_err());
        }
    }
}
