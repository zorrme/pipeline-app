//! `pipeline-db` — the data layer (spec §3 Phase 3): one pool type, one migration set.
//!
//! The `DATABASE_URL` prefix picks the engine at runtime — dev runs SQLite, prod runs
//! Neon Postgres — via sqlx's `any` feature, so every repository is written once
//! against a dialect-neutral pool. SQL fragments differ only in placeholder syntax,
//! which [`Dialect`] owns.

pub mod deals;
pub mod events;
pub mod id;
pub mod idempotency;
pub mod models;
pub mod time;

use std::time::Instant;

/// Engine selected from the URL prefix (spec §6). Resolved once at connect time and
/// carried by [`Db`] so repositories emit correct placeholders per engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Sqlite,
    Postgres,
}

impl Dialect {
    #[must_use]
    pub fn from_url(url: &str) -> Self {
        if url.starts_with("sqlite:") {
            Self::Sqlite
        } else {
            Self::Postgres
        }
    }

    /// SQL placeholder for parameter `n` (1-based): `$n` on Postgres, `?` on SQLite.
    #[must_use]
    pub fn ph(self, n: usize) -> String {
        match self {
            Dialect::Sqlite => "?".to_owned(),
            Dialect::Postgres => format!("${n}"),
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Dialect::Sqlite => "sqlite",
            Dialect::Postgres => "postgres",
        }
    }
}

/// Pool alias — an `any`-engine pool is just `sqlx::pool::Pool<Database>`; the facade
/// doesn't re-export the `AnyPool` shorthand, so name it once here.
pub type AnyPool = sqlx::pool::Pool<sqlx::any::Any>;

/// Connected pool + resolved dialect. The dialect rides alongside the pool because an
/// [`AnyPool`] hides the engine, so repositories take `&Db` and build
/// placeholders via [`Dialect::ph`].
#[derive(Debug, Clone)]
pub struct Db {
    pool: AnyPool,
    dialect: Dialect,
    /// SHA-256 hex of `PIPELINE_API_KEY` (locked mode), else `None`. See
    /// [`Db::set_api_key_hash`]; bound into every audit row by `events::record`.
    api_key_hash: Option<String>,
}

impl Db {
    /// Connects through whichever driver matches the URL prefix. Installs both drivers
    /// once per process (idempotent). Four connections: dev is single-user and the
    /// serverless runtime scales functions, not pool size.
    pub async fn connect(url: &str) -> Result<Db, sqlx::Error> {
        sqlx::any::install_default_drivers();
        let dialect = Dialect::from_url(url);
        // sqlite3 refuses to open a path that doesn't exist (SQLITE_CANTOPEN); the
        // default connect mode is "open existing, read-write". Append `mode=rwc`
        // unless one was already given so dev databases materialize on first boot.
        let url = if dialect == Dialect::Sqlite && !url.contains("mode=") {
            format!("{url}?mode=rwc")
        } else {
            url.to_owned()
        };
        let pool = sqlx::any::AnyPoolOptions::new()
            .max_connections(4)
            .connect(&url)
            .await?;

        Ok(Self {
            pool,
            dialect,
            api_key_hash: None,
        })
    }

    #[must_use]
    pub fn pool(&self) -> &AnyPool {
        &self.pool
    }

    /// Process-wide audit context for locked mode (spec §7): SHA-256 hex of
    /// `PIPELINE_API_KEY` when writes are gated, `None` in open dev mode.
    ///
    /// Set once at startup by the API layer via [`Db::set_api_key_hash`] — there is only
    /// one key per process, so this is deliberately global rather than per-request.
    pub fn set_api_key_hash(&mut self, hash: Option<String>) {
        self.api_key_hash = hash;
    }

    /// Current audit actor hash, if the process runs in locked mode.
    #[must_use]
    pub fn api_key_hash(&self) -> Option<&str> {
        self.api_key_hash.as_deref()
    }

    #[must_use]
    pub fn dialect(&self) -> Dialect {
        self.dialect
    }
}

/// Runs the engine-neutral migration set (spec §4) against either engine; progress is
/// tracked in `__sqlx_migrations` on both. Idempotent — safe at every boot/deploy.
pub async fn migrate(pool: &AnyPool) -> Result<(), sqlx::migrate::MigrateError> {
    sqlx::migrate!("./migrations").run(pool).await
}

/// Outcome of a live connection probe against `url` (used by `api/db-ping`).
pub struct Probe {
    pub backend: &'static str,
    pub select_one: i64,
    pub latency_ms: u128,
}

/// Cold-start probe against either engine — mirrors what a fresh serverless invocation
/// pays end-to-end (connect + one query round-trip).
pub async fn ping(url: &str) -> Result<Probe, sqlx::Error> {
    let started = Instant::now();

    let db = Db::connect(url).await?;
    let select_one: i64 = sqlx::query_scalar::<_, i64>("SELECT 1 AS n")
        .fetch_one(db.pool())
        .await?;

    Ok(Probe {
        backend: db.dialect().as_str(),
        select_one,
        latency_ms: started.elapsed().as_millis(),
    })
}
