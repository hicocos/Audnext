//! ABS metadata lookups using only the reader's visible catalog. This preserves
//! the operator-only boundary for third-party metadata and avatar services.
use axum::{
    Json, Router,
    extract::{Extension, Query, State, rejection::QueryRejection},
    routing::get,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::catalog::{cards, resource_id};
use crate::{
    http::{Problem, auth::Api},
    pg::{self, catalog, identity::Principal, playback},
};

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/search/providers", get(providers))
        .route("/api/search/books", get(books))
        .route("/api/search/covers", get(covers))
        .route("/api/search/authors", get(author))
        .route("/api/search/chapters", get(chapters))
}

async fn providers() -> Json<Value> {
    let local = json!({"value":"audnext","text":"Audnext"});
    Json(json!({"providers":{"books":[local],"booksCovers":[local],"podcasts":[]}}))
}

#[derive(Deserialize)]
struct Search {
    title: Option<String>,
    author: Option<String>,
    q: Option<String>,
    id: Option<String>,
    asin: Option<String>,
}

type Params = Result<Query<Search>, QueryRejection>;

fn term(text: Option<&str>) -> Result<String, Problem> {
    let text = text.unwrap_or_default().trim();
    if !text.is_empty() && !catalog::valid_text(text, 512) {
        return Err(Problem::Invalid);
    }
    Ok(catalog::normalized(text))
}

async fn matches(
    api: Api,
    user: Uuid,
    query: Params,
    covers_only: bool,
) -> Result<Vec<Value>, Problem> {
    let Query(filter) = query.map_err(|_| Problem::Invalid)?;
    let title = term(filter.title.as_deref().or(filter.q.as_deref()))?;
    let author = term(filter.author.as_deref())?;
    let item = filter.id.as_deref().map(resource_id).transpose()?;
    if title.is_empty() && author.is_empty() && item.is_none() {
        return Err(Problem::Invalid);
    }
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    if let Some(id) = item {
        playback::book(&mut tx, user, id, false).await?;
    }
    let ids: Vec<Uuid>=sqlx::query_scalar(
        "SELECT i.item_id FROM catalog_items i JOIN library_grants g USING(library_id)
         WHERE g.user_id=$1 AND g.can_read AND NOT i.hidden
           AND ($2::uuid IS NULL OR i.item_id=$2)
           AND ($3='' OR strpos(lower(i.title),$3)>0)
           AND ($4='' OR EXISTS (SELECT FROM item_entities a JOIN named_entities e USING(entity_id)
                              WHERE a.item_id=i.item_id AND e.kind='authors' AND strpos(lower(e.name),$4)>0))
           AND (NOT $5 OR i.cover_id IS NOT NULL)
         ORDER BY i.discovery_title,i.item_id LIMIT 50"
    ).bind(user).bind(item).bind(&title).bind(&author).bind(covers_only)
      .fetch_all(&mut *tx).await.map_err(pg::Error::from)?;
    let mut results = cards(&mut tx, user, &ids).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(ids
        .iter()
        .filter_map(|id| results.remove(id))
        .map(|book| {
            if covers_only {
                return book["media"]["coverPath"].clone();
            }
            let mut fields = book["media"]["metadata"].clone();
            fields["id"] = book["id"].clone();
            fields["author"] = fields["authorName"].clone();
            fields["narrator"] = fields["narratorName"].clone();
            fields["cover"] = book["media"]["coverPath"].clone();
            fields["provider"] = json!("audnext");
            fields
        })
        .collect())
}

async fn books(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    q: Params,
) -> Result<Json<Vec<Value>>, Problem> {
    Ok(Json(matches(api, user.user_id, q, false).await?))
}
async fn covers(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    q: Params,
) -> Result<Json<Value>, Problem> {
    Ok(Json(
        json!({"results":matches(api,user.user_id,q,true).await?}),
    ))
}
async fn author(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    q: Params,
) -> Result<Json<Value>, Problem> {
    let Query(filter) = q.map_err(|_| Problem::Invalid)?;
    let name = term(filter.q.as_deref())?;
    if name.is_empty() {
        return Err(Problem::Invalid);
    }
    let mut conn = api.runtime.pg().acquire().await?;
    let result=sqlx::query_scalar(
        "SELECT jsonb_build_object('id',e.entity_id,'name',e.name,'asin',null,'description',null,
            'image',CASE WHEN p.jpeg IS NOT NULL THEN format('/api/authors/%s/image',e.entity_id) END)
         FROM named_entities e LEFT JOIN entity_avatars p USING(entity_id)
         WHERE e.kind='authors' AND strpos(lower(e.name),$2)>0 AND EXISTS (
             SELECT FROM item_entities a JOIN catalog_items i USING(item_id) JOIN library_grants g USING(library_id)
             WHERE a.entity_id=e.entity_id AND g.user_id=$1 AND g.can_read AND NOT i.hidden)
         ORDER BY lower(e.name)=$2 DESC, length(e.name),e.entity_id LIMIT 1")
         .bind(user.user_id).bind(name).fetch_optional(&mut *conn).await.map_err(pg::Error::from)?;
    Ok(Json(result.unwrap_or(Value::Null)))
}

async fn chapters(
    State(api): State<Api>,
    Extension(user): Extension<Principal>,
    q: Params,
) -> Result<Json<Value>, Problem> {
    let Query(filter) = q.map_err(|_| Problem::Invalid)?;
    let item = filter.id.as_deref().map(resource_id).transpose()?;
    let asin = term(filter.asin.as_deref())?;
    if item.is_none() && (asin.len() != 10 || !asin.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return Ok(Json(
            json!({"error":"Invalid ASIN","stringKey":"MessageInvalidAsin"}),
        ));
    }
    let mut conn = api.runtime.pg().acquire().await?;
    let mut tx = catalog::read_snapshot(&mut conn).await?;
    let selected: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT i.item_id,i.version_id FROM catalog_items i JOIN library_grants g USING(library_id)
          WHERE g.user_id=$1 AND g.can_read AND NOT i.hidden AND i.version_id IS NOT NULL
            AND CASE WHEN $2::uuid IS NOT NULL THEN i.item_id=$2
                     ELSE EXISTS(SELECT FROM jsonb_array_elements_text(
                           coalesce(i.overrides->'tags',i.metadata->'fields'->'tags','[]')) tag
                       WHERE lower(tag) IN ($3,'asin:' || $3)) END
          ORDER BY i.item_id LIMIT 1",
    )
    .bind(user.user_id)
    .bind(item)
    .bind(&asin)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if let Some((id, version)) = selected {
        let layout = playback::timeline(&mut tx, id, version)
            .await?
            .display_names();
        if !layout.chapters.is_empty() {
            tx.commit().await.map_err(pg::Error::from)?;
            let result=layout.chapters.iter().map(|c|json!({"title":c.title,
                "start":super::media::seconds(c.start_ms),"end":super::media::seconds(c.end_ms)
            })).collect::<Vec<_>>();
            return Ok(Json(json!({"chapters":result})));
        }
    }
    Ok(Json(
        json!({"error":"Chapters not found","stringKey":"MessageChaptersNotFound"}),
    ))
}
