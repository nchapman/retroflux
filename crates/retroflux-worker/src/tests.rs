use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn inline_has_the_same_order_and_reuses_owned_state() {
    let caller = thread::current().id();
    let mut count = 0;
    let mut worker = Worker::new("local", Mode::Inline, move |bytes: &mut Vec<u8>| {
        assert_eq!(thread::current().id(), caller);
        count += 1;
        bytes.push(count);
    });
    assert!(!worker.threaded());
    let buffer = Vec::with_capacity(2);
    let ptr = buffer.as_ptr();
    worker.submit(buffer).unwrap();
    let buffer = worker.receive().unwrap();
    worker.submit(buffer).unwrap();
    worker
        .rest(|second| {
            assert_eq!(second, [1, 2]);
            assert_eq!(second.as_ptr(), ptr);
        })
        .unwrap();
    assert_eq!(worker.pending(), 0);
    assert_eq!(worker.take_wait(), Duration::ZERO);
}

#[test]
fn a_panic_cannot_strand_the_caller() {
    for mode in [Mode::Thread, Mode::Inline] {
        let mut worker = Worker::new("fault", mode, |_: &mut ()| panic!("fault"));
        assert_eq!(
            worker.submit(()).and_then(|()| worker.receive()),
            Err(Stopped)
        );
        assert_eq!(worker.rest(drop), Err(Stopped));
        assert_eq!(worker.submit(()), Err(Stopped));
    }
}

#[test]
fn closing_joins_busy_worker_and_finishes_queued_jobs() {
    let done = Arc::new(AtomicBool::new(false));
    let flag = done.clone();
    let (entered, waiting) = mpsc::channel();
    let (resume, pause) = mpsc::channel();
    let mut worker = Worker::new("close", Mode::Thread, move |last: &mut bool| {
        if *last {
            flag.store(true, Ordering::Release);
        } else {
            entered.send(()).unwrap();
            pause.recv().unwrap();
        }
    });
    assert!(worker.threaded());
    worker.submit(false).unwrap();
    worker.submit(true).unwrap();
    waiting.recv().unwrap();
    let closer = thread::spawn(move || drop(worker));
    resume.send(()).unwrap();
    closer.join().unwrap();
    assert!(done.load(Ordering::Acquire));
}

#[test]
fn guest_sees_the_same_results_on_either_side_of_a_host_barrier() {
    fn run(early: bool) -> Vec<i32> {
        let (resume, pause) = mpsc::channel();
        let (done, completed) = mpsc::channel();
        let mut worker = Worker::new("schedule", Mode::Thread, move |value: &mut i32| {
            pause.recv().unwrap();
            *value += 10;
            done.send(()).unwrap();
        });
        assert!(worker.threaded());
        let mut guest = vec![0];
        for value in 1..=3 {
            worker.submit(value).unwrap();
            if early {
                resume.send(()).unwrap();
                completed.recv().unwrap();
            }
            guest.push(guest.last().unwrap() + 1);
            if !early {
                resume.send(()).unwrap();
            }
            guest.push(worker.receive().unwrap());
        }
        guest
    }
    assert_eq!(run(true), run(false));
}

#[test]
fn state_can_stay_lent_across_many_command_batches() {
    enum Message {
        Transfer(Option<Box<u32>>),
        Commands(Vec<u32>),
    }
    for mode in [Mode::Thread, Mode::Inline] {
        let mut state = None;
        let mut worker = Worker::new("lend", mode, move |message: &mut Message| match message {
            Message::Transfer(slot) => std::mem::swap(slot, &mut state),
            Message::Commands(commands) => {
                **state.as_mut().unwrap() += commands.drain(..).sum::<u32>();
            }
        });
        worker
            .submit(Message::Transfer(Some(Box::new(40))))
            .unwrap();
        for _ in 0..2 {
            worker.submit(Message::Commands(vec![1])).unwrap();
        }
        worker.submit(Message::Transfer(None)).unwrap();
        let mut total = None;
        let mut buffers = Vec::new();
        worker
            .rest(|result| match result {
                Message::Transfer(slot) => total = slot,
                Message::Commands(commands) => buffers.push(commands),
            })
            .unwrap();
        assert_eq!(total.as_deref(), Some(&42));
        assert_eq!(buffers.len(), 2);
        assert!(buffers.iter().all(|v| v.is_empty() && v.capacity() > 0));
    }
}
