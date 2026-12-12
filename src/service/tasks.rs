// SPDX-License-Identifier: MPL-2.0
mod history;
use super::*;
use crate::audit::{self, InputId};
use axum::extract::Path as Key;
use serde::Serialize;
use std::fs;

const INVALID: StatusCode = StatusCode::UNPROCESSABLE_ENTITY;
const STALE: StatusCode = StatusCode::CONFLICT;
const LARGE: StatusCode = StatusCode::PAYLOAD_TOO_LARGE;
const MIB: usize = 1024 * 1024;

pub(super) async fn initialize(db: &SqlitePool) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS tasks (
        id TEXT PRIMARY KEY, mode TEXT NOT NULL, revision INTEGER NOT NULL,
        name TEXT NOT NULL, draft TEXT NOT NULL, report TEXT
    )",
    )
    .execute(db)
    .await?;
    history::initialize(db).await
}

pub(super) fn routes() -> Router<App> {
    Router::new()
        .route("/history", get(history::list))
        .route("/history/{id}", get(history::detail))
        .route(
            "/tasks/{id}/{revision}/recalculate",
            post(history::recalculate).layer(DefaultBodyLimit::max(8 * MIB)),
        )
        .route(
            "/tasks",
            get(list).post(save).layer(DefaultBodyLimit::max(8 * MIB)),
        )
        .route("/tasks/{id}", get(open))
        .route("/tasks/{id}/{revision}/analyze", post(analyze))
        .route("/tasks/{id}/{revision}/report", get(report))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    name: String,
    dataset: String,
    alias: Option<InputId>,
    wait_a: u32,
    wait_b: u32,
    launches: Option<String>,
    annotations: Option<String>,
    reviews: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Save {
    id: Option<String>,
    revision: i64,
    draft: Draft,
}

fn document(text: &str) -> Api<Value> {
    if text.len() > 2 * MIB {
        return Err(LARGE);
    }
    let doc = audit::unique_document(text).ok_or(BAD)?;
    if doc["schema_version"].as_u64() != Some(1) || !doc.is_object() {
        return Err(BAD);
    }
    Ok(doc)
}

fn empty_annotations(batch: &str) -> String {
    json!({"kind":"annotations","schema_version":1,"batch_id":batch,"annotations":[]}).to_string()
}

impl Draft {
    // Validate only service binding and plan invariants. Missing evidence and
    // unclassified starts are retained for audit, never inferred from the plan.
    fn validate(&self) -> Api<Option<InputId>> {
        if self.name.trim().is_empty()
            || self.name.chars().count() > 64
            || self.name.chars().any(char::is_control)
            || self.wait_a > 5000
            || self.wait_b > 5000
            || self.wait_a == self.wait_b
        {
            return Err(INVALID);
        }
        let Some(text) = &self.launches else {
            if self.annotations.is_some() || self.reviews.is_some() {
                return Err(INVALID);
            }
            return Ok(None);
        };
        let alias = self.alias.as_ref().ok_or(INVALID)?.to_string();
        let doc = document(text)?;
        let batch: InputId = serde_json::from_value(doc["batch_id"].clone()).map_err(|_| BAD)?;
        let runs = doc["runs"].as_array().ok_or(BAD)?;
        if doc["kind"] != "launch_manifest" {
            return Err(BAD);
        }
        if runs.len() > 256 {
            return Err(LARGE);
        }
        for run in runs {
            if let Some(link) = run.get("locate").filter(|v| !v.is_null())
                && link["dataset_id"].as_str() != Some(alias.as_str())
            {
                return Err(INVALID);
            }
            let condition = &run["conditions"];
            let wait = match condition["variant"].as_str() {
                Some("A") => self.wait_a,
                Some("B") => self.wait_b,
                _ => continue,
            };
            if !condition["close_wait_ms"].is_null()
                && condition["close_wait_ms"].as_u64() != Some(u64::from(wait))
            {
                return Err(INVALID);
            }
        }
        if let Some(text) = &self.annotations {
            let a = document(text)?;
            if a["kind"] != "annotations"
                || !a["annotations"].is_array()
                || a["batch_id"] != doc["batch_id"]
            {
                return Err(INVALID);
            }
        }
        if let Some(text) = &self.reviews {
            let r = document(text)?;
            if !r["reviews"].is_object() || r["batch_id"] != doc["batch_id"] {
                return Err(INVALID);
            }
        }
        Ok(Some(batch))
    }

    fn run(&self, store: &Path, dataset: &library::Pinned) -> Api<String> {
        let batch = self.validate()?.ok_or(INVALID)?;
        let workspace = tempfile::TempDir::new_in(store).map_err(|_| ERROR)?;
        let dir = workspace.path();
        let copy = dir.join("dataset");
        fs::create_dir(&copy).map_err(|_| ERROR)?;
        dataset.verify(Some(&copy))?;
        let write = |name: &str, content: &str| -> Api<PathBuf> {
            let path = dir.join(name);
            fs::write(&path, content).map_err(|_| ERROR)?;
            Ok(path)
        };
        let launch = write("launches.json", self.launches.as_deref().ok_or(INVALID)?)?;
        let empty = empty_annotations(&batch.to_string());
        let annotations = write(
            "annotations.json",
            self.annotations.as_deref().unwrap_or(&empty),
        )?;
        let mapping = json!({"schema_version":1,"datasets":{(self.alias.as_ref().ok_or(INVALID)?.to_string()):"./dataset"}});
        let datasets = write("datasets.json", &mapping.to_string())?;
        let reviews = self
            .reviews
            .as_deref()
            .map(|r| write("reviews.json", r))
            .transpose()?;
        let output = audit::run(&launch, &annotations, &datasets, reviews.as_deref());
        let json = serde_json::to_string(&output).map_err(|_| ERROR)?;
        if json.len() > 16 * MIB {
            return Err(LARGE);
        }
        dataset.verify(None)?;
        // Replace the JSON-escaped workspace prefix in input paths and diagnostics.
        let prefix = serde_json::to_string(dir).map_err(|_| ERROR)?;
        Ok(json.replace(&prefix[1..prefix.len() - 1], "."))
    }
}

async fn list(State(app): State<App>) -> Api {
    let rows: Vec<(String, String, i64, bool)> = sqlx::query_as(
        "SELECT id,name,revision,report IS NOT NULL FROM tasks WHERE mode=? ORDER BY rowid DESC",
    )
    .bind(app.mode())
    .fetch_all(&app.0.pool)
    .await
    .map_err(|_| ERROR)?;
    Ok(Json(json!(rows.into_iter().map(|(id,name,revision,ready)|json!({"id":id,"name":name,"revision":revision,"ready":ready})).collect::<Vec<_>>())))
}

async fn open(State(app): State<App>, Key(id): Key<String>) -> Api {
    let (revision, text, ready): (i64, String, bool) =
        sqlx::query_as("SELECT revision,draft,report IS NOT NULL FROM tasks WHERE id=? AND mode=?")
            .bind(&id)
            .bind(app.mode())
            .fetch_optional(&app.0.pool)
            .await
            .map_err(|_| ERROR)?
            .ok_or(StatusCode::NOT_FOUND)?;
    let draft: Draft = serde_json::from_str(&text).map_err(|_| ERROR)?;
    Ok(Json(
        json!({"id":id,"revision":revision,"draft":draft,"ready":ready}),
    ))
}

async fn save(State(app): State<App>, headers: HeaderMap, Json(mut input): Json<Save>) -> Api {
    let permit = app.0.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    if let Some(id) = &input.id {
        let previous: String =
            sqlx::query_scalar("SELECT draft FROM tasks WHERE id=? AND mode=? AND revision=?")
                .bind(id)
                .bind(app.mode())
                .bind(input.revision)
                .fetch_optional(&app.0.pool)
                .await
                .map_err(|_| ERROR)?
                .ok_or(STALE)?;
        let previous: Draft = serde_json::from_str(&previous).map_err(|_| ERROR)?;
        if (input.draft.annotations != previous.annotations
            || input.draft.launches != previous.launches)
            && input.draft.reviews == previous.reviews
        {
            input.draft.reviews = None;
        }
        // A bound ledger cannot silently move to a different physical dataset.
        if previous.launches.is_some()
            && (previous.dataset != input.draft.dataset || previous.alias != input.draft.alias)
        {
            return Err(INVALID);
        }
    }
    let dataset = library::Pinned::load(&app, &input.draft.dataset).await?;
    let (input, _permit) = tokio::task::spawn_blocking(move || {
        input.draft.validate()?;
        dataset.verify(None)?;
        Ok::<_, StatusCode>((input, permit))
    })
    .await
    .map_err(|_| ERROR)??;
    let text = serde_json::to_string(&input.draft).map_err(|_| ERROR)?;
    authorize(&app, &headers).await?;
    let id = if let Some(id) = input.id {
        let update=sqlx::query("UPDATE tasks SET revision=revision+1,name=?,draft=?,report=NULL WHERE id=? AND mode=? AND revision=?")
            .bind(&input.draft.name).bind(text).bind(&id).bind(app.mode()).bind(input.revision)
            .execute(&app.0.pool).await.map_err(|_|ERROR)?;
        if update.rows_affected() != 1 {
            return Err(STALE);
        }
        id
    } else {
        if input.revision != 0 {
            return Err(STALE);
        }
        let id = random_id();
        let insert=sqlx::query("INSERT INTO tasks(id,mode,revision,name,draft) SELECT ?,?,1,?,? WHERE (SELECT COUNT(*) FROM tasks)<64")
            .bind(&id).bind(app.mode()).bind(&input.draft.name).bind(text)
            .execute(&app.0.pool).await.map_err(|_|ERROR)?;
        if insert.rows_affected() != 1 {
            return Err(StatusCode::INSUFFICIENT_STORAGE);
        }
        id
    };
    open(State(app), Key(id)).await
}

async fn analyze(State(app): State<App>, headers: HeaderMap, Key(key): Key<(String, i64)>) -> Api {
    result(app, headers, key, true, None).await
}
async fn report(State(app): State<App>, headers: HeaderMap, Key(key): Key<(String, i64)>) -> Api {
    result(app, headers, key, false, None).await
}
async fn result(
    app: App,
    headers: HeaderMap,
    (id, revision): (String, i64),
    compute: bool,
    change: Option<history::Recalculate>,
) -> Api {
    let permit = app.0.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    let (text, prior): (String, Option<String>) =
        sqlx::query_as("SELECT draft,report FROM tasks WHERE id=? AND mode=? AND revision=?")
            .bind(&id)
            .bind(app.mode())
            .bind(revision)
            .fetch_optional(&app.0.pool)
            .await
            .map_err(|_| ERROR)?
            .ok_or(STALE)?;
    let mut draft: Draft = serde_json::from_str(&text).map_err(|_| ERROR)?;
    let parent = if let Some(update) = change {
        let latest = history::latest(&app, &id, revision).await?;
        if latest != update.snapshot_id {
            return Err(STALE);
        }
        update.apply(&mut draft)?;
        Some(latest)
    } else {
        None
    };
    let dataset = library::Pinned::load(&app, &draft.dataset).await?;
    let store = app.0.store.clone();
    let (output, draft, _permit) = tokio::task::spawn_blocking(move || {
        let text = if compute {
            draft.run(&store, &dataset)?
        } else {
            dataset.verify(None)?;
            prior.ok_or(StatusCode::NOT_FOUND)?
        };
        Ok::<_, StatusCode>((text, draft, permit))
    })
    .await
    .map_err(|_| ERROR)??;
    authorize(&app, &headers).await?;
    let next = if parent.is_some() {
        revision.checked_add(1).ok_or(STALE)?
    } else {
        revision
    };
    let snapshot_id = if compute {
        let mut tx = app.0.pool.begin().await.map_err(|_| ERROR)?;
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM snapshots")
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| ERROR)?;
        if count >= 256 {
            return Err(StatusCode::INSUFFICIENT_STORAGE);
        }
        let updated = sqlx::query(
            "UPDATE tasks SET report=?,draft=?,revision=? WHERE id=? AND mode=? AND revision=?",
        )
        .bind(&output)
        .bind(serde_json::to_string(&draft).map_err(|_| ERROR)?)
        .bind(next)
        .bind(&id)
        .bind(app.mode())
        .bind(revision)
        .execute(&mut *tx)
        .await
        .map_err(|_| ERROR)?;
        if updated.rows_affected() != 1 {
            return Err(STALE);
        }
        let event = if parent.is_some() {
            "recalculation"
        } else {
            "analysis"
        };
        let snapshot = history::insert(&mut tx, app.mode(), &id, event, parent.as_deref())
            .await
            .map_err(|_| ERROR)?;
        tx.commit().await.map_err(|_| ERROR)?;
        snapshot
    } else {
        history::latest(&app, &id, revision).await?
    };
    Ok(Json(
        json!({"id":id,"revision":next,"snapshot_id":snapshot_id,"report":output}),
    ))
}
