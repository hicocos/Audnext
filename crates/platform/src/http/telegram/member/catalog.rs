//! Use the native projection, literal matching and effective playback grants.
//! Links are ordinary site routes, never media URLs or temporary credentials.
use super::*;
use pg::catalog;

#[derive(sqlx::FromRow)]
struct Book {
    item_id: Uuid,
    title: String,
    duration_ms: i64,
    authors: Option<String>,
    narrators: Option<String>,
    position: Option<i64>,
}

impl Book {
    fn detail(&self, n: usize) -> String {
        let mut parts = Vec::new();
        for label in [&self.authors, &self.narrators].into_iter().flatten() {
            parts.push(clip(label, 36));
        }
        parts.push(listening::length(self.duration_ms));
        if let Some(pos) = self.position {
            let percent = (pos as f64 / self.duration_ms as f64 * 100.).clamp(0., 100.);
            parts.insert(0, format!("已听 {percent:.1}%"));
        }
        format!(
            "{n}. 《{}》\n    {}",
            clip(&self.title, 80),
            parts.join(" · ")
        )
    }
}

impl Panel<'_> {
    pub(super) async fn library(&self, conn: &mut PgConnection) -> Result<Value, pg::Error> {
        let rows: Vec<(String, i64)> = sqlx::query_as(&format!(
            "WITH playable AS ({}) SELECT l.name,count(*) FROM playable p
             JOIN libraries l USING(library_id) GROUP BY p.library_id,l.name
             ORDER BY l.name,p.library_id LIMIT 20",
            listening::playable()
        ))
        .bind(self.user)
        .fetch_all(conn)
        .await?;
        let mut text = String::from("📚 我的书库\n");
        if rows.is_empty() {
            text.push_str("\n暂无可收听的书籍。");
        }
        for (library, n) in rows {
            text.push_str(&format!("\n{}  ·  {n} 本", clip(&library, 60)));
        }
        let mut buttons = vec![link(
            "打开书库",
            format!("{}/app/#/reader", self.view.origin),
        )];
        if self.menu.services.search {
            buttons.push(self.buttons.action("搜索有声书", "search"))
        }
        Ok(self.answer(text, vec![buttons]))
    }

    pub(super) async fn recent(&self, conn: &mut PgConnection) -> Result<Value, pg::Error> {
        self.books(conn, None).await
    }

    pub(super) async fn search(
        &self,
        conn: &mut PgConnection,
        query: &str,
    ) -> Result<Value, pg::Error> {
        if query.is_empty() {
            return self
                .ask(
                    conn,
                    "search",
                    "🔍 搜索有声书\n\n请发送书名、作者或演播者，最多 100 个字。",
                )
                .await;
        }
        if !menu::clean(query, 100, false) {
            return self
                .ask(conn, "search", "请输入 1 至 100 个字的单行关键词。")
                .await;
        }
        self.leave_input(conn).await?;
        self.books(conn, Some(query)).await
    }

    async fn books(
        &self,
        conn: &mut PgConnection,
        query: Option<&str>,
    ) -> Result<Value, pg::Error> {
        let term = query.map(catalog::normalized);
        // $3 is reserved for the catalog search term. Recent history also
        // observes the reader's hidden revision and current media version.
        let filter = if query.is_some() {
            format!(
                "{} ORDER BY i.title_key=$3 DESC,i.title_key,i.item_id",
                catalog::literal_predicate(term.as_deref())
            )
        } else {
            "$3::text IS NULL AND p.last_confirmed_at IS NOT NULL AND p.position IS NOT NULL
              AND NOT EXISTS (SELECT FROM user_completion c WHERE c.user_id=$1 AND c.item_id=i.item_id AND c.completed)
              AND p.hidden_revision IS DISTINCT FROM p.revision
              AND p.position->>'media_version_id'=i.version_id::text
              ORDER BY p.last_confirmed_at DESC,p.item_id"
                .into()
        };
        let sql=format!(
            "WITH playable AS ({}) SELECT i.item_id,i.title,v.duration_ms,
               (SELECT string_agg(name,'、' ORDER BY name) FROM item_entities e JOIN named_entities n USING(entity_id)
                WHERE e.item_id=i.item_id AND n.kind='authors') AS authors,
               (SELECT string_agg(name,'、' ORDER BY name) FROM item_entities e JOIN named_entities n USING(entity_id)
                WHERE e.item_id=i.item_id AND n.kind='narrators') AS narrators,
               CASE WHEN p.hidden_revision IS DISTINCT FROM p.revision AND p.position->>'media_version_id'=i.version_id::text
                    THEN (p.position->>'book_ms')::bigint END AS position
             FROM playable v JOIN catalog_items i USING(item_id)
             LEFT JOIN user_progress p ON p.item_id=i.item_id AND p.user_id=$1
             WHERE {filter} LIMIT $2",listening::playable());
        let books: Vec<Book> = sqlx::query_as(&sql)
            .bind(self.user)
            .bind(if query.is_some() { 8i64 } else { 2i64 })
            .bind(term)
            .fetch_all(conn)
            .await?;
        let mut text = match query {
            Some(raw) => format!("🔍 搜索「{}」", clip(raw, 80)),
            None => "🎧 最近收听".into(),
        };
        let mut rows = vec![];
        for (index, book) in books.iter().enumerate() {
            let n = index + 1;
            text.push_str(&format!("\n\n{}", book.detail(n)));
            let caption = if query.is_some() {
                format!("{n} · {}", clip(&book.title, 28))
            } else {
                format!("继续收听 · {}", clip(&book.title, 24))
            };
            rows.push(vec![link(
                &caption,
                format!("{}/app/#/reader/book/{}", self.view.origin, book.item_id),
            )]);
        }
        if books.is_empty() {
            text.push_str(if query.is_some() {
                "\n\n暂无匹配的可播放书籍。"
            } else {
                "\n\n暂无可继续收听的记录。"
            });
        }
        let mut more = vec![];
        if self.menu.services.search {
            more.push(self.buttons.action("重新搜索", "search"))
        }
        if self.menu.services.requests && query.is_some() {
            more.push(self.buttons.action("提交求书", "request"))
        }
        if !more.is_empty() {
            rows.push(more)
        }
        Ok(self.answer(text, rows))
    }
}
