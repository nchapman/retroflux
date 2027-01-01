//! One reusable worker per lane. A new selection has its own channel pair:
//! dropping the old pair cancels future work and stale replies by construction.
use super::{Picture, Source, Spec, animation::Animation, video::Video};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::Duration;

pub(super) enum Frame {
    Picture(Picture, Option<Duration>),
    End,
    Failed,
}

pub(super) struct Session {
    pub request: SyncSender<Duration>,
    pub frames: Receiver<Frame>,
}

pub(super) struct Worker(SyncSender<Job>);

struct Job {
    spec: Spec,
    times: Receiver<Duration>,
    output: SyncSender<Frame>,
}

impl Worker {
    pub fn start(wake: super::Wake) -> Option<Self> {
        let (tx, jobs) = mpsc::sync_channel::<Job>(1);
        std::thread::Builder::new()
            .name("retroflux-media".into())
            .spawn(move || {
                for job in jobs {
                    // Only the first picture bypasses presentation deadlines.
                    // On failure disconnect before waking the waiting lane.
                    let mut first = true;
                    job.run(|image, next| {
                        let sent = job.send(image, next);
                        if sent && first {
                            first = false;
                            wake.post();
                        }
                        sent
                    });
                    drop(job);
                    if first {
                        wake.post();
                    }
                }
            })
            .ok()?;
        Some(Self(tx))
    }

    pub fn open(&self, spec: Spec) -> Result<Session, TrySendError<()>> {
        let (request, times) = mpsc::sync_channel(1);
        let (output, frames) = mpsc::sync_channel(1);
        self.0
            .try_send(Job {
                spec,
                times,
                output,
            })
            .map_err(|e| match e {
                TrySendError::Full(_) => TrySendError::Full(()),
                TrySendError::Disconnected(_) => TrySendError::Disconnected(()),
            })?;
        Ok(Session { request, frames })
    }
}

impl Job {
    fn run(&self, mut send: impl FnMut(Picture, Option<Duration>) -> bool) {
        // A queued selection can already have been replaced before the
        // previous decode finished. Don't open another stale file.
        if self.times.try_recv() == Err(mpsc::TryRecvError::Disconnected) {
            return;
        }
        let times = std::iter::once(Duration::ZERO).chain(&self.times);
        let target = self
            .spec
            .raster
            .target
            .map(|axis| if axis == 0 { 512 } else { axis.min(512) });
        let iterations = self.spec.iterations;
        match &self.spec.source {
            Source::Animation {
                path,
                speed,
                direction,
            } => {
                let Some(mut anim) = Animation::open(path, target) else {
                    return;
                };
                for time in times {
                    let Some((image, next)) = anim.sample(time, *speed, direction, iterations)
                    else {
                        break;
                    };
                    if !send(image, next) || next.is_none() {
                        break;
                    }
                }
            }
            Source::Video {
                file,
                game,
                fallback,
            } => {
                // Resolve through the same regular-file-only lookup as still art.
                let open = |path: &std::path::Path| {
                    Video::open(path, target).map(|v| (PathBuf::from(path), v))
                };
                let Some((path, mut decoder)) = file
                    .as_deref()
                    .and_then(open)
                    .or_else(|| game.as_ref()?.find_map(open))
                    .or_else(|| fallback.as_deref().and_then(open))
                else {
                    return;
                };
                let mut remaining = iterations;
                for time in times {
                    let (picture, length) = match decoder.next() {
                        Some(frame) => frame,
                        None if !decoder.finished() => break,
                        None if remaining == 1 => {
                            let _ = self.output.send(Frame::End);
                            break;
                        }
                        None => {
                            remaining = remaining.saturating_sub(1);
                            drop(decoder);
                            let Some(mut reopened) = Video::open(&path, target) else {
                                break;
                            };
                            let Some(frame) = reopened.next() else { break };
                            decoder = reopened;
                            frame
                        }
                    };
                    if !send(picture, time.checked_add(length)) {
                        break;
                    }
                }
            }
        }
    }

    fn send(&self, mut image: Picture, next: Option<Duration>) -> bool {
        if !(1..=1024).contains(&image.width)
            || !(1..=1024).contains(&image.height)
            || image.pixels.len() != (image.width * image.height * 4) as usize
        {
            return false;
        }
        self.spec
            .raster
            .decorate(image.width, image.height, &mut image.pixels);
        self.output.send(Frame::Picture(image, next)).is_ok()
    }
}

#[test]
fn full_worker_backs_off_until_it_accepts_a_new_selection() {
    use super::{Playback, Raster, Track};
    use std::time::Instant;
    let now = Instant::now();
    let (sender, jobs) = mpsc::sync_channel(1);
    let worker = Worker(sender);
    let spec = Spec {
        source: Source::Animation {
            path: "unused".into(),
            speed: 1.,
            direction: "normal".into(),
        },
        raster: Raster::new([1, 1], u32::MAX, false),
        iterations: 1,
    };
    let _busy = worker.open(spec.clone()).unwrap();
    let mut player = Playback::default();
    player.video.worker = Some(worker);
    player.video.track = Some(Track::new(spec, now));
    for ms in [4, 8, 16, 32, 32] {
        let due = player.deadline().unwrap();
        assert!(!player.update(due));
        assert_eq!(player.deadline(), Some(due + Duration::from_millis(ms)));
    }
    jobs.try_recv().unwrap();
    let due = player.deadline().unwrap();
    assert!(!player.update(due));
    assert!(player.pending());
    assert_eq!(player.deadline(), Some(due + Duration::from_millis(4)));
}
