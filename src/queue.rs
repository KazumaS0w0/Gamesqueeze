use std::sync::{Arc, Mutex};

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
