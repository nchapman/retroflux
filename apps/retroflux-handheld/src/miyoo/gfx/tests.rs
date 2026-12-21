use super::*;

struct Display {
    events: mpsc::Sender<(u32, u16)>,
    fence: mpsc::Receiver<Result<()>>,
    cleanup: Result<()>,
}

impl Panel for Display {
    fn blit(&mut self, page: u32, pixels: &[u16], _: bool) -> Result<Option<Blit>> {
        self.events.send((page, pixels[0])).unwrap();
        self.fence.recv().unwrap().map(|_| None)
    }
    fn pan(&mut self, page: u32) -> Result<()> {
        self.events.send((page, 0)).unwrap();
        Ok(())
    }
    fn close(self) -> Result<()> {
        self.events.send((0, 0)).unwrap();
        self.cleanup
    }
}

#[test]
fn latest_pending_frame_wins_and_shutdown_drains_it() {
    let (events, log) = mpsc::channel();
    let (release, fence) = mpsc::channel();
    let mut video = Presenter::start(|| {
        Ok(Display {
            events,
            fence,
            cleanup: Ok(()),
        })
    })
    .unwrap();
    let mut frame = vec![1; PIXELS];
    video.submit(&mut frame, None).unwrap();
    assert_eq!(log.recv().unwrap(), (1, 1));
    for id in 2..=3 {
        frame[0] = id;
        video.submit(&mut frame, None).unwrap();
    }
    for (page, next, id) in [(1, 2, 3), (2, 0, 4), (0, 1, 5)] {
        release.send(Ok(())).unwrap();
        assert_eq!(log.recv().unwrap(), (page, 0));
        assert_eq!(log.recv().unwrap(), (next, id));
        frame[0] = id + 1;
        video.submit(&mut frame, None).unwrap();
    }
    release.send(Ok(())).unwrap();
    release.send(Ok(())).unwrap();
    video.finish(false).unwrap();
    assert_eq!(
        log.iter().collect::<Vec<_>>(),
        [(1, 0), (2, 6), (2, 0), (0, 0)]
    );
}

#[test]
fn failed_fence_never_pans_and_still_closes() {
    let (events, log) = mpsc::channel();
    let (release, fence) = mpsc::channel();
    let mut video = Presenter::start(|| {
        Ok(Display {
            events,
            fence,
            cleanup: Err("cleanup failed".into()),
        })
    })
    .unwrap();
    video.submit(&mut vec![7; PIXELS], None).unwrap();
    release.send(Err("fence failed".into())).unwrap();
    assert_eq!(
        video.finish(false).unwrap_err().to_string(),
        "fence failed; cleanup failed"
    );
    assert_eq!(log.iter().collect::<Vec<_>>(), [(1, 7), (0, 0)]);
}

#[test]
fn initialization_error_reaches_caller_before_first_draw() {
    let result = Presenter::start::<Display>(|| Err("no framebuffer".into()));
    assert_eq!(result.err().unwrap().to_string(), "no framebuffer");
}
