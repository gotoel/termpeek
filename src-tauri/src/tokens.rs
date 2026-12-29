//! Rust-minted, single-use, expiring tokens that stand in for local paths
//! (ipc.md "Files" and "Import"). The frontend only ever sees the token; the
//! value (paths, parsed previews) never leaves Rust (docs/security-requirements.md S13, S14).
//!
//! Each token belongs to the window that created it, so another window cannot
//! redeem it. Unknown, expired, foreign and already-used tokens all fail with
//! the same `notFound`.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::ipc::{AppError, AppResult};

/// Most live tokens per table; the oldest is evicted beyond this.
pub const MAX_TOKENS: usize = 64;

struct Entry<T> {
    owner: String,
    created: Instant,
    seq: u64,
    value: T,
}

pub struct TokenTable<T> {
    what: &'static str,
    ttl: Duration,
    seq: std::sync::atomic::AtomicU64,
    inner: Mutex<HashMap<Uuid, Entry<T>>>,
}

impl<T> TokenTable<T> {
    /// `what` names the token in error messages ("file selection", "import file").
    pub fn new(what: &'static str, ttl: Duration) -> Self {
        Self {
            what,
            ttl,
            seq: std::sync::atomic::AtomicU64::new(0),
            inner: Mutex::new(HashMap::new()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Uuid, Entry<T>>> {
        // Entries are inserted/removed whole, so a poisoned map is still consistent.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn purge(&self, map: &mut HashMap<Uuid, Entry<T>>) {
        let ttl = self.ttl;
        map.retain(|_, e| e.created.elapsed() < ttl);
    }

    fn missing(&self) -> AppError {
        AppError::new(
            crate::ipc::ErrorCode::NotFound,
            format!(
                "The {} has expired or was already used; choose it again.",
                self.what
            ),
        )
    }

    /// Stores `value` and returns its new token.
    pub fn insert(&self, owner: &str, value: T) -> Uuid {
        let mut map = self.lock();
        self.purge(&mut map);
        while map.len() >= MAX_TOKENS {
            let oldest = map.iter().min_by_key(|(_, e)| e.seq).map(|(k, _)| *k);
            match oldest {
                Some(k) => {
                    map.remove(&k);
                }
                None => break,
            }
        }
        let id = Uuid::new_v4();
        map.insert(
            id,
            Entry {
                owner: owner.to_string(),
                created: Instant::now(),
                seq: self.seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
                value,
            },
        );
        id
    }

    /// Redeems a token: returns its value and forgets it (single use).
    pub fn take(&self, owner: &str, id: &Uuid) -> AppResult<T> {
        let mut map = self.lock();
        self.purge(&mut map);
        match map.get(id) {
            Some(e) if e.owner == owner => {}
            _ => return Err(self.missing()),
        }
        map.remove(id)
            .map(|e| e.value)
            .ok_or_else(|| self.missing())
    }

    /// Runs `f` on a live token's value without redeeming it.
    pub fn with<R>(&self, owner: &str, id: &Uuid, f: impl FnOnce(&mut T) -> R) -> AppResult<R> {
        let mut map = self.lock();
        self.purge(&mut map);
        match map.get_mut(id) {
            Some(e) if e.owner == owner => Ok(f(&mut e.value)),
            _ => Err(self.missing()),
        }
    }

    /// Drops every token of a window (window closed).
    pub fn forget_owner(&self, owner: &str) {
        self.lock().retain(|_, e| e.owner != owner);
    }

    pub fn len(&self) -> usize {
        let mut map = self.lock();
        self.purge(&mut map);
        map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::ErrorCode;

    #[test]
    fn single_use() {
        let t = TokenTable::new("thing", Duration::from_secs(60));
        let id = t.insert("main", 7);
        assert_eq!(t.with("main", &id, |v| *v).unwrap(), 7);
        assert_eq!(t.take("main", &id).unwrap(), 7);
        assert_eq!(t.take("main", &id).unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(
            t.with("main", &id, |v| *v).unwrap_err().code,
            ErrorCode::NotFound
        );
    }

    #[test]
    fn expires() {
        let t = TokenTable::new("thing", Duration::from_millis(30));
        let id = t.insert("main", 1);
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(t.take("main", &id).unwrap_err().code, ErrorCode::NotFound);
        assert!(t.is_empty());
    }

    #[test]
    fn foreign_window_and_unknown_tokens_fail_the_same_way() {
        let t = TokenTable::new("thing", Duration::from_secs(60));
        let id = t.insert("main", 1);
        let e = t.take("other", &id).unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert_eq!(
            t.take("main", &Uuid::new_v4()).unwrap_err().message,
            e.message
        );
        // The foreign attempt did not burn it.
        assert_eq!(t.take("main", &id).unwrap(), 1);
    }

    #[test]
    fn bounded_and_forget_owner() {
        let t = TokenTable::new("thing", Duration::from_secs(60));
        let first = t.insert("main", 0);
        for i in 1..=MAX_TOKENS {
            t.insert("main", i);
        }
        assert_eq!(t.len(), MAX_TOKENS);
        assert!(t.take("main", &first).is_err(), "oldest evicted");
        t.insert("other", 99);
        t.forget_owner("main");
        assert_eq!(t.len(), 1);
    }
}
