use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const TIMEOUT: Duration = Duration::from_secs(5);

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
fn invalid_thread_name_falls_back_with_the_original_capture() {
    // Force fallback without depending on the CPU count or OS resource limits.
    let mut input = VecDeque::from([7, 9]);
    let mut worker = Worker::new("bad\0name", Mode::Thread, move |byte: &mut u8| {
        *byte = input.pop_front().unwrap();
    });
    assert!(!worker.threaded());
    worker.submit(0).unwrap();
    worker.submit(0).unwrap();
    assert_eq!(worker.pending(), 2);
    assert_eq!(worker.receive(), Ok(7));
    assert_eq!(worker.receive(), Ok(9));
}

#[test]
fn inline_panic_consumes_the_batch_and_discards_ready_results() {
    let buffer = Arc::new(());
    let mut worker = Worker::new("fault", Mode::Inline, |(fail, _): &mut (bool, Arc<()>)| {
        assert!(!*fail, "fault");
    });
    worker.submit((false, buffer.clone())).unwrap();
    assert_eq!(Arc::strong_count(&buffer), 2);
    assert_eq!(worker.submit((true, buffer.clone())), Err(Stopped));
    assert_eq!(worker.pending(), 1);
    assert_eq!(worker.receive(), Err(Stopped));
    assert_eq!(worker.rest(|_| unreachable!()), Err(Stopped));
    assert_eq!(worker.submit((false, buffer.clone())), Err(Stopped));
    assert_eq!(Arc::strong_count(&buffer), 1);
}

#[test]
fn threaded_panic_returns_only_the_completed_prefix_without_stranding_rest() {
    let (resume, pause) = mpsc::channel();
    let mut worker = Worker::new("fault", Mode::Thread, move |value: &mut u8| {
        if *value == 3 {
            // Don't disconnect until the caller has queued the fourth batch.
            pause.recv_timeout(TIMEOUT).unwrap();
            panic!("fault");
        }
        *value *= 2;
    });
    assert!(worker.threaded());
    for value in 1..=4 {
        worker.submit(value).unwrap();
    }
    assert_eq!(worker.pending(), 4);
    resume.send(()).unwrap();

    let (done, completed) = mpsc::channel();
    let caller = thread::spawn(move || {
        let mut reclaimed = Vec::new();
        assert_eq!(worker.rest(|value| reclaimed.push(value)), Err(Stopped));
        assert_eq!(reclaimed, [2, 4]);
        assert_eq!(worker.pending(), 2);
        assert_eq!(worker.rest(|_| unreachable!()), Err(Stopped));
        assert_eq!(worker.submit(5), Err(Stopped));
        drop(worker);
        done.send(()).unwrap();
    });
    completed.recv_timeout(TIMEOUT).unwrap();
    caller.join().unwrap();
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
            pause.recv_timeout(TIMEOUT).unwrap();
        }
    });
    assert!(worker.threaded());
    worker.submit(false).unwrap();
    worker.submit(true).unwrap();
    waiting.recv_timeout(TIMEOUT).unwrap();
    let (closed, finished) = mpsc::channel();
    let closer = thread::spawn(move || {
        drop(worker);
        closed.send(done.load(Ordering::Acquire)).unwrap();
    });
    resume.send(()).unwrap();
    assert!(finished.recv_timeout(TIMEOUT).unwrap());
    closer.join().unwrap();
}

#[test]
fn guest_observes_the_same_values_inline_and_with_early_or_late_completion() {
    enum Schedule {
        Inline,
        Early,
        Late,
    }

    fn run(schedule: Schedule) -> [(usize, u32); 3] {
        let mode = match schedule {
            Schedule::Inline => Mode::Inline,
            Schedule::Early | Schedule::Late => Mode::Thread,
        };
        let (resume, pause) = mpsc::channel();
        let (ready, completed) = mpsc::channel();
        let mut sum = 0;
        let mut worker = Worker::new("schedule", mode, move |value: &mut u32| {
            if mode == Mode::Thread {
                if sum == 0 {
                    pause.recv_timeout(TIMEOUT).unwrap();
                } else {
                    // Starting the second batch proves the first result is queued.
                    ready.send(()).unwrap();
                }
            }
            sum += *value;
            *value = sum;
        });
        assert_eq!(worker.threaded(), mode == Mode::Thread);
        worker.submit(2).unwrap();
        worker.submit(3).unwrap();
        if matches!(schedule, Schedule::Early) {
            resume.send(()).unwrap();
            completed.recv_timeout(TIMEOUT).unwrap();
        }

        // Sample queue depth and the visible sum before and at each deadline.
        let mut visible = 0;
        let before = (worker.pending(), visible);
        if matches!(schedule, Schedule::Late) {
            resume.send(()).unwrap();
        }
        visible = worker.receive().unwrap();
        let first = (worker.pending(), visible);
        worker.rest(|value| visible = value).unwrap();
        [before, first, (worker.pending(), visible)]
    }

    let inline = run(Schedule::Inline);
    assert_eq!(inline, [(2, 0), (1, 2), (0, 5)]);
    assert_eq!(run(Schedule::Early), inline);
    assert_eq!(run(Schedule::Late), inline);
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
