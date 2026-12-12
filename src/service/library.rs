// SPDX-License-Identifier: MPL-2.0
use super::*;
use axum::extract::{Multipart, Path as Id};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
};
use tempfile::TempDir;

pub(super) const LIMIT: usize = 128 * 1024 * 1024;
const MAX_FILES: usize = 512;
type Manifest = BTreeMap<String, String>;

fn safe(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 320
        && name.split('/').count() <= 8
        && name.split('/').all(|s| {
            !s.is_empty()
                && s.len() <= 128
                && !s.starts_with('.')
                && s.trim() == s
                && s.chars().all(|c| c.is_alphanumeric() || " ._-".contains(c))
        })
}
fn allowed(file: &str) -> bool {
    safe(file)
        && ((file.starts_with("meta/") && (file.ends_with(".json") || file.ends_with(".parquet")))
            || (file.starts_with("data/") && file.ends_with(".parquet"))
            || (file.starts_with("videos/") && file.ends_with(".mp4")))
}
fn directory(base: &Path, name: &str) -> Api<PathBuf> {
    if !safe(name) {
        return Err(BAD);
    }
    let mut dir = base.to_owned();
    for part in name.split('/') {
        dir.push(part);
        if !fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) {
            return Err(BAD);
        }
    }
    if !dir.canonicalize().is_ok_and(|p| p.starts_with(base)) {
        return Err(BAD);
    }
    Ok(dir)
}

#[cfg(unix)]
fn open_path(path: &Path) -> Api<File> {
    use rustix::fs::{Mode, OFlags, openat};
    let parts = path.strip_prefix("/").map_err(|_| BAD)?;
    let mut fd = File::open("/").map_err(|_| BAD)?;
    for part in parts.components() {
        let std::path::Component::Normal(segment) = part else {
            return Err(BAD);
        };
        fd = openat(
            &fd,
            segment,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|_| BAD)?
        .into();
    }
    Ok(fd)
}

#[derive(Default)]
struct Scan {
    files: Manifest,
    bytes: u64,
    entries: usize,
}
impl Scan {
    #[cfg(unix)]
    fn visit(&mut self, root: &Path, dir: &Path, snapshot: Option<&Path>) -> Api<()> {
        let handle = open_path(dir)?;
        if !handle.metadata().is_ok_and(|m| m.is_dir()) {
            return Err(BAD);
        }
        for entry in rustix::fs::Dir::read_from(&handle).map_err(|_| BAD)? {
            let entry = entry.map_err(|_| BAD)?;
            let leaf = entry.file_name().to_str().map_err(|_| BAD)?;
            if matches!(leaf, "." | "..") {
                continue;
            }
            self.entries += 1;
            if self.entries > 1024 {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let path = dir.join(leaf);
            let name = path
                .strip_prefix(root)
                .map_err(|_| BAD)?
                .to_str()
                .ok_or(BAD)?;
            if !safe(name) {
                return Err(BAD);
            }
            let file = open_path(&path)?;
            let meta = file.metadata().map_err(|_| BAD)?;
            if meta.is_dir() {
                self.visit(root, &path, snapshot)?;
                continue;
            }
            use std::os::unix::fs::MetadataExt;
            if !meta.is_file() || meta.nlink() != 1 || !allowed(name) {
                return Err(BAD);
            }
            if meta.len() > LIMIT as u64 - self.bytes
                || self.files.len() >= MAX_FILES
                || (name == "meta/info.json" && meta.len() > 1024 * 1024)
            {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            let mut hash = Sha256::new();
            let mut input = file.take(meta.len() + 1);
            let mut output = if let Some(base) = snapshot {
                let dst = base.join(name);
                fs::create_dir_all(dst.parent().ok_or(BAD)?).map_err(|_| ERROR)?;
                Some(File::create_new(dst).map_err(|_| ERROR)?)
            } else {
                None
            };
            let mut buffer = vec![0; 65536];
            loop {
                let n = input.read(&mut buffer).map_err(|_| BAD)?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
                if let Some(out) = &mut output {
                    out.write_all(&buffer[..n]).map_err(|_| ERROR)?;
                }
            }
            if input.limit() != 1 {
                return Err(BAD);
            }
            self.bytes += meta.len();
            self.files
                .insert(name.to_owned(), format!("{:x}", hash.finalize()));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    fn visit(&mut self, _: &Path, _: &Path, _: Option<&Path>) -> Api<()> {
        Err(StatusCode::NOT_IMPLEMENTED)
    }
    fn read(root: &Path) -> Api<Self> {
        let mut scan = Self::default();
        scan.visit(root, root, None)?;
        Ok(scan)
    }
}
fn inspect(root: &Path) -> Api<(Manifest, Value)> {
    let scan = Scan::read(root)?;
    let meta: Value =
        serde_json::from_reader(File::open(root.join("meta/info.json")).map_err(|_| BAD)?)
            .map_err(|_| BAD)?;
    if meta["codebase_version"] != "v3.0" {
        return Err(BAD);
    }
    let count = meta["total_episodes"]
        .as_u64()
        .filter(|v| (1..=256).contains(v))
        .ok_or(BAD)?;
    let mut issues = Vec::new();
    let start = Instant::now();
    for episode in 0..count {
        if start.elapsed() > Duration::from_secs(90) {
            return Err(StatusCode::REQUEST_TIMEOUT);
        }
        if let Err(error) = crate::dataset::locate(root, episode) {
            let msg = format!("{error:#}").replace(&root.to_string_lossy().to_string(), "");
            issues.push(
                json!({"episode":episode,"message":msg.chars().take(400).collect::<String>()}),
            );
        }
    }
    if scan.files != Scan::read(root)?.files {
        return Err(StatusCode::CONFLICT);
    }
    let report = json!({"version":"v3.0","episodes":count,"files":scan.files.len(),"bytes":scan.bytes,"issues":issues});
    Ok((scan.files, report))
}

#[derive(Deserialize)]
pub(super) struct Import {
    name: String,
}
pub(super) async fn local(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Import>,
) -> Api {
    let base = app.0.root.as_ref().ok_or(StatusCode::FORBIDDEN)?;
    let root = directory(base, &input.name)?;
    let permit = app.0.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    register(app, headers, input.name, root, None, permit).await
}

pub(super) async fn upload(State(app): State<App>, headers: HeaderMap, mut form: Multipart) -> Api {
    if app.0.root.is_some() {
        return Err(StatusCode::FORBIDDEN);
    }
    let permit = app.0.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    let temp = TempDir::new_in(&app.0.store).map_err(|_| ERROR)?;
    let mut total = 0;
    let mut count = 0;
    let mut field = form.next_field().await.map_err(|_| BAD)?.ok_or(BAD)?;
    if field.name() != Some("name") {
        return Err(BAD);
    }
    let mut bytes = Vec::new();
    while let Some(part) = field.chunk().await.map_err(|e| e.status())? {
        if bytes.len() + part.len() > 128 {
            return Err(BAD);
        }
        bytes.extend_from_slice(&part);
    }
    drop(field);
    let name = String::from_utf8(bytes).map_err(|_| BAD)?;
    if !safe(&name) || name.contains('/') {
        return Err(BAD);
    }
    while let Some(mut field) = form.next_field().await.map_err(|e| e.status())? {
        let relative = field.name().ok_or(BAD)?;
        if !allowed(relative) {
            return Err(BAD);
        }
        count += 1;
        if count > MAX_FILES {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        let target = temp.path().join(relative);
        fs::create_dir_all(target.parent().ok_or(BAD)?).map_err(|_| BAD)?;
        let mut file = File::create_new(target).map_err(|_| BAD)?;
        while let Some(bytes) = field.chunk().await.map_err(|e| e.status())? {
            total += bytes.len();
            if total > LIMIT {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            file.write_all(&bytes).map_err(|_| ERROR)?;
        }
        file.sync_all().map_err(|_| ERROR)?;
    }
    let root = temp.path().to_owned();
    register(app, headers, name, root, Some(temp), permit).await
}

async fn register(
    app: App,
    headers: HeaderMap,
    name: String,
    root: PathBuf,
    temp: Option<TempDir>,
    permit: tokio::sync::OwnedSemaphorePermit,
) -> Api {
    let private = app.0.store.clone();
    let (manifest, report, temp, _permit) = tokio::task::spawn_blocking(move || {
        // Inspect only private, immutable bytes, never follow operator-controlled paths in a parser.
        let (manifest, report) = if temp.is_some() {
            inspect(&root)?
        } else {
            let copy = TempDir::new_in(private).map_err(|_| ERROR)?;
            let mut initial = Scan::default();
            initial.visit(&root, &root, Some(copy.path()))?;
            let result = inspect(copy.path())?;
            if initial.files != result.0 || Scan::read(&root)?.files != initial.files {
                return Err(StatusCode::CONFLICT);
            }
            result
        };
        Ok::<_, StatusCode>((manifest, report, temp, permit))
    })
    .await
    .map_err(|_| ERROR)??;
    authorize(&app, &headers).await?;
    let id = random_id();
    let mut tx = app.0.pool.begin().await.map_err(|_| ERROR)?;
    let size: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM datasets")
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| ERROR)?;
    if size >= 64 {
        return Err(StatusCode::INSUFFICIENT_STORAGE);
    }
    sqlx::query("INSERT INTO datasets(id,mode,name,manifest,report) VALUES(?,?,?,?,?)")
        .bind(&id)
        .bind(app.mode())
        .bind(&name)
        .bind(json!(manifest).to_string())
        .bind(report.to_string())
        .execute(&mut *tx)
        .await
        .map_err(|e| {
            if e.as_database_error()
                .is_some_and(|db| db.is_unique_violation())
            {
                StatusCode::CONFLICT
            } else {
                ERROR
            }
        })?;
    let target = app.0.store.join(&id);
    if let Some(temp) = temp {
        fs::rename(temp.path(), &target).map_err(|_| ERROR)?;
    }
    if tx.commit().await.is_err() {
        if app.0.root.is_none() {
            let _ = fs::remove_dir_all(target);
        }
        return Err(ERROR);
    }
    Ok(Json(
        json!({"id":id,"name":name,"report":report,"changes":[]}),
    ))
}

pub(super) async fn list(State(app): State<App>) -> Api {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT id,name FROM datasets WHERE mode=? ORDER BY rowid DESC")
            .bind(app.mode())
            .fetch_all(&app.0.pool)
            .await
            .map_err(|_| ERROR)?;
    Ok(Json(json!(
        rows.into_iter()
            .map(|(id, name)| json!({"id":id,"name":name}))
            .collect::<Vec<_>>()
    )))
}
pub(super) async fn detail(State(app): State<App>, Id(id): Id<String>) -> Api {
    let permit = app.0.jobs.clone().try_acquire_owned().map_err(|_| BUSY)?;
    let (name, manifest, report): (String, String, String) =
        sqlx::query_as("SELECT name,manifest,report FROM datasets WHERE id=? AND mode=?")
            .bind(&id)
            .bind(app.mode())
            .fetch_optional(&app.0.pool)
            .await
            .map_err(|_| ERROR)?
            .ok_or(StatusCode::NOT_FOUND)?;
    let old: Manifest = serde_json::from_str(&manifest).map_err(|_| ERROR)?;
    let report: Value = serde_json::from_str(&report).map_err(|_| ERROR)?;
    let root = match &app.0.root {
        Some(base) => directory(base, &name),
        None => directory(&app.0.store, &id),
    };
    let changes = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let Ok(scan) = root.and_then(|p| Scan::read(&p)) else {
            return vec!["目录缺失、越界或不可读取".to_owned()];
        };
        let mut changes = Vec::new();
        for (path, digest) in &old {
            match scan.files.get(path) {
                None => changes.push(format!("文件缺失 · {path}")),
                Some(now) if now != digest => changes.push(format!("内容改变 · {path}")),
                _ => {}
            }
        }
        for path in scan.files.keys().filter(|p| !old.contains_key(*p)) {
            changes.push(format!("新增文件 · {path}"));
        }
        changes
    })
    .await
    .map_err(|_| ERROR)?;
    Ok(Json(
        json!({"id":id,"name":name,"report":report,"changes":changes}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricted_names() {
        assert!(safe("新批次/session 1"));
        assert!(allowed("meta/episodes/chunk-000/file-000.parquet"));
        for bad in [
            "../x",
            "/tmp",
            "a/../b",
            "./one",
            "a//b",
            "C:\\a",
            "a%2f..",
            "a/b/c/d/e/f/g/h/i",
            "x/.hidden",
        ] {
            assert!(!safe(bad));
        }
        for bad in [
            "data/image.jpg",
            "meta/../../a.json",
            "videos/x.js",
            "index.html",
        ] {
            assert!(!allowed(bad));
        }
    }
}

#[cfg(all(test, unix))]
mod storage_tests {
    use super::*;
    use std::os::unix::fs::symlink;
    #[test]
    fn rejects_links_and_over_budget_files_before_parsing() {
        let holder = TempDir::new().unwrap();
        let root = holder.path().canonicalize().unwrap();
        fs::create_dir(root.join("meta")).unwrap();
        let target = root.join("meta/info.json");
        File::create(&target).unwrap();
        fs::hard_link(&target, root.join("meta/alias.json")).unwrap();
        assert!(Scan::read(&root).is_err());
        fs::remove_file(root.join("meta/alias.json")).unwrap();
        fs::remove_file(&target).unwrap();
        symlink("/dev/null", &target).unwrap();
        assert!(Scan::read(&root).is_err());
        fs::remove_file(&target).unwrap();
        File::create(&target)
            .unwrap()
            .set_len(1024 * 1024 + 1)
            .unwrap();
        assert!(matches!(
            Scan::read(&root),
            Err(StatusCode::PAYLOAD_TOO_LARGE)
        ));
        symlink(root.join("meta"), root.join("alias")).unwrap();
        assert!(directory(&root, "alias").is_err());
        assert!(open_path(&root.join("alias/info.json")).is_err());
    }

    #[tokio::test]
    async fn nested_index_survives_restart_and_identifies_modified_files() {
        let holder = TempDir::new().unwrap();
        let base = holder.path().canonicalize().unwrap();
        let store = base.join("private");
        let source = base.join("input");
        let root = source.join("nested/demo");
        fs::create_dir(&store).unwrap();
        fs::create_dir_all(root.join("meta")).unwrap();
        let info = root.join("meta/info.json");
        fs::write(&info, br#"{"codebase_version":"v3.0","total_episodes":1}"#).unwrap();
        let make = || async {
            App(Arc::new(Config {
                pool: database(&store).await.unwrap(),
                store: store.clone(),
                root: Some(source.clone()),
                origin: "http://127.0.0.1:9011".into(),
                auth: Mutex::default(),
                login: Arc::new(Semaphore::new(1)),
                jobs: Arc::new(Semaphore::new(1)),
            }))
        };
        let app = make().await;
        let mut h = HeaderMap::new();
        let secret = random_id();
        let hash = Argon2::default()
            .hash_password(secret.as_bytes(), &SaltString::generate(&mut OsRng))
            .unwrap()
            .to_string();
        sqlx::query("INSERT INTO admin VALUES(1,?)")
            .bind(hash)
            .execute(&app.0.pool)
            .await
            .unwrap();
        assert!(authorize(&app, &h).await.is_err());
        let token = login(State(app.clone()), Ok(Json(Login { password: secret })))
            .await
            .unwrap()
            .0;
        h.insert(
            header::AUTHORIZATION,
            format!("Bearer {}", token["token"].as_str().unwrap())
                .parse()
                .unwrap(),
        );
        let imported = local(
            State(app.clone()),
            h.clone(),
            Json(Import {
                name: "nested/demo".into(),
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(imported["report"]["issues"][0]["episode"], 0);
        let id = imported["id"].as_str().unwrap().to_owned();
        assert_eq!(
            local(
                State(app.clone()),
                h.clone(),
                Json(Import {
                    name: "nested/demo".into()
                })
            )
            .await
            .unwrap_err(),
            StatusCode::CONFLICT
        );
        {
            let mut auth = app.0.auth.lock().unwrap();
            auth.session.as_mut().unwrap().created -= Duration::from_secs(1801);
        }
        assert!(authorize(&app, &h).await.is_err());
        app.0.auth.lock().unwrap().session.as_mut().unwrap().created = Instant::now();
        authorize(&app, &h).await.unwrap();
        sqlx::query("UPDATE admin SET hash='rotated'")
            .execute(&app.0.pool)
            .await
            .unwrap();
        assert!(authorize(&app, &h).await.is_err());
        app.0.pool.close().await;
        let app = make().await;
        let check = || async { detail(State(app.clone()), Id(id.clone())).await.unwrap().0 };
        assert_eq!(check().await["changes"], json!([]));
        fs::write(&info, b"modified").unwrap();
        assert_eq!(check().await["changes"][0], "内容改变 · meta/info.json");
        fs::remove_file(info).unwrap();
        assert_eq!(check().await["changes"][0], "文件缺失 · meta/info.json");
    }
}

// The caller owns the private workspace. Run the parser only on the pinned copy.
pub(super) struct Pinned {
    root: PathBuf,
    manifest: Manifest,
}
impl Pinned {
    pub(super) async fn load(app: &App, id: &str) -> Api<Self> {
        let (name, manifest): (String, String) =
            sqlx::query_as("SELECT name,manifest FROM datasets WHERE mode=? AND id=?")
                .bind(app.mode())
                .bind(id)
                .fetch_optional(&app.0.pool)
                .await
                .map_err(|_| ERROR)?
                .ok_or(StatusCode::NOT_FOUND)?;
        let root = match &app.0.root {
            Some(base) => directory(base, &name),
            None => directory(&app.0.store, id),
        }
        .map_err(|_| StatusCode::PRECONDITION_FAILED)?;
        Ok(Self {
            root,
            manifest: serde_json::from_str(&manifest).map_err(|_| ERROR)?,
        })
    }

    pub(super) fn verify(&self, copy: Option<&Path>) -> Api<()> {
        let mut scan = Scan::default();
        scan.visit(&self.root, &self.root, copy)
            .map_err(|_| StatusCode::PRECONDITION_FAILED)?;
        if scan.files != self.manifest {
            return Err(StatusCode::PRECONDITION_FAILED);
        }
        Ok(())
    }
}
