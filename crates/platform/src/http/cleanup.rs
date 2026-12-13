// Confirm a bounded, deterministic selection. Matching just a count or a
// timestamp could lose a different row when two operators act concurrently.
use super::Problem;
use serde::Serialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(super) const LIMIT: usize = 10_000;

#[derive(Serialize)]
pub(super) struct Preview {
    pub count: usize,
    snapshot: String,
    more: bool,
}

impl Preview {
    pub fn check<T: Serialize>(
        operation: &str,
        user: Uuid,
        ids: &mut Vec<T>,
        expected: Option<&str>,
    ) -> Result<Self, Problem> {
        let more = ids.len() > LIMIT;
        ids.truncate(LIMIT);
        let mut hash = Sha256::new();
        hash.update(operation);
        hash.update(user.as_bytes());
        // Include per-item revisions when a list represents mutable progress.
        let selection = serde_json::to_vec(ids).map_err(|_| Problem::Unavailable("cleanup"))?;
        hash.update(selection);
        let snapshot = format!("{:x}", hash.finalize());
        if let Some(expected) = expected
            && (ids.is_empty() || snapshot != expected)
        {
            return Err(Problem::Conflict);
        }
        Ok(Self {
            count: ids.len(),
            snapshot,
            more,
        })
    }
}
