use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DlState { Queued, Downloading, Paused, Done, Failed, StorageFull }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadItem {
    pub id: String,
    pub title: String,
    pub url: String,
    pub dest_path: String,
    pub state: DlState,
    pub bytes_done: u64,
    pub bytes_total: u64, // 0 = unknown
    pub attempts: u32,
    #[serde(default)]
    pub error: String,
}

/// Download queue with 1.10.1 semantics:
/// - queued downloads survive app close (state is plain serializable data;
///   the UI persists it and calls `resume_pending` on start)
/// - a partial file whose size/hash does not match restarts cleanly from 0
///   instead of appending to corruption
/// - storage-full is reported distinctly
/// - duplicate "tap Download" notifications are deduplicated by id
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DownloadQueue {
    pub items: Vec<DownloadItem>,
}

impl DownloadQueue {
    pub fn enqueue(&mut self, item: DownloadItem) -> bool {
        if self.items.iter().any(|i| i.id == item.id && i.state != DlState::Failed) {
            return false; // already queued/done — dedupe (no duplicate notification)
        }
        self.items.push(item);
        true
    }
    pub fn resume_pending(&mut self) -> usize {
        let mut n = 0;
        for i in self.items.iter_mut() {
            if matches!(i.state, DlState::Queued | DlState::Paused) { i.state = DlState::Queued; n += 1; }
        }
        n
    }
    /// Next downloadable item (oldest queued first).
    pub fn next_queued(&mut self) -> Option<&mut DownloadItem> {
        self.items.iter_mut().find(|i| i.state == DlState::Queued)
    }
    pub fn on_progress(&mut self, id: &str, done: u64, total: u64) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            i.state = DlState::Downloading; i.bytes_done = done;
            if total > 0 { i.bytes_total = total; }
        }
    }
    /// Verify a finished/partial file. Mismatch => restart from scratch (1.10.1).
    pub fn verify_or_restart(&mut self, id: &str, actual_len: u64, expected_len: u64) -> DlState {
        if let Some(i) = self.items.iter_mut().find(|x| x.id == id) {
            if expected_len > 0 && actual_len != expected_len {
                i.state = DlState::Queued;
                i.bytes_done = 0;
                i.attempts += 1;
                i.error = "partial mismatch, restarting cleanly".into();
            } else {
                i.state = DlState::Done; i.bytes_done = actual_len;
                if expected_len > 0 { i.bytes_total = expected_len; }
            }
            return i.state;
        }
        DlState::Failed
    }
    pub fn fail(&mut self, id: &str, msg: &str, storage_full: bool) {
        if let Some(i) = self.items.iter_mut().find(|x| x.id == id) {
            i.state = if storage_full { DlState::StorageFull } else { DlState::Failed };
            i.error = msg.to_string(); i.attempts += 1;
        }
    }
    pub fn cancel(&mut self, id: &str) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.id != id);
        self.items.len() != before
    }
    pub fn retry_failed(&mut self) -> usize {
        let mut n = 0;
        for i in self.items.iter_mut() {
            if i.state == DlState::Failed { i.state = DlState::Queued; i.bytes_done = 0; n += 1; }
        }
        n
    }
    pub fn stats(&self) -> HashMap<String, usize> {
        let mut m = HashMap::new();
        for i in &self.items {
            let k = format!("{:?}", i.state);
            *m.entry(k).or_insert(0) += 1;
        }
        m
    }
    pub fn total_bytes_pending(&self) -> u64 {
        self.items.iter().filter(|i| i.state != DlState::Done)
            .map(|i| i.bytes_total.saturating_sub(i.bytes_done)).sum()
    }
}

/// Byte-budget LRU cache (1.8 DesktopByteBudgetLru + Cached songs folder).
/// Only *played* tracks are inserted by callers; budget 0 = unlimited (1.8).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ByteBudgetCache {
    pub budget_bytes: u64,
    pub entries: Vec<(String, u64)>, // (track_id, size), LRU..MRU
    pub total: u64,
}

impl ByteBudgetCache {
    pub fn new(budget_bytes: u64) -> Self { Self { budget_bytes, entries: vec![], total: 0 } }
    pub fn insert(&mut self, id: &str, size: u64) {
        self.touch_remove(id);
        self.entries.push((id.to_string(), size));
        self.total += size;
        if self.budget_bytes > 0 {
            while self.total > self.budget_bytes && self.entries.len() > 1 {
                let (_, evicted) = self.entries.remove(0);
                self.total -= evicted;
            }
        }
    }
    pub fn touch(&mut self, id: &str) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == id) {
            let e = self.entries.remove(pos);
            self.entries.push(e);
        }
    }
    fn touch_remove(&mut self, id: &str) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == id) {
            let (_, sz) = self.entries.remove(pos);
            self.total -= sz;
        }
    }
    pub fn contains(&self, id: &str) -> bool { self.entries.iter().any(|(k, _)| k == id) }
    pub fn evict_all(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|(k, _)| k != id);
        if self.entries.len() != before { self.recompute(); true } else { false }
    }
    fn recompute(&mut self) { self.total = self.entries.iter().map(|e| e.1).sum(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(id: &str) -> DownloadItem { DownloadItem { id: id.into(), title: id.into(),
        url: "u".into(), dest_path: "p".into(), state: DlState::Queued,
        bytes_done: 0, bytes_total: 100, attempts: 0, error: String::new() } }
    #[test]
    fn dedupe_and_persist_resume() {
        let mut q = DownloadQueue::default();
        assert!(q.enqueue(item("a")));
        assert!(!q.enqueue(item("a")), "duplicate tap Download must dedupe");
        // simulate app restart: serialize/deserialize, resume
        let json = serde_json::to_string(&q).unwrap();
        let mut q2: DownloadQueue = serde_json::from_str(&json).unwrap();
        assert_eq!(q2.resume_pending(), 1);
    }
    #[test]
    fn corrupt_partial_restarts_cleanly() {
        let mut q = DownloadQueue::default();
        q.enqueue(item("a")); q.on_progress("a", 40, 100);
        assert_eq!(q.verify_or_restart("a", 37, 100), DlState::Queued);
        let i = &q.items[0];
        assert_eq!(i.bytes_done, 0); assert_eq!(i.attempts, 1);
        assert_eq!(q.verify_or_restart("a", 100, 100), DlState::Done);
    }
    #[test]
    fn storage_full_is_distinct() {
        let mut q = DownloadQueue::default();
        q.enqueue(item("a")); q.fail("a", "ENOSPC", true);
        assert_eq!(q.items[0].state, DlState::StorageFull);
    }
    #[test]
    fn cache_lru_budget_and_unlimited() {
        let mut c = ByteBudgetCache::new(100);
        c.insert("a", 60); c.insert("b", 60);
        assert!(!c.contains("a"), "LRU evicted");
        assert!(c.contains("b"));
        let mut u = ByteBudgetCache::new(0); // unlimited (1.8)
        for i in 0..50 { u.insert(&format!("t{i}"), 1000); }
        assert_eq!(u.entries.len(), 50);
    }
    #[test]
    fn cache_touch_promotes() {
        let mut c = ByteBudgetCache::new(100);
        c.insert("a", 40); c.insert("b", 40); c.touch("a"); c.insert("c", 40);
        assert!(c.contains("a")); assert!(!c.contains("b"));
    }
}
