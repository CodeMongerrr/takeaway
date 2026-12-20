//! Locked notes open to meeting work. Capture, transcript, chat and participant
//! changes go through once a locked note is revealed, so the app lock (`application::lock`) opens
//! revealed notes here; the runtime's SQL keeps refusing every other locked note.

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Condvar, LazyLock, Mutex, PoisonError},
};

use serde_json::Value;

#[derive(Default)]
struct State {
    open: BTreeSet<String>,
    active_writes: HashMap<String, usize>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));
static WRITES_DRAINED: Condvar = Condvar::new();

/// Keeps a revealed locked note open until a guarded database write finishes. Closing the note
/// waits for this small critical section so a write cannot use a stale reveal snapshot.
pub struct WritePermit(String);

impl Drop for WritePermit {
    fn drop(&mut self) {
        let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(active) = state.active_writes.get_mut(&self.0) {
            *active -= 1;
            if *active == 0 {
                state.active_writes.remove(&self.0);
                WRITES_DRAINED.notify_all();
            }
        }
    }
}

pub fn open(session: &str) {
    STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .open
        .insert(session.to_owned());
}

pub fn close(session: &str) {
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    while state
        .active_writes
        .get(session)
        .copied()
        .unwrap_or_default()
        > 0
    {
        state = WRITES_DRAINED
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner);
    }
    state.open.remove(session);
}

/// Captures the reveal parameter and its permit under one lock so a simultaneous reveal or close
/// cannot leave a write with stale access and no permit.
pub fn write_access(session: &str) -> (Option<WritePermit>, Value) {
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let permit = if state.open.contains(session) {
        *state.active_writes.entry(session.to_owned()).or_default() += 1;
        Some(WritePermit(session.to_owned()))
    } else {
        None
    };
    let open = Value::String(serde_json::to_string(&state.open).unwrap_or_else(|_| "[]".into()));
    (permit, open)
}

/// The open notes, bound to a `locked = 0 OR id IN (SELECT value FROM json_each(?))` predicate.
pub fn param() -> Value {
    let state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    Value::String(serde_json::to_string(&state.open).unwrap_or_else(|_| "[]".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};

    #[test]
    fn closing_a_revealed_note_waits_for_its_guarded_write() {
        let session = format!("access-write-{}", uuid::Uuid::new_v4());
        open(&session);
        let (permit, captured_open) = write_access(&session);
        let permit = permit.expect("revealed notes allow guarded writes");
        assert!(captured_open.as_str().unwrap().contains(&session));
        let (closed_tx, closed_rx) = mpsc::channel();
        let closing_session = session.clone();
        let closer = thread::spawn(move || {
            close(&closing_session);
            closed_tx.send(()).unwrap();
        });

        assert!(closed_rx.recv_timeout(Duration::from_millis(20)).is_err());
        drop(permit);
        closed_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        closer.join().unwrap();
        assert!(!param().as_str().unwrap().contains(&session));
    }
}
