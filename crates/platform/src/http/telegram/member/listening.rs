use super::*;

impl Panel<'_> {
    pub(super) async fn report(&self, conn: &mut PgConnection) -> Result<Value, pg::Error> {
        // Count the same accepted intervals and calendar as the listening task.
        // No titles, history entries or individual playback times are sent.
        let amounts: Vec<(i32, i64)> = sqlx::query_as(
            "SELECT $2::date-(committed_at AT TIME ZONE 'Asia/Shanghai')::date AS ago,
                sum(listened_ms)::bigint FROM playback_events
             WHERE user_id=$1 AND entry IS NOT NULL
               AND committed_at >= (($2::date-6)::timestamp AT TIME ZONE 'Asia/Shanghai')
               AND committed_at < (($2::date+1)::timestamp AT TIME ZONE 'Asia/Shanghai')
               AND committed_at<=statement_timestamp() GROUP BY 1",
        )
        .bind(self.user)
        .bind(self.view.day)
        .fetch_all(conn)
        .await?;
        let mut week = [0i64; 7];
        for (ago, total) in amounts {
            week[6 - ago as usize] = total
        }
        let count = week.iter().filter(|&&value| value > 0).count();
        let sum: i64 = week.iter().sum();
        let mut streak = 0;
        for &value in week.iter().rev() {
            if value == 0 {
                break;
            }
            streak += 1;
        }
        let peak = week.iter().copied().max().unwrap_or(0).max(1);
        let bars: String = week
            .iter()
            .map(|&value| {
                if value == 0 {
                    '·'
                } else {
                    ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][(7 * value / peak) as usize]
                }
            })
            .collect();
        let period = format!(
            "{} 至 {}",
            (self.view.day - chrono::Duration::days(6)).format("%m.%d"),
            self.view.day.format("%m.%d")
        );
        let footer = match (count, streak) {
            (0, _) => "今天挑一本喜欢的书，听上几分钟吧。".into(),
            (7, _) => "连续七天，每天都有故事相伴。".into(),
            (_, 0) => "今天还没收听，挑本书继续吧。".into(),
            (_, n) => format!("今天已听 {}，连续收听 {n} 天。", length(week[6])),
        };
        let mut rows = vec![];
        if self.enabled(Discover) {
            rows.push(vec![self.buttons.action("随机听一本", "discover")])
        }
        Ok(self.answer(
            format!(
                "听书周报 · {period}\n\n{bars}   近 7 天\n累计收听 {}，共 {count} 天\n{footer}",
                length(sum)
            ),
            rows,
        ))
    }

    pub(super) async fn discover(
        &self,
        conn: &mut PgConnection,
        previous: Option<Uuid>,
    ) -> Result<Value, pg::Error> {
        // Use the catalog's availability projection and current effective grants.
        // The link is an ordinary book route and carries no media/session token.
        let query = format!(
            "{} ORDER BY v.item_id IS NOT DISTINCT FROM $2::uuid,random() LIMIT 1",
            playable()
        );
        let pick: Option<(Uuid, String, i64)> = sqlx::query_as(&query)
            .bind(self.user)
            .bind(previous)
            .fetch_optional(conn)
            .await?;
        let Some((id, title, duration)) = pick else {
            return Ok(self.info("你的书库里暂时没有可推荐的有声书。"));
        };
        let mut row = vec![link(
            "打开书籍",
            format!("{}/app/#/reader/book/{id}", self.view.origin),
        )];
        let note = if Some(id) == previous {
            "目前只有这一本可推荐。"
        } else {
            row.push(self.buttons.action("换一本", &format!("discover:{id}")));
            "试试听这一本"
        };
        Ok(self.answer(
            format!(
                "{note}\n\n《{}》\n时长  {}",
                clip(&title, 128),
                length(duration)
            ),
            vec![row],
        ))
    }
}

pub(super) fn length(ms: i64) -> String {
    match ms / 60_000 {
        0 if ms == 0 => "0 分钟".into(),
        0 => "不到 1 分钟".into(),
        minutes if minutes < 60 => format!("{minutes} 分钟"),
        minutes => format!("{} 小时 {} 分钟", minutes / 60, minutes % 60),
    }
}

pub(super) fn playable() -> String {
    format!(
        "WITH visible AS ({})
             SELECT v.item_id,v.title,v.duration_ms,v.library_id FROM visible v
             JOIN catalog_items i USING(item_id)
             JOIN library_grants g ON g.library_id=v.library_id AND g.user_id=$1 AND g.can_read AND coalesce(g.can_play,true)
             WHERE NOT i.hidden AND v.availability='available' AND v.duration_ms>0", pg::catalog::ITEM_VIEW
    )
}
