use super::*;
use crate::mail_templates::{self as templates, Template};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/admin/mail-templates", get(list))
        .route(
            "/api/v1/admin/mail-templates/{kind}",
            put(update).delete(reset),
        )
}

async fn list(State(api): State<Api>, headers: HeaderMap) -> Result<Json<Value>, Problem> {
    let (mut conn, _) = admin(&api, &headers, false).await?;
    let saved: Vec<(String, String, String)> =
        sqlx::query_as("SELECT kind, subject, body FROM mail_templates")
            .fetch_all(&mut *conn)
            .await
            .map_err(pg::Error::from)?;
    let items: Vec<_> = templates::TEMPLATES
        .iter()
        .map(|t| {
            let custom = saved
                .iter()
                .find(|(kind, _, _)| kind == t.kind)
                .map(|(_, subject, body)| (subject.as_str(), body.as_str()));
            t.item(custom)
        })
        .collect();
    Ok(Json(json!({"items":items})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Content {
    subject: String,
    body: String,
}

async fn update(
    State(api): State<Api>,
    Path(kind): Path<String>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let headers = request.headers().clone();
    let (content, _) = typed_input::<Content>(request).await?;
    write(api, &kind, &headers, Some(content)).await
}

async fn reset(
    State(api): State<Api>,
    Path(kind): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, Problem> {
    write(api, &kind, &headers, None).await
}

async fn write(
    api: Api,
    kind: &str,
    headers: &HeaderMap,
    content: Option<Content>,
) -> Result<Json<Value>, Problem> {
    api.check_origin(headers)?;
    let (mut conn, principal) = admin(&api, headers, true).await?;
    let template: &Template = templates::find(kind).ok_or(Problem::Missing)?;
    let custom = content
        .as_ref()
        .map(|c| (c.subject.as_str(), c.body.as_str()));
    if let Some((subject, body)) = custom {
        if !template.validate(subject, body) {
            return Err(Problem::Domain(
                StatusCode::BAD_REQUEST,
                "INVALID_MAIL_TEMPLATE",
                "请检查标题、正文和模板变量。邮箱验证的正文须包含验证码。",
            ));
        }
    }
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    lock_admin_write(&api, &mut tx, headers, &principal).await?;
    if let Some((subject, body)) = custom {
        sqlx::query(
            "INSERT INTO mail_templates(kind,subject,body) VALUES($1,$2,$3)
            ON CONFLICT(kind) DO UPDATE SET subject=EXCLUDED.subject, body=EXCLUDED.body",
        )
        .bind(kind)
        .bind(subject)
        .bind(body)
        .execute(&mut *tx)
        .await
        .map_err(pg::Error::from)?;
    } else {
        sqlx::query("DELETE FROM mail_templates WHERE kind=$1")
            .bind(kind)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    }
    store::audit(
        &mut tx,
        None,
        Some(principal.user_id),
        "mail_template_changed",
        json!({"template":kind, "reset":content.is_none()}),
    )
    .await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(json!(template.item(custom))))
}
