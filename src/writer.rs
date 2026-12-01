//! Off-request-path database writer. Request logs, usage counters and affinity pins are
//! queued and written by one dedicated thread in batched transactions, so a request never
//! waits on SQLite. Admin reads call `flush()` first, so dashboards stay exact.

use crate::db::Db;
use crate::logbus::LogBus;
use rusqlite::params;
use serde_json::Value;
use std::sync::mpsc;
use std::sync::Arc;

pub struct LogRec {
    pub ts: i64,
    pub pool_id: i64,
    pub gw_key_id: i64,
    pub key_id: Option<i64>,
    pub model: String,
    pub status: u16,
    pub upstream_status: u16,
    pub input: i64,
    pub output: i64,
    pub cached: i64,
    pub cache_write: i64,
    pub duration_ms: i64,
    pub error: String,
    /// live-log event; `id` is filled in after the insert
    pub event: Value,
}

enum Op {
    Log(Box<LogRec>),
    Pin { hash: String, key_id: i64, ts: i64 },
    Flush(tokio::sync::oneshot::Sender<()>),
}

#[derive(Clone)]
pub struct Writer {
    tx: mpsc::Sender<Op>,
}

const MAX_BATCH: usize = 1000;

impl Writer {
    pub fn start(db: Arc<Db>, bus: LogBus) -> Writer {
        let (tx, rx) = mpsc::channel::<Op>();
        std::thread::Builder::new()
            .name("db-writer".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut batch = vec![first];
                    while batch.len() < MAX_BATCH {
                        match rx.try_recv() {
                            Ok(op) => batch.push(op),
                            Err(_) => break,
                        }
                    }
                    write_batch(&db, &bus, batch);
                }
            })
            .expect("spawn db-writer");
        Writer { tx }
    }

    pub fn log(&self, rec: LogRec) {
        let _ = self.tx.send(Op::Log(Box::new(rec)));
    }

    pub fn pin(&self, hash: String, key_id: i64, ts: i64) {
        let _ = self.tx.send(Op::Pin { hash, key_id, ts });
    }

    /// Wait until everything queued so far is in the database.
    pub async fn flush(&self) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if self.tx.send(Op::Flush(tx)).is_ok() {
            let _ = rx.await;
        }
    }

    /// Blocking flush for shutdown paths outside the runtime's async context.
    pub fn flush_blocking(&self) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        if self.tx.send(Op::Flush(tx)).is_ok() {
            let _ = rx.blocking_recv();
        }
    }
}

fn write_batch(db: &Db, bus: &LogBus, batch: Vec<Op>) {
    let mut flushes = vec![];
    let mut events = vec![];
    let res = db.with(|c| {
        let tx = c.unchecked_transaction()?;
        for op in batch {
            match op {
                Op::Log(r) => {
                    tx.prepare_cached(
                        "INSERT INTO request_log (ts, pool_id, gw_key_id, upstream_key_id, model, status, upstream_status, input_tokens, output_tokens, cached_tokens, cache_write_tokens, duration_ms, error)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )?
                    .execute(params![r.ts, r.pool_id, r.gw_key_id, r.key_id, r.model, r.status, r.upstream_status, r.input, r.output, r.cached, r.cache_write, r.duration_ms, r.error])?;
                    let id = tx.last_insert_rowid();
                    if let Some(k) = r.key_id {
                        tx.prepare_cached(
                            "UPDATE upstream_keys SET total_requests = total_requests + 1, total_input_tokens = total_input_tokens + ?,
                               total_output_tokens = total_output_tokens + ?, total_cached_tokens = total_cached_tokens + ?, last_used_at = ? WHERE id = ?",
                        )?
                        .execute(params![r.input, r.output, r.cached, r.ts, k])?;
                    }
                    tx.prepare_cached("UPDATE gateway_keys SET total_requests = total_requests + 1 WHERE id = ?")?.execute([r.gw_key_id])?;
                    let mut ev = r.event;
                    ev["id"] = Value::from(id);
                    events.push(ev);
                }
                Op::Pin { hash, key_id, ts } => {
                    tx.prepare_cached(
                        "INSERT INTO sessions (hash, key_id, last_used_at, created_at) VALUES (?, ?, ?, ?)
                         ON CONFLICT(hash) DO UPDATE SET key_id = excluded.key_id, last_used_at = excluded.last_used_at",
                    )?
                    .execute(params![hash, key_id, ts, ts])?;
                }
                Op::Flush(f) => flushes.push(f),
            }
        }
        tx.commit()
    });
    if let Err(e) = res {
        tracing::warn!("db-writer: batch gagal: {e}");
    }
    for ev in events {
        bus.publish(ev);
    }
    for f in flushes {
        let _ = f.send(());
    }
}
