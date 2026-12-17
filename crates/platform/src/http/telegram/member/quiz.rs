//! A short, unranked game. Each question is consumed once. Only identifiers
//! and a fingerprint are kept while it is live, never private chat text.
use super::*;
use rand::seq::SliceRandom;

#[derive(sqlx::FromRow)]
struct Round {
    choices: Vec<Uuid>,
    clues: Vec<Uuid>,
    score: i16,
    fingerprint: Vec<u8>,
}

#[derive(sqlx::FromRow)]
struct Book {
    item_id: Uuid,
    title: String,
    entries: sqlx::types::Json<Vec<Credit>>,
}

#[derive(Deserialize)]
struct Credit {
    id: Uuid,
    kind: String,
    name: String,
}

struct Question<'a> {
    clue: &'a Credit,
    books: [&'a Book; 3],
    correct: usize,
}
const LETTERS: [&str; 3] = ["A", "B", "C"];

impl Book {
    fn label(&self) -> String {
        clip(&self.title, 100)
    }

    fn matches(&self, clue: &Credit) -> bool {
        self.entries
            .iter()
            .any(|e| e.kind == clue.kind && e.name == clue.name)
    }
}

impl<'a> Question<'a> {
    fn choose(books: &'a [Book], used: &[Uuid]) -> Option<Self> {
        for right in books {
            for clue in right.entries.iter().filter(|c| !used.contains(&c.id)) {
                let mut others = books
                    .iter()
                    .filter(|b| !b.matches(clue) && b.label() != right.label());
                let Some(b) = others.next() else { continue };
                let Some(c) = others.find(|c| c.label() != b.label()) else {
                    continue;
                };
                let mut choices = [right, b, c];
                choices.shuffle(&mut rand::rng());
                return Some(Self {
                    clue,
                    correct: choices.iter().position(|b| b.item_id == right.item_id)?,
                    books: choices,
                });
            }
        }
        None
    }

    fn fingerprint(&self) -> Vec<u8> {
        pg::catalog::digest(&(
            self.clue.id,
            &self.clue.name,
            &self.clue.kind,
            self.books
                .map(|b| (b.item_id, b.label(), b.matches(self.clue))),
        ))
    }

    // Rebuild the *same* visible choices. Any revoked grant, missing book,
    // renamed title or changed answer invalidates the round.
    fn restore(books: &'a [Book], round: &Round) -> Option<Self> {
        let [a, b, c] = round.choices.as_slice() else {
            return None;
        };
        let at = |id: &Uuid| books.iter().find(|b| b.item_id == *id);
        let choices = [at(a)?, at(b)?, at(c)?];
        let id = round.clues.last()?;
        for (correct, book) in choices.iter().enumerate() {
            if let Some(clue) = book.entries.iter().find(|c| c.id == *id) {
                let q = Self {
                    clue,
                    books: choices,
                    correct,
                };
                return (q.fingerprint() == round.fingerprint).then_some(q);
            }
        }
        None
    }

    fn text(&self) -> String {
        let role = if self.clue.kind == "authors" {
            "作者"
        } else {
            "演播者"
        };
        let mut text = format!("哪本书的{role}是「{}」？", clip(&self.clue.name, 64));
        for (letter, book) in LETTERS.iter().zip(self.books) {
            text.push_str(&format!("\n{letter}   《{}》", book.label()));
        }
        text
    }
}

impl Panel<'_> {
    async fn pool(
        &self,
        conn: &mut PgConnection,
        ids: Option<&[Uuid]>,
    ) -> Result<Vec<Book>, pg::Error> {
        let query=format!(
            "WITH sample AS ({} AND ($2::uuid[] IS NULL OR v.item_id=ANY($2))
                 ORDER BY random() LIMIT 32)
             SELECT s.item_id,s.title,coalesce((
                SELECT jsonb_agg(jsonb_build_object('id',e.entity_id,'kind',e.kind,'name',e.name) ORDER BY random())
                FROM item_entities a JOIN named_entities e USING(entity_id)
                WHERE a.item_id=s.item_id AND e.kind IN ('authors','narrators')
                  AND ($3='mixed' OR e.kind=$3) AND btrim(e.name)<>''
             ),'[]') AS entries FROM sample s",listening::playable()
        );
        Ok(sqlx::query_as(&query)
            .bind(self.user)
            .bind(ids)
            .bind(&self.menu.quiz_mode)
            .fetch_all(conn)
            .await?)
    }

    pub(super) async fn quiz(
        &self,
        conn: &mut PgConnection,
        action: &str,
        arg: &str,
    ) -> Result<Value, pg::Error> {
        let mut score = 0i16;
        let mut clues = vec![];
        let mut result = String::new();
        let again = vec![vec![self.buttons.action("再来一局", "quiz")]];
        if action == "pick" {
            let Some((id, choice)) = arg
                .split_once(':')
                .and_then(|(id, i)| Some((Uuid::parse_str(id).ok()?, i.parse::<usize>().ok()?)))
            else {
                return Ok(self.info("无效选项。"));
            };
            let played:Option<Round>=sqlx::query_as(
                "DELETE FROM telegram_quizzes WHERE flow_id=$1 AND question=$2 AND valid_until>clock_timestamp()
                 RETURNING choices,clues,score,fingerprint"
            ).bind(self.flow).bind(id).fetch_optional(&mut *conn).await?;
            let Some(round) = played else {
                return Ok(self.answer("这道题已经答过或已失效，请使用最新消息。", again));
            };
            let books = self.pool(conn, Some(&round.choices)).await?;
            let Some(q) = Question::restore(&books, &round) else {
                return Ok(self.answer("书籍信息或播放权限已变更，本题不计分。", again));
            };
            let correct = q.correct == choice;
            score = round.score + i16::from(correct);
            clues = round.clues;
            result = format!(
                "{}  {} · 《{}》\n\n",
                if correct {
                    "答对了！"
                } else {
                    "正确答案是"
                },
                LETTERS[q.correct],
                q.books[q.correct].label()
            );
            if clues.len() >= self.menu.quiz_rounds {
                result.push_str(&format!("挑战完成 · 答对 {score} / {} 题", clues.len()));
                return Ok(self.answer(result, again));
            }
        } else {
            sqlx::query("DELETE FROM telegram_quizzes WHERE flow_id=$1")
                .bind(self.flow)
                .execute(&mut *conn)
                .await?;
        }
        let books = self.pool(conn, None).await?;
        let Some(q) = Question::choose(&books, &clues) else {
            result.push_str(if clues.is_empty() {
                "可用题目不足。需要三本可播放的书和可区分的作者或演播者信息。"
            } else {
                "本轮已没有更多可用题目。"
            });
            return Ok(self.answer(result, again));
        };
        clues.push(q.clue.id);
        let id:Uuid=sqlx::query_scalar(
            "INSERT INTO telegram_quizzes(flow_id,choices,clues,score,fingerprint) VALUES($1,$2,$3,$4,$5) RETURNING question"
        ).bind(self.flow).bind(q.books.map(|b|b.item_id).as_slice()).bind(&clues).bind(score).bind(q.fingerprint())
            .fetch_one(conn).await?;
        result.push_str(&format!(
            "猜书挑战 · 第 {} / {} 题\n{}\n\n每题限答一次，不消耗或发放积分。",
            clues.len(),
            self.menu.quiz_rounds,
            q.text()
        ));
        let options = LETTERS
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                self.buttons
                    .action(name, &format!("pick:{}:{i}", id.simple()))
            })
            .collect();
        Ok(self.answer(result, vec![options]))
    }
}
