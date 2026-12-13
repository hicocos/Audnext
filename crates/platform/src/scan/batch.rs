use serde_json::json;
use sqlx::{Connection, types::Json};
use tokio::sync::watch;

use super::{
    execution::{self, Execution},
    store::{self, Counts},
};
use crate::pg::{self, Error, Pg, catalog, operations::Batch};

pub(super) async fn apply(
    pg: &Pg,
    job: Execution,
    stop: &watch::Receiver<bool>,
    counts: &mut Counts,
) -> Result<Option<&'static str>, Error> {
    let mut conn = pg.acquire_for_scan().await?;
    let Json(batch): Json<Batch> =
        sqlx::query_scalar("SELECT generation_spec FROM scan_jobs WHERE job_id=$1")
            .bind(job.job_id)
            .fetch_one(&mut *conn)
            .await?;
    drop(conn);
    counts.enumerated = batch.targets.len() as i64;
    store::progress(pg, job, counts, true).await?;
    for target in batch.targets {
        if *stop.borrow() {
            return Ok(None);
        }
        let mut conn = pg.acquire_for_scan().await?;
        let mut tx = conn.begin().await?;
        let allowed: bool = sqlx::query_scalar("SELECT lock_catalog_batch_actor($1,$2)")
            .bind(batch.actor)
            .bind(job.library_id)
            .fetch_one(&mut *tx)
            .await?;
        execution::guard(&mut tx, job).await?;
        let recorded: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT FROM catalog_batch_results WHERE job_id=$1 AND item_id=$2)",
        )
        .bind(job.job_id)
        .bind(target.item_id)
        .fetch_one(&mut *tx)
        .await?;
        if recorded {
            counts.processed += 1;
            continue;
        }
        let (state, revision) = if !allowed {
            ("authorization_changed", None)
        } else {
            let (library, revision, base, mut overrides) =
                catalog::lock_item(&mut tx, target.item_id).await?;
            if library != job.library_id {
                return Err(Error::Conflict);
            }
            if revision != target.revision {
                ("revision_conflict", Some(revision))
            } else if overrides.0.tags.as_ref() == Some(&batch.tags) {
                ("saved", Some(revision))
            } else {
                overrides.0.tags = Some(batch.tags.clone());
                let Json(mut display) = base;
                display.overlay(overrides.0.clone(), "manual");
                let revision = sqlx::query_scalar(
                    "UPDATE catalog_items SET revision=revision+1,search_fields=$2,overrides=$3
                     WHERE item_id=$1 RETURNING revision",
                )
                .bind(target.item_id)
                .bind(display.search_fields()?)
                .bind(overrides)
                .fetch_one(&mut *tx)
                .await?;
                pg::accounts::audit(&mut tx,None,Some(batch.actor),"catalog_batch_item_saved",
                    json!({"item_id":target.item_id,"job_id":job.job_id,"generation":job.generation,"revision":revision})).await?;
                counts.catalog_writes += 1;
                ("saved", Some(revision))
            }
        };
        sqlx::query(
            "INSERT INTO catalog_batch_results(job_id,item_id,expected_revision,revision,state,generation)
             VALUES($1,$2,$3,$4,$5,$6)",
        ).bind(job.job_id).bind(target.item_id).bind(target.revision).bind(revision).bind(state)
         .bind(job.generation).execute(&mut *tx).await?;
        counts.processed += 1;
        sqlx::query("UPDATE scan_jobs SET processed=$2,catalog_writes=$3 WHERE job_id=$1")
            .bind(job.job_id)
            .bind(counts.processed)
            .bind(counts.catalog_writes)
            .execute(&mut *tx)
            .await?;
        execution::guard(&mut tx, job).await?;
        tx.commit().await?;
    }
    Ok(None)
}
