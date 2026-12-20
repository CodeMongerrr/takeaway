//! Opening a note must not wait behind writes: it reads on its own read-only connections.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use desktop_runtime::{CancellationToken, Profile, RuntimeHandle};

const OPEN_BUDGET: Duration = Duration::from_millis(100);

#[test]
fn opening_a_note_does_not_wait_behind_a_slow_write() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, ready) = RuntimeHandle::start(Profile {
        database: directory.path().join("open.db"),
    })
    .unwrap();
    futures::executor::block_on(ready.receive()).unwrap();
    let session =
        futures::executor::block_on(runtime.create_note("Weekly sync".into()).unwrap().receive())
            .unwrap();
    let id = session.summary.id.clone();

    // A write that holds the serial database worker for far longer than the budget.
    let finished = Arc::new(AtomicBool::new(false));
    let slow = runtime
        .submit({
            let finished = finished.clone();
            move |_| async move {
                tokio::time::sleep(Duration::from_millis(800)).await;
                finished.store(true, Ordering::SeqCst);
                Ok(())
            }
        })
        .unwrap();
    std::thread::sleep(Duration::from_millis(50));

    let started = Instant::now();
    let opened = futures::executor::block_on(
        runtime
            .open_session(id, CancellationToken::new())
            .unwrap()
            .receive(),
    )
    .unwrap();
    let elapsed = started.elapsed();
    assert_eq!(opened.summary.title.as_ref(), "Weekly sync");
    assert!(
        !finished.load(Ordering::SeqCst),
        "the slow write finished first, so this proves nothing"
    );
    assert!(
        elapsed < OPEN_BUDGET,
        "opening a note took {elapsed:?} behind a write; the budget is {OPEN_BUDGET:?}"
    );

    futures::executor::block_on(slow.receive()).unwrap();
    futures::executor::block_on(runtime.shutdown()).unwrap();
}

#[test]
fn the_read_connections_cannot_write() {
    let directory = tempfile::tempdir().unwrap();
    let (runtime, ready) = RuntimeHandle::start(Profile {
        database: directory.path().join("readonly.db"),
    })
    .unwrap();
    futures::executor::block_on(ready.receive()).unwrap();
    let write = runtime
        .read_open(CancellationToken::new(), |services| async move {
            services
                .executor
                .execute(
                    "INSERT INTO sessions (id, title) VALUES ('x', 'x')".into(),
                    vec![],
                )
                .await
                .map(|_| ())
                .map_err(|error| desktop_runtime::ServiceError::Failed(error.to_string().into()))
        })
        .unwrap();
    assert!(futures::executor::block_on(write.receive()).is_err());
    futures::executor::block_on(runtime.shutdown()).unwrap();
}
