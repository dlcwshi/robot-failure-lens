// SPDX-License-Identifier: MPL-2.0
use super::*;
use sha2::{Digest, Sha256};
use sqlx::{Row, SqliteConnection};
use std::collections::BTreeMap;

pub(super) async fn initialize(db: &SqlitePool) -> Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS snapshots(
        id TEXT PRIMARY KEY, mode TEXT NOT NULL, task_id TEXT NOT NULL, revision INTEGER NOT NULL,
        name TEXT NOT NULL, batch TEXT NOT NULL, dataset TEXT NOT NULL, dataset_name TEXT NOT NULL,
        manifest_hash TEXT NOT NULL, created TEXT, event TEXT NOT NULL, parent TEXT,
        draft TEXT NOT NULL, report TEXT NOT NULL, digest TEXT NOT NULL
    )",
    )
    .execute(&mut *tx)
    .await?;
    // The pre-history service retained only the current result. Do not invent
    // dates or reconstruct older reports from today's evidence.
    let legacy:Vec<(String,String)>=sqlx::query_as("SELECT id,mode FROM tasks t WHERE report IS NOT NULL
        AND NOT EXISTS(SELECT 1 FROM snapshots s WHERE s.task_id=t.id AND s.revision=t.revision AND s.mode=t.mode)")
        .fetch_all(&mut *tx).await?;
    for (task, mode) in legacy {
        insert(&mut tx, &mode, &task, "legacy", None).await?;
    }
    tx.commit().await?;
    Ok(())
}

fn hash(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}

pub(super) async fn insert(
    db: &mut SqliteConnection,
    mode: &str,
    task: &str,
    event: &str,
    parent: Option<&str>,
) -> Result<String> {
    let row = sqlx::query("SELECT name,revision,draft,report FROM tasks WHERE id=? AND mode=?")
        .bind(task)
        .bind(mode)
        .fetch_one(&mut *db)
        .await?;
    let draft_text: &str = row.try_get("draft")?;
    let draft: Draft = serde_json::from_str(draft_text)?;
    let report: &str = row.try_get("report")?;
    let document: Value = serde_json::from_str(report)?;
    let batch = document["batch_id"]
        .as_str()
        .context("missing report batch")?;
    let (name, manifest): (String, String) =
        sqlx::query_as("SELECT name,manifest FROM datasets WHERE id=? AND mode=?")
            .bind(&draft.dataset)
            .bind(mode)
            .fetch_one(&mut *db)
            .await?;
    let id = random_id();
    sqlx::query("INSERT INTO snapshots(id,mode,task_id,revision,name,batch,dataset,dataset_name,manifest_hash,created,event,parent,draft,report,digest)
        VALUES(?,?,?,?,?,?,?,?,?,CASE WHEN ?='legacy' THEN NULL ELSE strftime('%Y-%m-%dT%H:%M:%fZ','now') END,?,?,?,?,?)")
        .bind(&id).bind(mode).bind(task).bind(row.try_get::<i64,_>("revision")?)
        .bind(row.try_get::<&str,_>("name")?).bind(batch).bind(&draft.dataset).bind(name)
        .bind(hash(&manifest)).bind(event).bind(event).bind(parent).bind(draft_text).bind(report)
        .bind(hash(report)).execute(db).await?;
    Ok(id)
}

pub(super) async fn latest(app: &App, task: &str, revision: i64) -> Api<String> {
    sqlx::query_scalar("SELECT id FROM snapshots WHERE mode=? AND task_id=? AND revision=? ORDER BY rowid DESC LIMIT 1")
        .bind(app.mode()).bind(task).bind(revision).fetch_optional(&app.0.pool).await.map_err(|_|ERROR)?.ok_or(STALE)
}
fn summary(row: &sqlx::sqlite::SqliteRow) -> Value {
    json!({"id":row.get::<&str,_>("id"),"task_id":row.get::<&str,_>("task_id"),
        "revision":row.get::<i64,_>("revision"),"name":row.get::<&str,_>("name"),
        "batch_id":row.get::<&str,_>("batch"),"dataset":row.get::<&str,_>("dataset"),
        "dataset_name":row.get::<&str,_>("dataset_name"),"created":row.get::<Option<String>,_>("created"),
        "event":row.get::<&str,_>("event"),"parent":row.get::<Option<String>,_>("parent"),
        "sha256":row.get::<&str,_>("digest")})
}
pub(super) async fn list(State(app): State<App>) -> Api {
    let rows=sqlx::query("SELECT id,task_id,revision,name,batch,dataset,dataset_name,created,event,parent,digest FROM snapshots WHERE mode=? ORDER BY rowid DESC")
        .bind(app.mode()).fetch_all(&app.0.pool).await.map_err(|_|ERROR)?;
    Ok(Json(Value::Array(rows.iter().map(summary).collect())))
}

pub(super) async fn detail(
    State(app): State<App>,
    headers: HeaderMap,
    Key(id): Key<String>,
) -> Api {
    let permit = app.0.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    let row = sqlx::query(
        "SELECT s.*,t.revision AS current_revision,d.manifest AS indexed FROM snapshots s
        LEFT JOIN tasks t ON t.id=s.task_id AND t.mode=s.mode
        LEFT JOIN datasets d ON d.id=s.dataset AND d.mode=s.mode WHERE s.mode=? AND s.id=?",
    )
    .bind(app.mode())
    .bind(id)
    .fetch_optional(&app.0.pool)
    .await
    .map_err(|_| ERROR)?
    .ok_or(StatusCode::NOT_FOUND)?;
    let mut data = summary(&row);
    let report: &str = row.get("report");
    if hash(report) != row.get::<&str, _>("digest") {
        return Err(ERROR);
    }
    let draft: Draft = serde_json::from_str(row.get("draft")).map_err(|_| ERROR)?;
    let source = library::Pinned::load(&app, &draft.dataset).await;
    let indexed = row.get::<Option<&str>, _>("indexed").map(hash);
    let changed = indexed.as_deref() != Some(row.get("manifest_hash"))
        || tokio::task::spawn_blocking(move || {
            let _permit = permit;
            source.and_then(|p| p.verify(None)).is_err()
        })
        .await
        .map_err(|_| ERROR)?;
    authorize(&app, &headers).await?;
    let current: Option<i64> = row.get("current_revision");
    data["current_revision"] = json!(current);
    data["source_changed"] = json!(changed);
    data["report"] = json!(report);
    data["annotations"] = json!(
        draft
            .annotations
            .unwrap_or_else(|| empty_annotations(row.get("batch")))
    );
    data["wait_a"] = json!(draft.wait_a);
    data["wait_b"] = json!(draft.wait_b);
    data["alias"] = json!(draft.alias);
    Ok(Json(data))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recalculate {
    pub(super) snapshot_id: String,
    annotations: String,
    reviews: Option<String>,
}

pub(super) async fn recalculate(
    State(app): State<App>,
    headers: HeaderMap,
    Key(key): Key<(String, i64)>,
    Json(change): Json<Recalculate>,
) -> Api {
    result(app, headers, key, true, Some(change)).await
}

impl Recalculate {
    pub(super) fn apply(self, draft: &mut Draft) -> Api<()> {
        let ledger = document(draft.launches.as_deref().ok_or(INVALID)?)?;
        let before = draft.annotations.as_deref().map(document).transpose()?;
        let previous = before
            .as_ref()
            .and_then(|doc| doc["annotations"].as_array())
            .map_or(&[][..], Vec::as_slice);
        let next = document(&self.annotations)?;
        let rows = next["annotations"].as_array().ok_or(INVALID)?;
        if !rows.starts_with(previous) || rows.len() == previous.len() {
            return Err(INVALID);
        }
        let mut revisions = BTreeMap::new();
        for (index, row) in rows.iter().enumerate() {
            let id = row["run_id"].as_str().ok_or(INVALID)?;
            let revision = row["revision"].as_u64().ok_or(INVALID)?;
            let last = revisions.entry(id).or_insert(0);
            if index >= previous.len()
                && (revision <= *last
                    || revision > 9_007_199_254_740_991
                    || !ledger["runs"]
                        .as_array()
                        .ok_or(INVALID)?
                        .iter()
                        .any(|r| r["run_id"] == id))
            {
                return Err(INVALID);
            }
            *last = (*last).max(revision);
        }
        draft.annotations = Some(self.annotations);
        // Reviews are explicit inputs for this run. Never copy an earlier file.
        draft.reviews = self.reviews;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn startup_preserves_the_last_legacy_result_once() {
        let store = tempfile::tempdir().unwrap();
        let db = database(store.path()).await.unwrap();
        sqlx::query("INSERT INTO datasets VALUES ('source','local','demo','{}','{}')")
            .execute(&db)
            .await
            .unwrap();
        let draft = json!({"name":"old","dataset":"source","wait_a":100,"wait_b":200});
        let report = json!({"batch_id":"legacy-batch"}).to_string();
        sqlx::query("INSERT INTO tasks VALUES ('task','local',3,'old',?,?)")
            .bind(draft.to_string())
            .bind(&report)
            .execute(&db)
            .await
            .unwrap();
        initialize(&db).await.unwrap();
        initialize(&db).await.unwrap();
        let rows: Vec<(String, Option<String>, String)> =
            sqlx::query_as("SELECT event,created,report FROM snapshots")
                .fetch_all(&db)
                .await
                .unwrap();
        assert_eq!(rows, vec![("legacy".to_string(), None, report)]);
    }
}
