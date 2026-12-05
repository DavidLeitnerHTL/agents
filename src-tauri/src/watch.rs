//! Keeps the last good snapshot and tells the window when a new one arrives.

use crate::snapshot;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct Store {
    path: PathBuf,
    last_good: Mutex<Option<Value>>,
}

impl Store {
    pub fn new(path: PathBuf) -> Self {
        Self { path, last_good: Mutex::new(None) }
    }

    pub fn last_good(&self) -> Option<Value> {
        self.last_good.lock().unwrap().clone()
    }

    /// Re-reads the file. Returns the snapshot only when it is valid and differs from the last good one;
    /// a missing, half-written or foreign file leaves the last good snapshot in place.
    pub fn refresh(&self) -> Option<Value> {
        let fresh = snapshot::read(&self.path).ok()?;
        let mut last = self.last_good.lock().unwrap();
        if last.as_ref() == Some(&fresh) {
            return None;
        }
        *last = Some(fresh.clone());
        Some(fresh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::tests::temp_file;

    #[test]
    fn keeps_last_good_on_corrupt() {
        let path = temp_file("agents.json");
        let store = Store::new(path.clone());
        std::fs::write(&path, "{\"schema\":1,\"queue\":1}").unwrap();
        assert_eq!(store.refresh().unwrap()["queue"], 1);
        std::fs::write(&path, "{\"sche").unwrap();
        assert_eq!(store.refresh(), None);
        assert_eq!(store.last_good().unwrap()["queue"], 1);
    }

    #[test]
    fn unchanged_snapshot_is_not_reported_again() {
        let path = temp_file("agents.json");
        let store = Store::new(path.clone());
        std::fs::write(&path, "{\"schema\":1}").unwrap();
        assert!(store.refresh().is_some());
        assert_eq!(store.refresh(), None);
    }
}
