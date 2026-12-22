use super::track_favorites::SAME_TRACK;
use super::*;
use std::collections::BTreeMap;

pub(super) fn routes() -> Router<Api> {
    Router::new()
        .route("/api/v1/me/collections", get(list))
        .route(
            "/api/v1/me/collections/{collection_id}",
            put(save).delete(remove),
        )
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(deny_unknown_fields)]
struct Member {
    item_id: Uuid,
    track_id: Option<Uuid>,
}

fn members(ids: Vec<Uuid>, tracks: Option<Vec<Option<Uuid>>>) -> Vec<Member> {
    let mut tracks = tracks.unwrap_or_default().into_iter();
    ids.into_iter()
        .map(|item_id| Member {
            item_id,
            track_id: tracks.next().flatten(),
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Replace {
    expected_revision: i64,
    name: Option<String>,
    item_ids: Option<Vec<Uuid>>,
    base_item_ids: Option<Vec<Uuid>>,
    entries: Option<Vec<Member>>,
    base_entries: Option<Vec<Member>>,
}

struct Edit {
    entries: Vec<Member>,
    base: Option<Vec<Member>>,
    include_tracks: bool,
}

impl Replace {
    fn edit(&mut self, id: Uuid) -> Result<Edit, Problem> {
        let edit = match (self.item_ids.take(), self.entries.take()) {
            (Some(ids), None) if self.base_entries.is_none() => Edit {
                entries: members(ids, None),
                base: self.base_item_ids.take().map(|v| members(v, None)),
                include_tracks: false,
            },
            (None, Some(entries)) if !id.is_nil() && self.base_item_ids.is_none() => Edit {
                entries,
                base: self.base_entries.take(),
                include_tracks: true,
            },
            _ => return Err(Problem::InvalidFields),
        };
        if !(0..MAX_SAFE).contains(&self.expected_revision)
            || id.is_nil() != self.name.is_none()
            || self
                .name
                .as_deref()
                .is_some_and(|name| !catalog::valid_text(name, 100))
            || !valid_members(&edit.entries)
            || edit.base.as_deref().is_some_and(|ids| !valid_members(ids))
        {
            return Err(Problem::InvalidFields);
        }
        Ok(edit)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    expected_revision: i64,
    #[serde(default)]
    include_tracks: bool,
}

#[derive(Deserialize)]
struct CollectionQuery {
    #[serde(default)]
    preview: bool,
    #[serde(default)]
    named_only: bool,
    #[serde(default)]
    include_tracks: bool,
    collection_id: Option<Uuid>,
    #[serde(default)]
    summary: bool,
    contains_item: Option<Uuid>,
    contains_track: Option<Uuid>,
}

async fn list(
    State(api): State<Api>,
    headers: HeaderMap,
    query: Result<Query<CollectionQuery>, QueryRejection>,
) -> Result<Json<Value>, Problem> {
    let (mut conn, principal, _) = api.authenticate(&headers, false, false).await?;
    let Query(query) = query.map_err(|_| Problem::Invalid)?;
    if query.contains_track.is_some() && (!query.include_tracks || query.contains_item.is_none()) {
        return Err(Problem::Invalid);
    }
    let items = read_lists(&mut conn, principal.user_id, &query).await?;
    let mut response = json!({});
    response["items"] = Value::Array(items);
    Ok(Json(response))
}

async fn read_lists(
    conn: &mut PgConnection,
    user: Uuid,
    query: &CollectionQuery,
) -> Result<Vec<Value>, Problem> {
    // Compute expensive visibility and cover data once per album. A missing
    // or replaced track must remain removable and never become a whole book.
    let preview = query.preview && !query.summary;
    let (join, data, version) = if preview {
        (
            format!("LEFT JOIN ({ITEM_VIEW}) s ON s.item_id=i.item_id"),
            format!(",{LIST_PREVIEW} AS preview"),
            "s.media_version_id",
        )
    } else {
        (String::new(), String::new(), "i.version_id")
    };
    let track_join = if query.include_tracks && (!query.summary || query.contains_track.is_some()) {
        format!(
            "LEFT JOIN media_tracks saved ON saved.track_id=a.track_id
             LEFT JOIN media_tracks t ON t.version_id=b.version_id AND {SAME_TRACK}"
        )
    } else {
        String::new()
    };
    let tracks = if query.include_tracks {
        ",'track_count',count(b.item_id) FILTER (WHERE a.track_id IS NOT NULL)"
    } else {
        ""
    };
    let fields = if query.summary {
        let matches = if query.contains_track.is_some() {
            "t.track_id=$6::uuid"
        } else {
            "a.track_id IS NULL"
        };
        format!(
            "'items','[]'::json,'item_count',count(b.item_id){tracks},
            'contains_item',coalesce(bool_or(b.item_id=$5::uuid AND {matches}),false)"
        )
    } else {
        let book_preview = if preview { ",'preview',b.preview" } else { "" };
        let value = if query.include_tracks {
            let track_preview = if preview {
                ",'preview',b.preview || jsonb_build_object('duration_ms',coalesce(t.duration_ms,saved.duration_ms),
                    'playable',t.track_id IS NOT NULL AND (b.preview->>'playable')::boolean)"
            } else {
                ""
            };
            format!(
                "CASE WHEN a.track_id IS NULL THEN json_build_object('item_id',b.item_id,'title',b.title{book_preview})
                 ELSE json_build_object('item_id',b.item_id,'title',b.title,
                    'source_track_id',a.track_id,'media_version_id',coalesce(t.version_id,saved.version_id),
                    'track_current',t.track_id IS NOT NULL,
                    'track',json_build_object('track_id',coalesce(t.track_id,saved.track_id),
                        'ordinal',saved.ordinal,'label',CASE WHEN t.track_id IS NULL THEN saved.label ELSE t.label END,
                        'offset_ms',coalesce(t.offset_ms,saved.offset_ms),'duration_ms',coalesce(t.duration_ms,saved.duration_ms))
                    {track_preview}) END"
            )
        } else {
            format!("json_build_object('item_id',b.item_id,'title',b.title{book_preview})")
        };
        format!(
            "'items',coalesce(json_agg({value} ORDER BY a.ord) FILTER (WHERE b.item_id IS NOT NULL),'[]'){tracks}"
        )
    };
    let statement = format!(
        "WITH collections AS MATERIALIZED (
            SELECT collection_id,name,item_ids,track_ids,revision FROM user_collections
             WHERE user_id=$1 AND ($2::uuid IS NULL OR collection_id=$2)
               AND (NOT $3::boolean OR name IS NOT NULL)
               AND ($4::boolean OR track_ids IS NULL)
            UNION ALL
            SELECT uuid_nil.collection_id,NULL,'{{}}',NULL,0
            FROM (VALUES ('00000000-0000-0000-0000-000000000000'::uuid)) uuid_nil(collection_id)
            WHERE NOT $3 AND ($2::uuid IS NULL OR uuid_nil.collection_id=$2)
              AND NOT EXISTS (SELECT 1 FROM user_collections WHERE user_id=$1 AND collection_id=uuid_nil.collection_id)
         ), books AS MATERIALIZED (
            SELECT i.item_id,i.title,{version} AS version_id{data}
            FROM catalog_items i JOIN library_grants g USING(library_id) {join}
            WHERE NOT i.hidden AND g.user_id=$1 AND g.can_read
              AND i.item_id IN (SELECT unnest(item_ids) FROM collections)
         )
         SELECT json_build_object('collection_id',c.collection_id,'name',c.name,'revision',c.revision,{fields})
         FROM collections c LEFT JOIN LATERAL unnest(c.item_ids,c.track_ids) WITH ORDINALITY a(id,track_id,ord) ON true
         LEFT JOIN books b ON b.item_id=a.id {track_join}
         GROUP BY c.collection_id,c.name,c.revision ORDER BY c.name NULLS FIRST,c.collection_id"
    );
    let mut statement = sqlx::query_scalar::<_, Value>(&statement)
        .bind(user)
        .bind(query.collection_id)
        .bind(query.named_only)
        .bind(query.include_tracks);
    if query.summary {
        statement = statement.bind(query.contains_item);
        if let Some(track) = query.contains_track {
            statement = statement.bind(track);
        }
    }
    let mut lists = statement.fetch_all(conn).await.map_err(pg::Error::from)?;
    if query.include_tracks && !query.summary {
        for list in &mut lists {
            for item in list["items"].as_array_mut().into_iter().flatten() {
                if let Some(track) = item.get_mut("track") {
                    let ordinal = track["ordinal"].as_i64().unwrap_or_default() as i32;
                    let label = playback::names::track(track["label"].as_str(), ordinal);
                    if Some(label.as_ref()) != track["label"].as_str() {
                        track["label"] = Value::String(label.into_owned());
                    }
                }
            }
        }
    }
    Ok(lists)
}

#[derive(sqlx::FromRow)]
struct StoredList {
    revision: i64,
    item_ids: Vec<Uuid>,
    track_ids: Option<Vec<Option<Uuid>>>,
}

async fn save(
    State(api): State<Api>,
    path: Result<Path<String>, PathRejection>,
    request: Request,
) -> Result<Json<Value>, Problem> {
    let id = path_id(path)?;
    let headers = request.headers().clone();
    let (mut input, digest) = input::<Replace>(request).await?;
    if let Some(name) = input.name.as_mut() {
        *name = name.trim().to_owned();
    }
    let edit = input.edit(id)?;
    let (mut conn, principal, _) = api.authenticate(&headers, true, false).await?;
    let mut tx = conn.begin().await.map_err(pg::Error::from)?;
    api.lock_write(&mut tx, &headers, &principal).await?;
    let previous: Option<StoredList> = sqlx::query_as(
        "SELECT revision,item_ids,track_ids FROM user_collections WHERE user_id=$1 AND collection_id=$2",
    )
    .bind(principal.user_id)
    .bind(id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(pg::Error::from)?;
    let (previous_revision, previous_items) = match previous {
        Some(list) if list.track_ids.is_some() && !edit.include_tracks => {
            return Err(Problem::Missing);
        }
        Some(list) => (list.revision, members(list.item_ids, list.track_ids)),
        None => (0, Vec::new()),
    };
    // An append can insert a new episode into an existing album group.
    // Reorder only visible slots and leave temporarily hidden books in place.
    let candidates: Vec<Uuid> = previous_items
        .iter()
        .chain(&edit.entries)
        .map(|m| m.item_id)
        .collect::<BTreeSet<_>>()
        .into_iter()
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
    if edit.entries.iter().any(|m| !visible.contains(&m.item_id)) {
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
    if previous_revision != input.expected_revision {
        return Err(Problem::Revision(previous_revision));
    }
    let mut order = replace_visible(
        &previous_items,
        &visible,
        edit.base.as_deref(),
        &edit.entries,
    );
    let ordinals = validate_tracks(&mut tx, &previous_items, &order, &visible).await?;
    album_order(&mut order, &visible, &ordinals);
    let item_ids: Vec<_> = order.iter().map(|m| m.item_id).collect();
    let track_ids = order
        .iter()
        .any(|m| m.track_id.is_some())
        .then(|| order.iter().map(|m| m.track_id).collect::<Vec<_>>());
    let revision = input.expected_revision + 1;
    sqlx::query(
        "INSERT INTO user_collections (user_id,collection_id,name,item_ids,track_ids,revision) VALUES($1,$2,$3,$4,$5,$6)
         ON CONFLICT (user_id,collection_id) DO UPDATE SET name=excluded.name,item_ids=excluded.item_ids,
            track_ids=excluded.track_ids,revision=excluded.revision"
    ).bind(principal.user_id).bind(id).bind(input.name).bind(item_ids).bind(track_ids).bind(revision)
        .execute(&mut *tx).await.map_err(pg::Error::from)?;
    let value = json!({"collection_id":id,"revision":revision});
    receipt.save(&mut tx, &value).await?;
    tx.commit().await.map_err(pg::Error::from)?;
    Ok(Json(value))
}

// Only new references must match the current edition. Retain a saved source
// across rescans, even when its audio is no longer available. One query also
// detects aliases of an already-saved track after a version change.
async fn validate_tracks(
    conn: &mut PgConnection,
    previous: &[Member],
    order: &[Member],
    visible: &BTreeSet<Uuid>,
) -> Result<BTreeMap<Uuid, i32>, Problem> {
    let requested: Vec<_> = order
        .iter()
        .filter(|m| visible.contains(&m.item_id) && m.track_id.is_some())
        .copied()
        .collect();
    let mut ordinals = BTreeMap::new();
    if requested.is_empty() {
        return Ok(ordinals);
    }
    let old: BTreeSet<_> = previous.iter().copied().collect();
    let (albums, tracks): (Vec<_>, Vec<_>) =
        requested.iter().map(|m| (m.item_id, m.track_id)).unzip();
    let rows = sqlx::query_as::<_, (Uuid, Uuid, Option<Uuid>, Option<Uuid>, i32)>(&format!(
        "SELECT v.item_id,saved.track_id,i.version_id,t.track_id,saved.ordinal
         FROM unnest($1::uuid[],$2::uuid[]) a(item_id,track_id)
         JOIN catalog_items i ON i.item_id=a.item_id
         JOIN media_tracks saved ON saved.track_id=a.track_id
         JOIN media_versions v ON v.version_id=saved.version_id AND v.item_id=i.item_id
         LEFT JOIN media_tracks t ON t.version_id=i.version_id AND {SAME_TRACK}"
    ))
    .bind(albums)
    .bind(tracks)
    .fetch_all(conn)
    .await
    .map_err(pg::Error::from)?;
    if rows.len() != requested.len() {
        return Err(Problem::Missing);
    }
    let mut unique = BTreeSet::new();
    for (item_id, source, version, current, ordinal) in rows {
        ordinals.insert(source, ordinal);
        if Some(source) != current
            && !old.contains(&Member {
                item_id,
                track_id: Some(source),
            })
        {
            return Err(Problem::Related(
                "MEDIA_VERSION_CHANGED",
                "current_media_version_id",
                version,
            ));
        }
        if !unique.insert(current.unwrap_or(source)) {
            return Err(Problem::InvalidFields);
        }
    }
    Ok(ordinals)
}

// Each album occupies the position of its first chosen episode. Whole
// books are separate choices. UUIDs and filenames never decide episode order.
fn album_order(order: &mut [Member], visible: &BTreeSet<Uuid>, ordinals: &BTreeMap<Uuid, i32>) {
    if ordinals.is_empty() {
        return;
    }
    let mut first = BTreeMap::new();
    let mut rows = Vec::new();
    for (i, entry) in order.iter().enumerate() {
        if !visible.contains(&entry.item_id) {
            continue;
        }
        let rank = match entry.track_id {
            Some(track) => (*first.entry(entry.item_id).or_insert(i), ordinals[&track]),
            None => (i, 0),
        };
        rows.push((rank, *entry));
    }
    rows.sort_by_key(|(rank, _)| *rank);
    for (slot, (_, entry)) in order
        .iter_mut()
        .filter(|entry| visible.contains(&entry.item_id))
        .zip(rows)
    {
        *slot = entry;
    }
}

fn valid_members(ids: &[Member]) -> bool {
    ids.iter().collect::<BTreeSet<_>>().len() == ids.len()
}

fn replace_visible(
    previous: &[Member],
    visible: &BTreeSet<Uuid>,
    base: Option<&[Member]>,
    requested: &[Member],
) -> Vec<Member> {
    // A book and its individual tracks occupy different slots. Unseen entries
    // retain their positions when grants change on another device.
    let editing = base.map(|items| items.iter().chain(requested).collect::<BTreeSet<_>>());
    let mut replacements = requested.iter().copied();
    let mut result = Vec::with_capacity(previous.len().max(requested.len()));
    for id in previous {
        if !visible.contains(&id.item_id)
            || editing.as_ref().is_some_and(|items| !items.contains(id))
        {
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
        "SELECT revision FROM user_collections WHERE user_id=$1 AND collection_id=$2 AND ($3 OR track_ids IS NULL)",
    )
    .bind(principal.user_id)
    .bind(id)
    .bind(query.include_tracks)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn member(album: u128, track: Option<u128>) -> Member {
        Member {
            item_id: Uuid::from_u128(album),
            track_id: track.map(Uuid::from_u128),
        }
    }

    #[test]
    fn each_episode_and_whole_album_are_independent_slots() {
        let whole = member(1, None);
        let a = member(1, Some(11));
        let b = member(1, Some(12));
        let hidden = member(2, Some(21));
        let visible = BTreeSet::from([whole.item_id]);
        let order = [a, hidden, whole, b];
        assert!(valid_members(&order));
        assert!(!valid_members(&[a, b, a]));
        assert_eq!(
            replace_visible(&order, &visible, Some(&[a, b]), &[b, a]),
            [b, hidden, whole, a]
        );
        assert_eq!(
            replace_visible(&order, &visible, Some(&[a]), &[]),
            [hidden, whole, b]
        );
        assert_eq!(replace_visible(&order, &visible, None, &[b]), [b, hidden]);
    }

    #[test]
    fn adding_earlier_episodes_keeps_album_order_and_unseen_slots() {
        let a3 = member(1, Some(11));
        let a1 = member(1, Some(15));
        let b = member(2, Some(13));
        let hidden = member(3, None);
        let whole = member(1, None);
        let mut result = [a3, hidden, b, whole, a1];
        let visible = [1, 2].map(Uuid::from_u128).into_iter().collect();
        let ordinals = [(11, 3), (15, 1), (13, 2)]
            .map(|(i, n)| (Uuid::from_u128(i), n))
            .into_iter()
            .collect();
        album_order(&mut result, &visible, &ordinals);
        assert_eq!(result, [a1, hidden, a3, b, whole]);
    }

    #[test]
    fn legacy_and_mixed_wire_formats_cannot_be_combined() {
        let book = Uuid::from_u128(1);
        let entry = json!({"item_id":book,"track_id":Uuid::from_u128(2)});
        let parse = |fields: Value| {
            let mut body = json!({"expected_revision":0,"name":"test"});
            body.as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            serde_json::from_value::<Replace>(body)
                .unwrap()
                .edit(Uuid::from_u128(9))
        };
        assert_eq!(
            parse(json!({"item_ids":[book]})).unwrap().entries,
            [member(1, None)]
        );
        assert_eq!(
            parse(json!({"entries":[entry,{"item_id":book}]}))
                .unwrap()
                .entries,
            [member(1, Some(2)), member(1, None)]
        );
        assert!(parse(json!({"entries":[entry,entry]})).is_err());
        assert!(parse(json!({"entries":[],"item_ids":[]})).is_err());
        assert!(parse(json!({"entries":[],"base_item_ids":[]})).is_err());
        assert!(parse(json!({"base_entries":[],"item_ids":[]})).is_err());
        assert!(parse(json!({})).is_err());
    }

    #[tokio::test]
    #[ignore = "requires AUDNEXT_TEST_DATABASE_URL_FILE for a disposable PostgreSQL database"]
    async fn mixed_lists_follow_identical_audio_and_protect_permissions() {
        let path = std::env::var("AUDNEXT_TEST_DATABASE_URL_FILE").unwrap();
        let url = std::fs::read_to_string(path).unwrap();
        let mut db = PgConnection::connect(url.trim()).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        sqlx::raw_sql(
            "CREATE TEMP TABLE user_collections(user_id uuid, collection_id uuid, name text, item_ids uuid[], track_ids uuid[], revision bigint);
             CREATE TEMP TABLE library_grants(user_id uuid, library_id int, can_read bool);
             CREATE TEMP TABLE catalog_items(item_id uuid, library_id int, title text, version_id uuid, hidden bool);
             CREATE TEMP TABLE media_versions(version_id uuid, item_id uuid);
             CREATE TEMP TABLE media_tracks(track_id uuid, version_id uuid, ordinal int, label text, sha256 int, size_bytes int, stream_index int,offset_ms bigint,duration_ms bigint);
             CREATE FUNCTION pg_temp.id(n int) RETURNS uuid LANGUAGE sql AS 'SELECT lpad(to_hex(n),32,chr(48))::uuid';
             INSERT INTO library_grants VALUES(pg_temp.id(1),1,true);
             INSERT INTO catalog_items VALUES(pg_temp.id(2),1,'A',pg_temp.id(20),false),(pg_temp.id(3),2,'B',pg_temp.id(30),false);
             INSERT INTO media_versions VALUES(pg_temp.id(10),pg_temp.id(2)),(pg_temp.id(20),pg_temp.id(2)),(pg_temp.id(30),pg_temp.id(3));
             INSERT INTO media_tracks VALUES
               (pg_temp.id(11),pg_temp.id(10),1,'A1',1,42,0,0,100),
               (pg_temp.id(12),pg_temp.id(10),2,'A2',2,42,0,100,100),
               (pg_temp.id(21),pg_temp.id(20),1,'Chapter 1',1,42,0,0,100),
               (pg_temp.id(22),pg_temp.id(20),2,'changed',3,42,0,100,100),
               (pg_temp.id(31),pg_temp.id(30),1,'B1',1,42,0,0,100);
             INSERT INTO user_collections VALUES(pg_temp.id(1),pg_temp.id(99),'mixed',
               ARRAY[pg_temp.id(2),pg_temp.id(3),pg_temp.id(2)],ARRAY[pg_temp.id(11),pg_temp.id(31),pg_temp.id(12)],1);"
        ).execute(&mut *tx).await.unwrap();
        let mut query = CollectionQuery {
            named_only: true,
            include_tracks: false,
            collection_id: None,
            contains_item: Some(Uuid::from_u128(2)),
            contains_track: None,
            preview: false,
            summary: false,
        };
        let user = Uuid::from_u128(1);
        assert!(read_lists(&mut tx, user, &query).await.unwrap().is_empty());
        query.include_tracks = true;
        let data = read_lists(&mut tx, user, &query).await.unwrap();
        let items = data[0]["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["track"]["track_id"], json!(Uuid::from_u128(21)));
        assert_eq!(items[0]["source_track_id"], json!(Uuid::from_u128(11)));
        assert_eq!(items[0]["track"]["label"], "第1集");
        assert_eq!(items[1]["track_current"], false);
        query.summary = true;
        let data = read_lists(&mut tx, user, &query).await.unwrap();
        assert_eq!(data[0]["track_count"], 2);
        assert_eq!(data[0]["contains_item"], false);
        query.contains_track = Some(Uuid::from_u128(21));
        assert_eq!(
            read_lists(&mut tx, user, &query).await.unwrap()[0]["contains_item"],
            true
        );
        let visible = BTreeSet::from([Uuid::from_u128(2)]);
        let previous = [member(2, Some(11)), member(2, Some(12))];
        validate_tracks(&mut tx, &previous, &previous, &visible)
            .await
            .unwrap();
        for id in [11, 12, 31, 999] {
            assert!(
                validate_tracks(&mut tx, &[], &[member(2, Some(id))], &visible)
                    .await
                    .is_err()
            );
        }
        assert!(
            validate_tracks(
                &mut tx,
                &previous,
                &[previous[0], member(2, Some(21))],
                &visible
            )
            .await
            .is_err()
        );
        tx.rollback().await.unwrap();
    }
}
