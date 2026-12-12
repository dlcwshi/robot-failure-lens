// SPDX-License-Identifier: MPL-2.0
mod library;
mod tasks;
use anyhow::{Context, Result, ensure};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::{SqlitePool, sqlite::SqliteConnectOptions};
use std::{
    ffi::OsString,
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

#[derive(Clone)]
struct App(Arc<Config>);
struct Config {
    pool: SqlitePool,
    store: PathBuf,
    root: Option<PathBuf>,
    origin: String,
    auth: Mutex<Auth>,
    login: Arc<Semaphore>,
    jobs: Arc<Semaphore>,
}
#[derive(Default)]
struct Auth {
    session: Option<Session>,
    attempts: Vec<Instant>,
}
struct Session {
    token: String,
    hash: String,
    created: Instant,
}
type Api<T = Json<Value>> = std::result::Result<T, StatusCode>;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const DENY: StatusCode = StatusCode::UNAUTHORIZED;
const BUSY: StatusCode = StatusCode::TOO_MANY_REQUESTS;
const ERROR: StatusCode = StatusCode::INTERNAL_SERVER_ERROR;

fn random_id() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn start(args: Vec<OsString>) -> Result<()> {
    let args = args
        .into_iter()
        .map(|s| {
            s.into_string()
                .map_err(|_| anyhow::anyhow!("expected UTF-8"))
        })
        .collect::<Result<Vec<_>>>()?;
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run(&args))
}

async fn database(store: &Path) -> Result<SqlitePool> {
    let db = SqlitePool::connect_with(
        SqliteConnectOptions::new()
            .filename(store.join("catalog.sqlite"))
            .create_if_missing(true),
    )
    .await?;
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS admin(id INTEGER PRIMARY KEY CHECK(id=1), hash TEXT NOT NULL)",
    )
    .execute(&db)
    .await?;
    sqlx::query("CREATE TABLE IF NOT EXISTS datasets(id TEXT PRIMARY KEY, mode TEXT NOT NULL, name TEXT NOT NULL, manifest TEXT NOT NULL, report TEXT NOT NULL, UNIQUE(mode,name))").execute(&db).await?;
    tasks::initialize(&db).await?;
    Ok(db)
}
async fn credential(pool: &SqlitePool) -> Api<String> {
    sqlx::query_scalar("SELECT hash FROM admin WHERE id=1")
        .fetch_one(pool)
        .await
        .map_err(|_| ERROR)
}
async fn run(args: &[String]) -> Result<()> {
    if let [cmd, dir] = args
        && cmd == "passwd"
    {
        ensure!(
            !std::io::stdin().is_terminal(),
            "pipe the password via stdin"
        );
        let mut input = String::new();
        std::io::stdin().take(512).read_to_string(&mut input)?;
        let secret = input.trim_end_matches(['\n', '\r']);
        ensure!(
            (16..=128).contains(&secret.len())
                && !secret.trim().is_empty()
                && !secret.contains(['\r', '\n']),
            "expected 16-128 bytes on one line"
        );
        let salt = SaltString::generate(&mut OsRng);
        let hash = Argon2::default()
            .hash_password(secret.as_bytes(), &salt)
            .map_err(|_| anyhow::anyhow!("password hashing failed"))?
            .to_string();
        let db = database(&private_store(dir)?).await?;
        sqlx::query("INSERT OR REPLACE INTO admin(id, hash) VALUES (1,?)")
            .bind(hash)
            .execute(&db)
            .await?;
        return Ok(());
    }
    let [cmd, mode, port, dir, web, source] = args else {
        anyhow::bail!("{}", crate::USAGE)
    };
    ensure!(
        cmd == "serve" && matches!(mode.as_str(), "local" | "server"),
        "{}",
        crate::USAGE
    );
    let port = port.parse::<u16>()?;
    ensure!(port > 0);
    let store = private_store(dir)?;
    let web = Path::new(web).canonicalize()?;
    ensure!(
        apart(&store, &web),
        "private store and web directory must be separate"
    );
    let (root, origin) = if mode == "local" {
        let root = Path::new(source).canonicalize()?;
        ensure!(
            root.is_dir() && apart(&root, &store) && apart(&root, &web),
            "use separate import, web and store directories"
        );
        (Some(root), format!("http://127.0.0.1:{port}"))
    } else {
        let host = source
            .strip_prefix("https://")
            .context("server requires https origin")?;
        ensure!(
            !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-:".contains(&b)),
            "invalid origin"
        );
        (None, source.clone())
    };
    let pool = database(&store).await?;
    ensure!(
        credential(&pool).await.is_ok(),
        "initialize with passwd first"
    );
    let app = App(Arc::new(Config {
        pool,
        store,
        root,
        origin,
        auth: Mutex::default(),
        login: Arc::new(Semaphore::new(1)),
        jobs: Arc::new(Semaphore::new(1)),
    }));
    let routes = router(app, &web)?;
    let socket = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    axum::serve(socket, routes).await?;
    Ok(())
}
fn apart(a: &Path, b: &Path) -> bool {
    !a.starts_with(b) && !b.starts_with(a)
}
fn private_store(dir: &str) -> Result<PathBuf> {
    let path = Path::new(dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        if !path.exists() {
            std::fs::DirBuilder::new().mode(0o700).create(path)?;
        }
        ensure!(
            path.metadata()?.permissions().mode() & 0o077 == 0,
            "store requires private permissions (0700)"
        );
    }
    ensure!(
        path.is_dir() && !path.is_symlink(),
        "expected private directory"
    );
    Ok(path.canonicalize()?)
}
fn router(app: App, web: &Path) -> Result<Router> {
    let mut routes = Router::new();
    for (name, mime) in [
        ("index.html", "text/html; charset=utf-8"),
        ("sample.js", "text/javascript"),
        ("report.js", "text/javascript"),
        ("report.css", "text/css"),
    ] {
        let path = web.join(name);
        ensure!(!path.is_symlink() && path.is_file());
        let mut asset = std::fs::read_to_string(path)?;
        if name == "index.html" {
            asset = asset
                .replace(
                    "default-src 'none';",
                    "default-src 'none'; connect-src 'self';",
                )
                .replace("<head>", "<head><meta name=\"lens-api\" content=\"v1\">");
        }
        if name == "sample.js" {
            ensure!(
                asset.lines().nth(1) == Some("const bundledAuditReport = null;"),
                "serve only the default public demo"
            );
        }
        let bytes = axum::body::Bytes::from(asset);
        let route = get(move || {
            let body = bytes.clone();
            async move { ([(header::CONTENT_TYPE, mime)], body) }
        });
        if name == "index.html" {
            routes = routes.route("/", route.clone());
        }
        routes = routes.route(&format!("/{name}"), route);
    }
    let api = Router::new()
        .merge(tasks::routes())
        .route("/login", post(login).layer(DefaultBodyLimit::max(1024)))
        .route("/logout", post(logout))
        .route(
            "/datasets",
            get(library::list)
                .post(library::local)
                .layer(DefaultBodyLimit::max(1024)),
        )
        .route("/datasets/{id}", get(library::detail))
        .route(
            "/upload",
            post(library::upload).layer(DefaultBodyLimit::max(library::LIMIT + 1024 * 1024)),
        )
        .layer(axum::middleware::from_fn_with_state(app.clone(), guard));
    Ok(routes
        .nest("/api/v1", api)
        .with_state(app)
        .layer(axum::middleware::map_response(
            |mut r: Response| async move {
                let h = r.headers_mut();
                h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
                h.insert("x-frame-options", "DENY".parse().unwrap());
                h.insert("x-content-type-options", "nosniff".parse().unwrap());
                r
            },
        ))
        .layer(tower_http::timeout::TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(180),
        )))
}

async fn guard(
    State(app): State<App>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Api<Response> {
    let h = req.headers();
    let host = app.0.origin.split_once("://").unwrap().1;
    if h.get(header::HOST).is_none_or(|v| v != host)
        || h.get("x-lens").is_none_or(|v| v != "1")
        || h.get(header::ORIGIN)
            .is_some_and(|v| v != app.0.origin.as_str())
        || (req.method() == "POST" && !h.contains_key(header::ORIGIN))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if req.uri().path() != "/login" {
        authorize(&app, h).await?;
    }
    Ok(next.run(req).await)
}
async fn authorize(app: &App, h: &HeaderMap) -> Api<()> {
    let token = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .ok_or(DENY)?;
    let hash = credential(&app.0.pool).await?;
    let auth = app.0.auth.lock().unwrap();
    if auth.session.as_ref().is_some_and(|s| {
        s.token == token && s.hash == hash && s.created.elapsed() < Duration::from_secs(1800)
    }) {
        Ok(())
    } else {
        Err(DENY)
    }
}
#[derive(Deserialize)]
struct Login {
    password: String,
}
async fn login(
    State(app): State<App>,
    body: Result<Json<Login>, axum::extract::rejection::JsonRejection>,
) -> Api {
    // Never put malformed credential values into the HTTP error response.
    let Json(login) = body.map_err(|e| e.status())?;
    let permit = app.0.login.clone().try_acquire_owned().map_err(|_| BUSY)?;
    {
        let mut a = app.0.auth.lock().unwrap();
        a.attempts.retain(|t| t.elapsed() < Duration::from_secs(60));
        if a.attempts.len() >= 5 {
            return Err(BUSY);
        }
        a.attempts.push(Instant::now());
    }
    let hash = credential(&app.0.pool).await?;
    let hash = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        Argon2::default()
            .verify_password(
                login.password.as_bytes(),
                &PasswordHash::new(&hash).map_err(|_| ERROR)?,
            )
            .map_err(|_| DENY)?;
        Ok::<_, StatusCode>(hash)
    })
    .await
    .map_err(|_| ERROR)??;
    let token = random_id();
    let mut auth = app.0.auth.lock().unwrap();
    auth.attempts.clear();
    auth.session = Some(Session {
        token: token.clone(),
        hash,
        created: Instant::now(),
    });
    Ok(Json(json!({"token":token,"mode":app.mode()})))
}
async fn logout(State(app): State<App>) -> StatusCode {
    app.0.auth.lock().unwrap().session = None;
    StatusCode::NO_CONTENT
}
impl App {
    fn mode(&self) -> &'static str {
        if self.0.root.is_some() {
            "local"
        } else {
            "server"
        }
    }
}
