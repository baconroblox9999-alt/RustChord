use crate::model::Track;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepeatMode { Off, All, One }
impl Default for RepeatMode { fn default() -> Self { Self::Off } }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum QueueTier {
    /// Explicit user queue ("Play next / Add to queue").
    Explicit,
    /// Rest of the album/playlist/radio the explicit items were launched from.
    Context { label: String },
}

/// Playback queue: 1.8 desktop semantics carried to 1.10.1 behaviour.
/// - `next()` from notification/headset/Android-Auto == in-app next (1.10.1)
/// - repeat-all never crossfades a song into itself (1.10.1)
/// - history replays don't re-queue (1.10)
/// - bounded window: callers may page-load; the cursor never needs the whole list
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Queue {
    pub tracks: Vec<Track>,
    pub tier: QueueTier,
    pub current: Option<usize>,
    pub shuffle: bool,
    pub repeat: RepeatMode,
    pub history: Vec<usize>,
    /// Order indices when shuffled (indices into tracks), else identity.
    pub play_order: Vec<usize>,
    /// Upcoming explicit items inserted at cursor+1, kept aside from party queue.
    pub party_upcoming: Vec<Track>,
    /// Set when current came from history (so next does not re-append it).
    pub current_from_history: bool,
    seed: u64,
}

impl Queue {
    pub fn new(tracks: Vec<Track>, tier: QueueTier) -> Self {
        let n = tracks.len();
        Self { tracks, tier, current: n.checked_sub(1).filter(|_| false).or(if n > 0 { Some(0) } else { None }),
            shuffle: false, repeat: RepeatMode::Off, history: vec![], play_order: (0..n).collect(),
            party_upcoming: vec![], current_from_history: false, seed: 0xB17C40D }
    }
    pub fn set_shuffle(&mut self, on: bool, reseed: u64) {
        // 1.8.1: shuffle reseeds every time it is toggled on.
        self.shuffle = on;
        if self.seed == 0 { self.seed = 0x9E3779B97F4A7C15 ^ reseed; } else { self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(reseed ^ 0xA0761D6478BD642F); }
        self.rebuild_order();
    }
    fn rebuild_order(&mut self) {
        let n = self.tracks.len();
        self.play_order = (0..n).collect();
        if self.shuffle && n > 1 {
            let mut s = self.seed.max(1);
            let mut rnd = move || { s ^= s << 13; s ^= s >> 7; s ^= s << 17; s };
            for i in (1..n).rev() {
                let j = (rnd() % ((i + 1) as u64)) as usize;
                self.play_order.swap(i, j);
            }
            // Keep current track first in the shuffled order.
            if let Some(cur) = self.current {
                if let Some(pos) = self.play_order.iter().position(|&x| x == cur) {
                    self.play_order.remove(pos);
                    self.play_order.insert(0, cur);
                }
            }
        }
    }
    pub fn current_track(&self) -> Option<&Track> { self.current.and_then(|i| self.tracks.get(i)) }

    fn order_pos(&self) -> Option<usize> {
        let cur = self.current?;
        self.play_order.iter().position(|&x| x == cur)
    }

    /// Advance. `step` +1 next / -1 previous. Returns the new current track.
    /// History pushes the outgoing track unless it came from history (1.10).
    pub fn advance(&mut self, step: i32) -> Option<&Track> {
        let pos = self.order_pos()?;
        let len = self.play_order.len() as i32;
        let mut np = pos as i32 + step;
        if np < 0 || np >= len {
            if step > 0 && self.repeat == RepeatMode::All && len > 1 {
                np = 0; // wrap (never into itself: len>1 guaranteed)
            } else if step < 0 && self.repeat == RepeatMode::All && len > 1 {
                np = len - 1;
            } else { return None; }
        }
        if !self.current_from_history {
            if let Some(c) = self.current { self.history.push(c); }
        }
        self.current = Some(self.play_order[np as usize]);
        self.current_from_history = false;
        self.current_track()
    }

    pub fn next(&mut self) -> Option<&Track> { self.advance(1) }
    pub fn previous(&mut self) -> Option<&Track> {
        if self.current_from_history { return self.advance(-1); }
        self.advance(-1)
    }
    /// Repeat-one is handled by caller replaying current; this reports whether to.
    pub fn should_repeat_one(&self) -> bool { self.repeat == RepeatMode::One }

    /// Insert explicit items right after current ("Play next"), preserving order.
    pub fn play_next(&mut self, items: Vec<Track>) {
        let at = self.current.map(|c| c + 1).unwrap_or(0);
        for (i, t) in items.into_iter().enumerate() { self.tracks.insert(at + i, t); }
        self.rebuild_order_preserving_cursor();
    }
    pub fn add_to_queue_end(&mut self, items: Vec<Track>) {
        self.tracks.extend(items);
        self.rebuild_order_preserving_cursor();
    }
    fn rebuild_order_preserving_cursor(&mut self) {
        // Identity order when not shuffled; recompute shuffled order but keep
        // the current track pinned first (matches upstream reseeding rules:
        // editing the queue does not reseed shuffle).
        let cur = self.current;
        let keep_seed = self.seed;
        self.seed = keep_seed;
        self.play_order = (0..self.tracks.len()).collect();
        if self.shuffle && self.tracks.len() > 1 {
            let mut s = self.seed.max(1);
            let mut rnd = move || { s ^= s << 13; s ^= s >> 7; s ^= s << 17; s };
            for i in (1..self.tracks.len()).rev() {
                let j = (rnd() % ((i + 1) as u64)) as usize;
                self.play_order.swap(i, j);
            }
        }
        if let (Some(cur), Some(pos)) = (cur, cur.and_then(|c| self.play_order.iter().position(|&x| x == c))) {
            self.play_order.remove(pos); self.play_order.insert(0, cur);
        }
    }

    /// Remove by indices (multi-select). Cursor is repaired to the nearest survivor.
    pub fn remove_indices(&mut self, mut idx: Vec<usize>) -> usize {
        idx.sort_unstable(); idx.dedup();
        let before = self.tracks.len();
        let cur = self.current;
        let mut removed_before_cur = 0usize;
        for &i in idx.iter().rev() {
            if i < self.tracks.len() {
                self.tracks.remove(i);
                if Some(i) < cur { removed_before_cur += 1; }
            }
        }
        self.current = match cur {
            Some(c) if idx.contains(&c) => {
                if self.tracks.is_empty() { None }
                else { Some(c.min(self.tracks.len() - 1)) }
            }
            Some(c) => Some(c - removed_before_cur),
            None => None,
        };
        self.play_order = (0..self.tracks.len()).collect();
        if self.shuffle { self.rebuild_order_preserving_cursor(); }
        before - self.tracks.len()
    }

    /// AutoPlay top-up (1.9): when edits shorten the remaining queue, append
    /// generated items so at least `min_remaining` tracks stay ahead.
    pub fn ensure_remaining(&mut self, min_remaining: usize, mut gen: Vec<Track>) -> usize {
        let remaining = match (self.current, self.tracks.len().checked_sub(1)) {
            (Some(c), Some(last)) => last.saturating_sub(c),
            _ => 0,
        };
        if remaining >= min_remaining { return 0; }
        let need = min_remaining - remaining;
        let take = need.min(gen.len());
        let extra: Vec<Track> = gen.drain(..take).collect();
        let added = extra.len();
        self.tracks.extend(extra);
        self.play_order = (0..self.tracks.len()).collect();
        added
    }

    pub fn undo_history(&mut self) -> Option<&Track> {
        let prev = self.history.pop()?;
        self.current = Some(prev);
        self.current_from_history = true;
        self.current_track()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(id: &str) -> Track { Track::new(id, id, "a") }
    #[test]
    fn next_prev_and_history() {
        let mut q = Queue::new(vec![t("a"), t("b"), t("c")], QueueTier::Explicit);
        assert_eq!(q.current_track().unwrap().id, "a");
        assert_eq!(q.next().unwrap().id, "b");
        assert_eq!(q.next().unwrap().id, "c");
        assert!(q.next().is_none());
        assert_eq!(q.previous().unwrap().id, "b");
    }
    #[test]
    fn repeat_all_wraps_not_into_itself() {
        let mut q = Queue::new(vec![t("a"), t("b")], QueueTier::Context { label: "p".into() });
        q.repeat = RepeatMode::All;
        q.next();
        assert_eq!(q.next().unwrap().id, "a");
    }
    #[test]
    fn shuffle_reseeds_and_keeps_current_first() {
        let mut q = Queue::new((0..8).map(|i| t(&format!("t{i}"))).collect(), QueueTier::Explicit);
        q.set_shuffle(true, 42);
        let first_order = q.play_order.clone();
        q.set_shuffle(true, 43);
        assert_ne!(first_order, q.play_order, "reseed must change order");
        assert_eq!(q.play_order[0], 0, "current stays first");
        let sorted: Vec<usize> = { let mut v = q.play_order.clone(); v.sort(); v };
        assert_eq!(sorted, (0..8usize).collect::<Vec<_>>());
    }
    #[test]
    fn play_next_inserts_after_current_and_remove_repairs() {
        let mut q = Queue::new(vec![t("a"), t("b")], QueueTier::Explicit);
        q.play_next(vec![t("x")]);
        assert_eq!(q.tracks[1].id, "x");
        q.current = Some(2);
        let removed = q.remove_indices(vec![2]);
        assert_eq!(removed, 1);
        assert_eq!(q.current_track().unwrap().id, "x");
    }
    #[test]
    fn autoplay_topup() {
        let mut q = Queue::new(vec![t("a")], QueueTier::Explicit);
        assert_eq!(q.ensure_remaining(3, vec![t("b"), t("c"), t("d"), t("e")]), 3);
        assert_eq!(q.tracks.len(), 4);
    }
    #[test]
    fn history_replay_does_not_requeue() {
        let mut q = Queue::new(vec![t("a"), t("b"), t("c")], QueueTier::Explicit);
        q.next(); q.next(); // history a,b ; current c
        q.undo_history();
        assert_eq!(q.current_track().unwrap().id, "b");
        let hist_len = q.history.len();
        q.next(); // from history: must not push b again
        assert_eq!(q.history.len(), hist_len);
    }
}
