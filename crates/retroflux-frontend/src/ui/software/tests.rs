use super::*;
use retroflux_core::{PixelFormat, VideoFrame, VideoSink};
use retroflux_ui::{Color, Rect, Viewport, clean::Direction};
use retroflux_video::frame_channel;
use std::time::Instant;

const SIZE: (u32, u32) = (6, 4);
const PITCH: usize = 8;
const PAD: u16 = 0xdead;

struct Panel {
    scanout: Option<RotatedXrgb8888>,
    logical: [u16; 32],
    physical: [u32; 30],
    sequence: Option<u64>,
    fail: bool,
}

impl Panel {
    fn display(rotated: bool) -> SoftwareDisplay<Self> {
        SoftwareDisplay::new(Self {
            scanout: rotated.then(RotatedXrgb8888::default),
            logical: [PAD; 32],
            physical: [u32::MAX; 30],
            sequence: None,
            fail: false,
        })
    }
}

impl SoftwareOutput for Panel {
    fn present<M>(&mut self, frame: SoftwareFrame<'_, M>, before: impl FnOnce()) -> AppResult<()> {
        assert_eq!(frame.size, SIZE);
        if self.fail {
            return Err("display unavailable".into());
        }
        self.sequence = frame.timing.map(|timing| timing.sequence);
        if let Some(scanout) = &mut self.scanout {
            frame
                .prepare_rotated(&mut self.logical)?
                .write(scanout, &mut self.physical, PITCH)?;
        } else {
            frame.draw(&mut self.logical, PITCH)?;
        }
        before();
        Ok(())
    }
}

fn publish(sender: &mut retroflux_video::FramePublisher) {
    sender.submit_frame(VideoFrame {
        width: 2,
        height: 2,
        pitch: 4,
        format: PixelFormat::Rgb565,
        data: [0xf800u16, 0x07e0, 0xffff, 0x001f]
            .map(u16::to_ne_bytes)
            .as_flattened(),
    });
    sender
        .publish_sampled(
            Geometry {
                width: 2,
                height: 2,
                aspect_ratio: None,
            },
            Instant::now(),
        )
        .unwrap();
}

fn marker(ui: &mut Ui) -> Frame<()> {
    let mut canvas = ui.canvas::<()>(Viewport::new(6, 4, 4., 1.).unwrap());
    canvas.fill(
        Rect {
            width: 1.,
            height: 1.,
            ..Default::default()
        },
        Color([0, 255, 0, 255]),
        0.,
    );
    canvas.finish()
}

#[test]
fn direct_retires_pause_and_notification_after_invalidation() {
    retire_overlays(false);
}

#[test]
fn converted_retires_pause_and_notification_after_invalidation() {
    retire_overlays(true);
}

fn retire_overlays(rotated: bool) {
    let mut screen = Panel::display(rotated);
    let (mut sender, mut frames) = frame_channel();
    let mut ui = crate::ui::new();
    let overlay = marker(&mut ui);
    for pause in [true, false] {
        publish(&mut sender);
        assert!(screen.draw_latest(SIZE, &mut frames, || {}).unwrap());
        sender.invalidate();
        // A second overlay can arrive after the first clear, still without video.
        for _ in 0..2 {
            if pause {
                screen
                    .draw_ui(SIZE, &mut ui, &overlay, frames.latest(), || {})
                    .unwrap();
            } else {
                let draw = screen
                    .draw_overlay(SIZE, &mut ui, &overlay, &mut frames, || {})
                    .unwrap();
                assert!(draw.presented.is_none());
            }
            assert_eq!(screen.output.sequence, None);
            if rotated {
                assert_eq!(screen.output.physical[29], 0xff00ff00);
            } else {
                assert_eq!(screen.output.logical[0], 0x07e0);
            }
            assert_cleared_once(&mut screen, &mut frames);
        }
    }
    screen.clear_frame();
    screen
        .draw_ui(SIZE, &mut ui, &overlay, None, || {})
        .unwrap();
    assert!(!screen.draw_latest(SIZE, &mut frames, || panic!()).unwrap());
}

#[test]
fn preserve_library_then_clear_retired_picture_once_even_after_a_failed_lock() {
    for rotated in [false, true] {
        let mut screen = Panel::display(rotated);
        let (mut sender, mut frames) = frame_channel();
        assert!(!screen.draw_latest(SIZE, &mut frames, || panic!()).unwrap());
        assert_eq!(screen.output.logical, [PAD; 32]);
        publish(&mut sender);
        assert!(screen.draw_latest(SIZE, &mut frames, || {}).unwrap());
        assert_eq!(screen.output.sequence, Some(1));
        sender.invalidate();
        assert_cleared_once(&mut screen, &mut frames);
    }
}

fn assert_cleared_once(screen: &mut SoftwareDisplay<Panel>, frames: &mut FrameReceiver) {
    screen.output.fail = true;
    assert!(screen.draw_latest(SIZE, frames, || panic!()).is_err());
    screen.output.fail = false;
    let mut cleared = false;
    assert!(!screen.draw_latest(SIZE, frames, || cleared = true).unwrap());
    assert!(cleared);
    assert_eq!(screen.output.sequence, None);
    if screen.output.scanout.is_some() {
        assert_eq!(screen.output.physical[0], 0xff000000);
        assert_eq!(screen.output.physical[29], 0xff000000);
    } else {
        for row in screen.output.logical.chunks(PITCH) {
            assert_eq!(row, [0, 0, 0, 0, 0, 0, PAD, PAD]);
        }
    }
    assert!(!screen.draw_latest(SIZE, frames, || panic!()).unwrap());
}

#[test]
fn retained_game_streams_but_capture_and_transitions_composite_before_panel_rotation() {
    let (mut sender, mut frames) = frame_channel();
    frames.prefer_rgb565();
    publish(&mut sender);
    let mut screen = Panel::display(true);
    screen.set_scale(Scale::Fullscreen);
    assert!(screen.draw_latest(SIZE, &mut frames, || {}).unwrap());
    let streamed = screen.output.physical;
    assert_eq!(streamed[0], 0xff0000ff);
    assert_eq!(streamed[29], 0xffff0000);
    assert_eq!(screen.output.logical, [PAD; 32]);
    screen.capture = Some(Vec::new());
    screen.output.physical.fill(u32::MAX);
    assert!(screen.draw_latest(SIZE, &mut frames, || {}).unwrap());
    assert_eq!(streamed, screen.output.physical);
    let capture = screen.capture.take().unwrap();
    assert_eq!(capture.len(), 24);
    assert_eq!((capture[0], capture[23]), (0xf800, 0x001f));

    let mut ui = crate::ui::new();
    let overlay = marker(&mut ui);
    for direction in [Direction::Launch, Direction::Quit] {
        let draw = screen
            .draw_transition(SIZE, &mut ui, &overlay, &mut frames, direction, || {})
            .unwrap();
        let sequence = (direction == Direction::Launch).then_some(1);
        assert_eq!(draw.presented.map(|t| t.sequence), sequence);
        assert_eq!(screen.output.sequence, sequence);
        assert_eq!(screen.output.physical[29], 0xff00ff00);
        assert_eq!(screen.output.physical[..29], streamed[..29]);
    }
    // The next retained draw must remove the UI without touching the source.
    screen.draw_latest(SIZE, &mut frames, || {}).unwrap();
    assert_eq!(screen.output.physical, streamed);
    assert_eq!(&sender.snapshot().unwrap().0.2[..4], &[255, 0, 0, 255]);
}
