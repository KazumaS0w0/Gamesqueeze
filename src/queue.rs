use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex},
};

// Only the order of pending slots is shared. The worker exclusively owns the plans.
struct Slots {
    ids: Vec<usize>,
    claimed: usize,
}
pub struct Order(Arc<Mutex<Slots>>);
impl Order {
    pub fn shift(&self, index: usize, delta: i32) -> bool {
        let mut slots = self.0.lock().unwrap();
        let Some(to) = index.checked_add_signed(delta as isize) else {
            return false;
        };
        if !matches!(delta, -1 | 1)
            || index.min(to) < slots.claimed.max(1)
            || index.max(to) >= slots.ids.len()
        {
            return false;
        }
        slots.ids.swap(index, to);
        true
    }
}

pub fn schedule<T>(items: Vec<T>) -> (Order, impl Iterator<Item = T> + use<T>) {
    let slots = Arc::new(Mutex::new(Slots {
        ids: (0..items.len()).collect(),
        claimed: 0,
    }));
    let mut items: Vec<_> = items.into_iter().map(Some).collect();
    (
        Order(slots.clone()),
        std::iter::from_fn(move || {
            let mut slots = slots.lock().unwrap();
            let id = *slots.ids.get(slots.claimed)?;
            slots.claimed += 1;
            items[id].take()
        }),
    )
}

#[test]
fn waiting_only() {
    let (order, mut jobs) = schedule(vec![10, 20, 30, 40]);
    assert!(!order.shift(0, 1));
    assert_eq!(jobs.next(), Some(10));
    assert!(!order.shift(1, -1));
    assert!(!order.shift(3, 1));
    assert!(order.shift(2, -1));
    assert_eq!(jobs.next(), Some(30));
    assert!(!order.shift(1, 1));
    assert_eq!(jobs.collect::<Vec<_>>(), [20, 40]);
    assert!(!order.shift(2, 1));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveJobState {
    Pending,
    Preparing,
    Running,
    Deferred,
    Done,
    Failed,
}

#[derive(Clone, Debug)]
pub struct LiveJob {
    pub game_id: String,
    pub title: String,
    pub root: PathBuf,
    pub drive: String,
    pub disk_key: String,
    pub is_hdd: bool,
    pub method: Option<&'static str>,
    pub allow_ds: bool,
    pub state: LiveJobState,
    pub progress: f32,
    pub note: String,
}

#[derive(Default)]
struct LiveQueueInner {
    items: Vec<LiveJob>,
}

/// Dynamic live queue supporting 1-click sequential append while running, per-item cancel,
/// reordering of waiting items, and physical-disk/partition deferral during gaming.
#[derive(Clone, Default)]
pub struct LiveQueue(Arc<Mutex<LiveQueueInner>>);

impl LiveQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn enqueue(&self, job: LiveJob) -> bool {
        let mut inner = self.0.lock().unwrap();
        if inner.items.iter().any(|j| {
            j.game_id == job.game_id
                && !matches!(j.state, LiveJobState::Done | LiveJobState::Failed)
        }) {
            return false;
        }
        // Replace any finished session entry for the same game when user re-queues it
        inner.items.retain(|j| j.game_id != job.game_id);
        // Keep finished items anchored at the bottom of the queue list
        let insert_pos = inner
            .items
            .iter()
            .position(|j| matches!(j.state, LiveJobState::Done | LiveJobState::Failed))
            .unwrap_or(inner.items.len());
        inner.items.insert(insert_pos, job);
        true
    }

    pub fn remove_waiting(&self, game_id: &str) -> bool {
        let mut inner = self.0.lock().unwrap();
        if let Some(pos) = inner.items.iter().position(|j| {
            j.game_id == game_id
                && matches!(j.state, LiveJobState::Pending | LiveJobState::Deferred)
        }) {
            inner.items.remove(pos);
            true
        } else {
            false
        }
    }

    pub fn is_active(&self, game_id: &str) -> bool {
        let inner = self.0.lock().unwrap();
        inner.items.iter().any(|j| {
            j.game_id == game_id
                && matches!(j.state, LiveJobState::Preparing | LiveJobState::Running)
        })
    }

    pub fn can_shift(&self, index: usize, delta: i32) -> bool {
        let inner = self.0.lock().unwrap();
        let Some(to) = index.checked_add_signed(delta as isize) else {
            return false;
        };
        if !matches!(delta, -1 | 1) || index >= inner.items.len() || to >= inner.items.len() {
            return false;
        }
        let can_move =
            |st: LiveJobState| matches!(st, LiveJobState::Pending | LiveJobState::Deferred);
        can_move(inner.items[index].state) && can_move(inner.items[to].state)
    }

    pub fn shift(&self, index: usize, delta: i32) -> bool {
        let mut inner = self.0.lock().unwrap();
        let Some(to) = index.checked_add_signed(delta as isize) else {
            return false;
        };
        if !matches!(delta, -1 | 1) || index >= inner.items.len() || to >= inner.items.len() {
            return false;
        }
        let can_move =
            |st: LiveJobState| matches!(st, LiveJobState::Pending | LiveJobState::Deferred);
        if !can_move(inner.items[index].state) || !can_move(inner.items[to].state) {
            return false;
        }
        inner.items.swap(index, to);
        true
    }

    /// Re-activate deferred jobs whose physical disk is no longer busy, then claim the first
    /// runnable job. Jobs on busy HDDs (or busy SSDs when `defer_ssd` is enabled) are automatically
    /// marked `Deferred` so jobs on other physical drives run immediately without waiting.
    pub fn next_runnable(&self, busy_disks: &HashSet<String>, defer_ssd: bool) -> Option<LiveJob> {
        let mut inner = self.0.lock().unwrap();
        let disk_blocked = |j: &LiveJob| -> bool {
            !j.disk_key.is_empty() && busy_disks.contains(&j.disk_key) && (j.is_hdd || defer_ssd)
        };
        for j in &mut inner.items {
            if j.state == LiveJobState::Deferred && !disk_blocked(j) {
                j.state = LiveJobState::Pending;
                j.note.clear();
            }
        }
        for j in &mut inner.items {
            if j.state != LiveJobState::Pending {
                continue;
            }
            if disk_blocked(j) {
                j.state = LiveJobState::Deferred;
                j.note = if crate::metrics::is_english() {
                    format!("Deferred · {} busy (gaming)", j.drive)
                } else {
                    format!("Tunda · {} sibuk (gaming)", j.drive)
                };
                continue;
            }
            j.state = LiveJobState::Preparing;
            j.progress = 0.0;
            j.note.clear();
            return Some(j.clone());
        }
        None
    }

    pub fn mark_running(&self, game_id: &str) {
        let mut inner = self.0.lock().unwrap();
        if let Some(j) = inner.items.iter_mut().find(|j| j.game_id == game_id) {
            j.state = LiveJobState::Running;
        }
    }

    pub fn update_progress(&self, game_id: &str, progress: f32, note: String) {
        let mut inner = self.0.lock().unwrap();
        if let Some(j) = inner.items.iter_mut().find(|j| j.game_id == game_id) {
            j.progress = progress.clamp(0.0, 1.0);
            j.note = note;
        }
    }

    pub fn defer_job(&self, game_id: &str, reason: String) {
        let mut inner = self.0.lock().unwrap();
        if let Some(j) = inner.items.iter_mut().find(|j| j.game_id == game_id) {
            j.state = LiveJobState::Deferred;
            j.progress = 0.0;
            j.note = reason;
        }
    }

    pub fn mark_done(&self, game_id: &str, summary: String) {
        let mut inner = self.0.lock().unwrap();
        if let Some(pos) = inner.items.iter().position(|j| j.game_id == game_id) {
            let mut item = inner.items.remove(pos);
            item.state = LiveJobState::Done;
            item.progress = 1.0;
            item.note = summary;
            inner.items.push(item);
        }
    }

    pub fn mark_failed(&self, game_id: &str, reason: String) {
        let mut inner = self.0.lock().unwrap();
        if let Some(pos) = inner.items.iter().position(|j| j.game_id == game_id) {
            let mut item = inner.items.remove(pos);
            item.state = LiveJobState::Failed;
            item.note = reason;
            inner.items.push(item);
        }
    }

    pub fn clear_finished(&self) -> usize {
        let mut inner = self.0.lock().unwrap();
        let before = inner.items.len();
        inner
            .items
            .retain(|j| !matches!(j.state, LiveJobState::Done | LiveJobState::Failed));
        before - inner.items.len()
    }

    #[allow(dead_code)]
    pub fn finish_job(&self, game_id: &str) {
        let mut inner = self.0.lock().unwrap();
        inner.items.retain(|j| j.game_id != game_id);
    }

    pub fn clear_waiting(&self) {
        let mut inner = self.0.lock().unwrap();
        inner.items.retain(|j| {
            matches!(
                j.state,
                LiveJobState::Preparing
                    | LiveJobState::Running
                    | LiveJobState::Done
                    | LiveJobState::Failed
            )
        });
    }

    pub fn active_count(&self) -> usize {
        self.0
            .lock()
            .unwrap()
            .items
            .iter()
            .filter(|j| !matches!(j.state, LiveJobState::Done | LiveJobState::Failed))
            .count()
    }

    pub fn finished_count(&self) -> usize {
        self.0
            .lock()
            .unwrap()
            .items
            .iter()
            .filter(|j| matches!(j.state, LiveJobState::Done | LiveJobState::Failed))
            .count()
    }

    pub fn has_deferred(&self) -> bool {
        self.0
            .lock()
            .unwrap()
            .items
            .iter()
            .any(|j| j.state == LiveJobState::Deferred)
    }

    #[allow(dead_code)]
    pub fn is_empty(&self) -> bool {
        self.0.lock().unwrap().items.is_empty()
    }

    pub fn snapshot(&self) -> Vec<LiveJob> {
        self.0.lock().unwrap().items.clone()
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;

    fn mk(id: &str, drive: &str, disk_key: &str, is_hdd: bool) -> LiveJob {
        LiveJob {
            game_id: id.into(),
            title: id.into(),
            root: PathBuf::from(format!(r"{drive}\Games\{id}")),
            drive: drive.into(),
            disk_key: disk_key.into(),
            is_hdd,
            method: Some("LZX"),
            allow_ds: false,
            state: LiveJobState::Pending,
            progress: 0.0,
            note: String::new(),
        }
    }

    #[test]
    fn live_queue_enqueue_remove_reorder() {
        let q = LiveQueue::new();
        assert!(q.enqueue(mk("a", "C:", "disk:7:0", false)));
        assert!(!q.enqueue(mk("a", "C:", "disk:7:0", false))); // dedup
        assert!(q.enqueue(mk("b", "D:", "disk:7:1", true)));
        assert!(q.enqueue(mk("c", "E:", "disk:7:2", false)));

        let first = q.next_runnable(&HashSet::new(), false).unwrap();
        assert_eq!(first.game_id, "a");
        q.mark_running("a");

        // Cannot swap with running index 0, can swap waiting 1 <-> 2
        assert!(!q.shift(1, -1));
        assert!(q.shift(2, -1));
        assert!(q.remove_waiting("b"));
        assert!(!q.remove_waiting("a")); // running cannot be removed directly

        let snap = q.snapshot();
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0].game_id, "a");
        assert_eq!(snap[1].game_id, "c");
    }

    #[test]
    fn same_physical_disk_partitions_share_deferral_and_requeue() {
        let q = LiveQueue::new();
        // D: and E: are two partitions on the SAME physical HDD (disk:7:1).
        // F: is a separate SSD (disk:7:2).
        q.enqueue(mk("game_d", "D:", "disk:7:1", true));
        q.enqueue(mk("game_e", "E:", "disk:7:1", true));
        q.enqueue(mk("game_f", "F:", "disk:7:2", false));

        // User is playing a game on D: -> physical disk:7:1 is busy!
        let mut busy = HashSet::new();
        busy.insert("disk:7:1".into());

        // Both D: and E: are deferred; F: on other storage runs immediately!
        let picked = q.next_runnable(&busy, false).unwrap();
        assert_eq!(picked.game_id, "game_f");
        assert!(q.has_deferred());
        let snap = q.snapshot();
        assert_eq!(snap[0].state, LiveJobState::Deferred);
        assert_eq!(snap[1].state, LiveJobState::Deferred);
        assert_eq!(snap[2].state, LiveJobState::Preparing);

        q.finish_job("game_f");
        // Still gaming on disk:7:1 -> nothing runnable yet
        assert!(q.next_runnable(&busy, false).is_none());

        // Game closes -> busy set empty -> D: and E: automatically re-activate & run!
        let empty = HashSet::new();
        let next_d = q.next_runnable(&empty, false).unwrap();
        assert_eq!(next_d.game_id, "game_d");
        q.finish_job("game_d");
        let next_e = q.next_runnable(&empty, false).unwrap();
        assert_eq!(next_e.game_id, "game_e");
    }

    #[test]
    fn ssd_deferral_is_optional_toggle() {
        let q = LiveQueue::new();
        q.enqueue(mk("ssd_game", "C:", "disk:7:0", false));
        let mut busy = HashSet::new();
        busy.insert("disk:7:0".into());

        // When defer_ssd == true -> defers SSD too
        assert!(q.next_runnable(&busy, true).is_none());
        assert!(q.has_deferred());

        // When defer_ssd == false (default) -> SSD runs immediately
        let picked = q.next_runnable(&busy, false).unwrap();
        assert_eq!(picked.game_id, "ssd_game");
    }

    #[test]
    fn live_queue_done_history_and_clear_finished() {
        let q = LiveQueue::new();
        assert!(q.enqueue(mk("a", "D:", "disk:7:1", false)));
        assert!(q.enqueue(mk("b", "D:", "disk:7:1", false)));
        let _ = q.next_runnable(&HashSet::new(), false).unwrap();
        q.mark_running("a");
        q.mark_done("a", "Hemat 4,2 GiB".into());
        assert_eq!(q.active_count(), 1);
        assert_eq!(q.finished_count(), 1);
        // Finished item moves to bottom; re-enqueueing same game replaces its finished entry
        let snap = q.snapshot();
        assert_eq!(snap[0].game_id, "b");
        assert_eq!(snap[1].game_id, "a");
        assert_eq!(snap[1].state, LiveJobState::Done);
        assert!(q.enqueue(mk("a", "D:", "disk:7:1", false)));
        assert_eq!(q.active_count(), 2);
        assert_eq!(q.finished_count(), 0);
        q.mark_failed("b", "File terkunci".into());
        assert_eq!(q.finished_count(), 1);
        assert_eq!(q.clear_finished(), 1);
        assert_eq!(q.finished_count(), 0);
    }

    #[test]
    fn live_queue_reorder_with_deferred_at_zero() {
        let q = LiveQueue::new();
        q.enqueue(mk("d1", "D:", "disk:7:1", true));
        q.enqueue(mk("d2", "D:", "disk:7:1", true));
        q.enqueue(mk("s1", "C:", "disk:7:0", false));
        q.enqueue(mk("s2", "C:", "disk:7:0", false));
        let mut busy = HashSet::new();
        busy.insert("disk:7:1".into());
        let picked = q.next_runnable(&busy, false).unwrap();
        assert_eq!(picked.game_id, "s1");
        q.mark_running("s1");
        // Deferred items at index 0 & 1 can swap with each other, but NOT with running index 2
        assert!(q.can_shift(0, 1));
        assert!(q.can_shift(1, -1));
        assert!(!q.can_shift(1, 1));
        assert!(!q.can_shift(2, -1));
        assert!(!q.can_shift(3, -1));
        assert!(q.shift(0, 1));
        assert_eq!(q.snapshot()[0].game_id, "d2");
        assert_eq!(q.snapshot()[1].game_id, "d1");
    }
}
