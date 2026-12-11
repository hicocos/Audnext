use super::*;
use crate::pg::plugins::{self, AUDIOBOOKSHELF, Plugin};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/plugins", get(list))
        .route("/api/v1/admin/plugins/audiobookshelf", put(update))
}

async fn list(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    Ok(Json(json!({"items": plugins::list(&mut conn).await?})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    enabled: bool,
}

async fn update(State(api): State<Api>, request: Request) -> Result<Json<Plugin>, Problem> {
    let headers = request.headers().clone();
    let (input, _) = typed_input::<Update>(request).await?;
    let (mut conn, principal) = admin(&api, &headers, true).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, &headers, &principal).await?;
    let plugin = plugins::set_enabled(&mut tx, AUDIOBOOKSHELF, input.enabled).await?;
    store::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "plugin_changed",
        json!({"plugin": AUDIOBOOKSHELF, "enabled": input.enabled}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(plugin))
}
