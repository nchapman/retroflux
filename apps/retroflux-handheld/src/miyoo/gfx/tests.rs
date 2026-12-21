use super::*;
use std::sync::mpsc;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug, PartialEq)]
enum Event {
    Blit(u32, u16),
    Pan(u32),
    Close,
}

struct Display {
    events: mpsc::Sender<Event>,
    pixel: u16,
    fail_fence: bool,
    fail_close: bool,
}

impl Panel for Display {
    fn pixels(&mut self) -> &mut [u16] {
        std::slice::from_mut(&mut self.pixel)
    }

    fn blit(&mut self, page: u32, profile: bool) -> Result<Option<Blit>> {
        self.events.send(Event::Blit(page, self.pixel)).unwrap();
        if self.fail_fence {
            return Err("fence failed".into());
        }
        Ok(profile.then(|| Blit {
            flushed: Instant::now(),
            submitted: Instant::now(),
            ready: Instant::now(),
        }))
    }

    fn close(self: Box<Self>) -> Result<()> {
        self.events.send(Event::Close).unwrap();
        if self.fail_close {
            return Err("cleanup failed".into());
        }
        Ok(())
    }
}

#[test]
fn blocked_pan_keeps_both_visible_pages_out_of_the_renderer() {
    use Event::*;
    let (events, log) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let panel = Display {
        events: events.clone(),
        pixel: 0,
        fail_close: false,
        fail_fence: false,
    };
    let mut video = Presenter::start(panel, move |page| {
        events.send(Pan(page)).unwrap();
        gate.recv_timeout(LIMIT).unwrap();
        Ok(())
    })
    .unwrap();
    for (id, page) in [(1, 1), (2, 2), (3, 2), (4, 0), (5, 1)] {
        video.pixels().unwrap()[0] = id;
        video.submit(None).unwrap();
        assert_eq!(log.recv_timeout(LIMIT).unwrap(), Blit(page, id));
        // Keep the 0 -> 1 pan blocked while submitting frames 2 and 3.
        // Only page 2 is free. Frame 3 supersedes 2 before either can pan.
        if id == 2 {
            continue;
        }
        if id > 1 {
            release.send(()).unwrap();
        }
        assert_eq!(log.recv_timeout(LIMIT).unwrap(), Pan(page));
    }
    video.pixels().unwrap()[0] = 6;
    video.submit(None).unwrap();
    release.send(()).unwrap();
    release.send(()).unwrap();
    video.finish(false).unwrap();
    assert_eq!(log.iter().collect::<Vec<_>>(), [Blit(2, 6), Pan(2), Close]);
}

#[test]
fn worker_records_only_timed_pans_and_breaks_intervals_at_menus() {
    let (events, _log) = mpsc::channel();
    let (pan, ack) = mpsc::channel();
    let panel = Display {
        events,
        pixel: 0,
        fail_fence: false,
        fail_close: false,
    };
    let mut video = Presenter::start(panel, move |_| {
        pan.send(()).unwrap();
        Ok(())
    })
    .unwrap();
    for sequence in [Some(1), None, Some(3)] {
        let now = Instant::now();
        video
            .submit(sequence.map(|sequence| Submission {
                frame: retroflux_video::FrameTiming {
                    sequence,
                    sampled: now,
                    published: now,
                },
                start: now,
                drawn: now,
                queued: now,
            }))
            .unwrap();
        ack.recv_timeout(LIMIT).unwrap();
    }
    let worker = video.worker.take().unwrap();
    video.slot.lock().unwrap().stop = true;
    worker.thread().unpark();
    let profile = worker.join().unwrap().unwrap();
    video.panel.take().unwrap().close().unwrap();
    let mut csv = Vec::new();
    profile.csv(&mut csv).unwrap();
    let csv = String::from_utf8(csv).unwrap();
    let rows: Vec<_> = csv.lines().skip(1).collect();
    assert_eq!(rows.len(), 2);
    assert!(rows[0].starts_with("1,"));
    assert!(rows[1].starts_with("3,"));
    assert!(rows[1].ends_with(",0,0,0"));
}

#[test]
fn failed_fence_never_pans_and_still_closes() {
    let (events, log) = mpsc::channel();
    let panel = Display {
        events,
        pixel: 7,
        fail_close: true,
        fail_fence: true,
    };
    let mut video = Presenter::start(panel, |_| panic!("unfenced pan")).unwrap();
    assert_eq!(
        video.submit(None).unwrap_err().to_string(),
        "fence failed; cleanup failed"
    );
    assert!(video.pixels().is_err());
    video.finish(false).unwrap();
    assert_eq!(
        log.iter().collect::<Vec<_>>(),
        [Event::Blit(1, 7), Event::Close]
    );
}

#[test]
fn pan_failure_is_reported_before_teardown_completes() {
    let (events, log) = mpsc::channel();
    let panel = Display {
        events,
        pixel: 1,
        fail_close: true,
        fail_fence: false,
    };
    let mut video = Presenter::start(panel, |_| Err("pan failed".into())).unwrap();
    video.submit(None).unwrap();
    assert_eq!(
        video.finish(false).unwrap_err().to_string(),
        "pan failed; cleanup failed"
    );
    assert_eq!(
        log.iter().collect::<Vec<_>>(),
        [Event::Blit(1, 1), Event::Close]
    );
}
