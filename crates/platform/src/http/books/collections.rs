use super::*;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/me/collections", get(list))
        .route(
            "/api/v1/me/collections/{collection_id}",
            put(save).delete(remove),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replace {
    expected_revision: i64,
    name: Option<String>,
    item_ids: Vec<Uuid>,
    base_item_ids: Option<Vec<Uuid>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    expected_revision: i64,
}

#[derive(Deserialize)]
struct CollectionQuery {
    #[serde(default)]
    preview: bool,
    collection_id: Option<Uuid>,
    #[serde(default)]
    summary: bool,
    contains_item: Option<Uuid>,
}

async fn list(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<CollectionQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    // Resolve each visible book once, even when it belongs to many lists.
    // Serializing display JSON once is much cheaper than repeated jsonb_agg
    // over every list and its complete set of nested previews.
    let (join, preview) = if query.preview && !query.summary {
        (
            format!("LEFT JOIN ({ITEM_VIEW}) s ON s.item_id=i.item_id"),
            format!(",'preview',{LIST_PREVIEW}"),
        )
    } else {
        (String::new(), String::new())
    };
    let (book, fields) = if query.summary {
        (
            String::new(),
            "'items','[]'::json,'item_count',count(b.item_id),
         'contains_item',coalesce(bool_or(b.item_id=$3::uuid),false)",
        )
    } else {
        (
            format!(",json_build_object('item_id',i.item_id,'title',i.title{preview}) AS data"),
            "'items',coalesce(json_agg(b.data ORDER BY a.ord) FILTER (WHERE b.item_id IS NOT NULL),'[]')",
        )
    };
    let statement = format!(
        "WITH collections AS MATERIALIZED (
            SELECT collection_id,name,item_ids,revision FROM user_collections
             WHERE user_id=$1 AND ($2::uuid IS NULL OR collection_id=$2)
            UNION ALL
            SELECT uuid_nil.collection_id,NULL,'{{}}',0
            FROM (VALUES ('00000000-0000-0000-0000-000000000000'::uuid)) uuid_nil(collection_id)
            WHERE ($2::uuid IS NULL OR uuid_nil.collection_id=$2)
              AND NOT EXISTS (SELECT 1 FROM user_collections WHERE user_id=$1 AND collection_id=uuid_nil.collection_id)
         ), books AS MATERIALIZED (
            SELECT i.item_id{book}
            FROM catalog_items i JOIN library_grants g USING(library_id) {join}
            WHERE NOT i.hidden AND g.user_id=$1 AND g.can_read
              AND i.item_id IN (SELECT unnest(item_ids) FROM collections)
         )
         SELECT json_build_object('collection_id',c.collection_id,'name',c.name,'revision',c.revision,{fields})
         FROM collections c LEFT JOIN LATERAL unnest(c.item_ids) WITH ORDINALITY a(id,ord) ON true
         LEFT JOIN books b ON b.item_id=a.id
         GROUP BY c.collection_id,c.name,c.revision ORDER BY c.name NULLS FIRST,c.collection_id"
    );
    let mut statement = sqlx::query_scalar::<_, Value>(&statement)
        .bind(principal.user_id)
        .bind(query.collection_id);
    if query.summary {
        statement = statement.bind(query.contains_item);
    }
    let items = statement
        .fetch_all(&mut *conn)
        .await
        .map_err(pg::Error::from)?;
    let mut result = json!({});
    result["items"] = Value::Array(items);
    Ok(Json(result))
}

async fn save(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let headers = request.headers().clone();
    let (mut edit, digest) = input::<Replace>(request).await?;
    if let Some(name) = edit.name.as_mut() {
        *name = name.trim().to_owned();
    }
    if !(0..MAX_SAFE).contains(&edit.expected_revision)
        || id.is_nil() != edit.name.is_none()
        || edit
            .name
            .as_deref()
            .is_some_and(|name| !catalog::valid_text(name, 100))
        || !valid_members(&edit.item_ids)
        || edit
            .base_item_ids
            .as_deref()
            .is_some_and(|ids| !valid_members(ids))
    {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let previous: Option<(i64, Vec<Uuid>)> = sqlx::query_as(
        "SELECT revision, item_ids FROM user_collections WHERE user_id=$1 AND collection_id=$2",
    )
    .bind(principal.user_id)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let (previous_revision, previous_items) =
        previous.as_ref().map_or((0, &[][..]), |(revision, items)| {
            (*revision, items.as_slice())
        });
    // A partial edit needs visibility only for the touched members. Omitted
    // slots stay in place even if their grants changed since the editor read.
    let candidates: Vec<Uuid> = edit
        .base_item_ids
        .as_deref()
        .unwrap_or(previous_items)
        .iter()
        .chain(&edit.item_ids)
        .copied()
        .collect();
    let visible: BTreeSet<Uuid> = sqlx::query_scalar(
        "SELECT i.item_id FROM catalog_items i JOIN library_grants g USING(library_id)
         WHERE i.item_id=ANY($1) AND NOT i.hidden AND g.user_id=$2 AND g.can_read",
    )
    .bind(&candidates)
    .bind(principal.user_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(pg::Error::from)?
    .into_iter()
    .collect();
    if edit.item_ids.iter().any(|id| !visible.contains(id)) {
        return Err(Problem::Missing);
    }
    let receipt = Receipt::new(
        &headers,
        &principal,
        "replaceCollection",
        id.to_string(),
        digest,
    )?;
    if let Some(previous) = receipt.lookup(&mut tx).await? {
        return Ok(Json(previous));
    }
    if previous_revision != edit.expected_revision {
        return Err(Problem::Revision(previous_revision));
    }
    let item_ids = replace_visible(
        previous_items,
        &visible,
        edit.base_item_ids.as_deref(),
        &edit.item_ids,
    );
    let revision = edit.expected_revision + 1;
    sqlx::query(
        "INSERT INTO user_collections (user_id,collection_id,name,item_ids,revision) VALUES($1,$2,$3,$4,$5)
         ON CONFLICT (user_id,collection_id) DO UPDATE SET name=excluded.name,item_ids=excluded.item_ids,revision=excluded.revision"
    ).bind(principal.user_id).bind(id).bind(edit.name).bind(item_ids).bind(revision)
        .execute(&mut *tx).await.map_err(pg::Error::from)?;
    let value = json!({"collection_id":id,"revision":revision});
    receipt.save(&mut tx, &value).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(value))
}

fn valid_members(ids: &[Uuid]) -> bool {
    ids.iter().collect::<BTreeSet<_>>().len() == ids.len()
}

fn replace_visible(
    previous: &[Uuid],
    visible: &BTreeSet<Uuid>,
    base: Option<&[Uuid]>,
    requested: &[Uuid],
) -> Vec<Uuid> {
    // Keep unavailable entries in their slots. Items absent from the editor's
    // snapshot are also protected if access returned before the edit was saved.
    let editing = base.map(|items| items.iter().chain(requested).collect::<BTreeSet<_>>());
    let mut replacements = requested.iter().copied();
    let mut result = Vec::with_capacity(previous.len().max(requested.len()));
    for id in previous {
        if !visible.contains(id) || editing.as_ref().is_some_and(|items| !items.contains(id)) {
            result.push(*id);
        } else {
            result.extend(replacements.next());
        }
    }
    result.extend(replacements);
    result
}

async fn remove(
    State(api): State<Api>,
    headers: HeaderMap,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<Remove>, QueryRejection>,
) -> Result<StatusCode, Problem> {
    let id = path_id(path)?;
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    if id.is_nil() || !(1..=MAX_SAFE).contains(&query.expected_revision) {
        return Err(Problem::InvalidFields);
    }
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let previous: Option<i64> = sqlx::query_scalar(
        "SELECT revision FROM user_collections WHERE user_id=$1 AND collection_id=$2",
    )
    .bind(principal.user_id)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    if let Some(revision) = previous {
        if query.expected_revision != revision {
            return Err(Problem::Revision(revision));
        }
        sqlx::query("DELETE FROM user_collections WHERE user_id=$1 AND collection_id=$2")
            .bind(principal.user_id)
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(pg::Error::from)?;
    }
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}
