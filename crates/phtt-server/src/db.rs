use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::{Connection, TransactionBehavior};

use crate::error::ApiError;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS users(id TEXT PRIMARY KEY, name TEXT, handle TEXT UNIQUE,
    public INTEGER NOT NULL DEFAULT 0, created_ms INTEGER);
CREATE TABLE IF NOT EXISTS user_pictures(user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    url TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS user_profiles(user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    visibility TEXT NOT NULL, bio TEXT NOT NULL, link TEXT NOT NULL, look TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS custom_pictures(user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    id TEXT NOT NULL UNIQUE, mime TEXT NOT NULL, bytes BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS devices(id TEXT PRIMARY KEY, user_id TEXT REFERENCES users ON DELETE CASCADE,
    name TEXT, platform TEXT, cli_version TEXT, token_hash TEXT UNIQUE, created_ms INTEGER,
    last_seen_ms INTEGER, revoked INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS device_nicknames(device_id TEXT PRIMARY KEY REFERENCES devices(id) ON DELETE CASCADE,
    nickname TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS activity_links(user_id TEXT REFERENCES users ON DELETE CASCADE,
    kind TEXT NOT NULL, ref TEXT NOT NULL COLLATE NOCASE, synced_ms INTEGER, error TEXT,
    PRIMARY KEY (user_id, kind), UNIQUE (kind, ref));
CREATE TABLE IF NOT EXISTS activity_days(user_id TEXT REFERENCES users ON DELETE CASCADE,
    kind TEXT NOT NULL, day TEXT NOT NULL, value INTEGER NOT NULL, delta INTEGER NOT NULL DEFAULT 0,
    updated_ms INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (user_id, kind, day));
CREATE INDEX IF NOT EXISTS activity_days_recent ON activity_days(updated_ms);
CREATE TABLE IF NOT EXISTS github_events(user_id TEXT REFERENCES users ON DELETE CASCADE,
    event_id TEXT NOT NULL, what TEXT NOT NULL, n INTEGER NOT NULL, at_ms INTEGER NOT NULL,
    PRIMARY KEY (user_id, event_id));
CREATE INDEX IF NOT EXISTS github_events_recent ON github_events(at_ms);
DROP TABLE IF EXISTS heartbeat_tokens;
CREATE TABLE IF NOT EXISTS coding_time(user_id TEXT PRIMARY KEY REFERENCES users ON DELETE CASCADE,
    enabled INTEGER NOT NULL DEFAULT 0, last_ms INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS model_prices(id TEXT PRIMARY KEY, canonical_slug TEXT,
    input REAL NOT NULL, output REAL NOT NULL, cache_read REAL, cache_write REAL, updated_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS usage(device_id TEXT REFERENCES devices ON DELETE CASCADE, event_id TEXT,
    ts_ms INTEGER, agent TEXT, host TEXT, provider TEXT, model TEXT, input INTEGER, output INTEGER,
    cache_read INTEGER, cache_write INTEGER, reasoning INTEGER, PRIMARY KEY (device_id, event_id));
CREATE TABLE IF NOT EXISTS sources(device_id TEXT REFERENCES devices ON DELETE CASCADE, agent TEXT,
    state TEXT, last_event_ms INTEGER, detail TEXT, updated_ms INTEGER, PRIMARY KEY (device_id, agent));
CREATE TABLE IF NOT EXISTS sessions(token_hash TEXT PRIMARY KEY,
    user_id TEXT REFERENCES users ON DELETE CASCADE, expires_ms INTEGER);
CREATE INDEX IF NOT EXISTS usage_ts ON usage(ts_ms);
CREATE INDEX IF NOT EXISTS usage_device_ts ON usage(device_id, ts_ms);
CREATE INDEX IF NOT EXISTS devices_user ON devices(user_id);
CREATE INDEX IF NOT EXISTS sessions_user ON sessions(user_id);
";

/// A small fixed pool of SQLite connections. Blocking work runs on tokio's blocking threads.
#[derive(Clone)]
pub struct Db {
    inner: Arc<Pool>,
}

struct Pool {
    conns: Vec<Mutex<Connection>>,
    next: AtomicUsize,
}

impl Db {
    pub fn open(path: &Path, size: usize) -> Result<Db> {
        let mut conns = Vec::with_capacity(size.max(1));
        for i in 0..size.max(1) {
            let mut conn =
                Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
            conn.busy_timeout(Duration::from_secs(5))?;
            // Take the write lock up front. A deferred transaction that reads first fails with
            // SQLITE_BUSY when another connection writes before it does, and never waits.
            conn.set_transaction_behavior(TransactionBehavior::Immediate);
            conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
            if i == 0 {
                conn.pragma_update(None, "journal_mode", "WAL")?;
                conn.execute_batch(SCHEMA).context("creating schema")?;
            }
            conns.push(Mutex::new(conn));
        }
        Ok(Db {
            inner: Arc::new(Pool {
                conns,
                next: AtomicUsize::new(0),
            }),
        })
    }

    /// Runs `f` with a connection on a blocking thread.
    pub async fn call<T, F>(&self, f: F) -> Result<T, ApiError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, ApiError> + Send + 'static,
    {
        let pool = self.inner.clone();
        tokio::task::spawn_blocking(move || f(&mut pool.acquire()))
            .await
            .map_err(|e| ApiError::internal(anyhow::anyhow!("database task failed: {e}")))?
    }
}

impl Pool {
    fn acquire(&self) -> MutexGuard<'_, Connection> {
        let n = self.conns.len();
        let start = self.next.fetch_add(1, Ordering::Relaxed);
        for i in 0..n {
            if let Ok(guard) = self.conns[(start + i) % n].try_lock() {
                return guard;
            }
        }
        // A panic while holding a connection leaves SQLite itself consistent, so poisoning is ignored.
        self.conns[start % n]
            .lock()
            .unwrap_or_else(|p| p.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read followed by a write must survive another connection writing in between. A deferred
    /// transaction fails at once there, whatever the busy timeout.
    #[test]
    fn a_transaction_that_reads_then_writes_waits_its_turn() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db"), 2).unwrap();
        let add = |conn: &Connection, id: &str| {
            conn.execute("INSERT INTO users(id) VALUES (?1)", [id])
                .map(drop)
        };
        let mut first = db.inner.acquire();
        std::thread::scope(|threads| {
            let tx = first.transaction().unwrap();
            let users: i64 = tx
                .query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))
                .unwrap();
            assert_eq!(users, 0);
            let other = threads.spawn(|| add(&db.inner.acquire(), "other"));
            std::thread::sleep(Duration::from_millis(100));
            add(&tx, "mine").unwrap();
            tx.commit().unwrap();
            other.join().unwrap().unwrap();
        });
    }
}
