//! Device-free tests of the host protocol. The driver-facing checks live with Pulse.
use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use retroflux_core::{AudioSink, AvSink, Host, InputSource, VideoFrame, VideoSink};
use retroflux_sdk::*;

type Events = Rc<RefCell<Vec<&'static str>>>;
struct Device(Events);
impl Backend for Device {
    type Requirements = ();
    type Frame<'a> = (&'a Events, bool);
    fn api(_: ()) -> Api {
        Api::Vulkan(VkRequirements::GRAPHICS)
    }
    fn frame(&self, size: (u32, u32), invalidated: bool) -> Self::Frame<'_> {
        assert_eq!(size, (1, 1));
        (&self.0, invalidated)
    }
}

struct Draw {
    next: u32,
}
impl Renderer<Device, u32> for Draw {
    const REQUIREMENTS: () = ();
    fn create(device: &Device) -> Result<Self, CoreError> {
        device.0.borrow_mut().push("create");
        Ok(Self { next: 0 })
    }
    fn render(&mut self, (events, fresh): (&Events, bool), picture: &u32) -> Result<(), CoreError> {
        events
            .borrow_mut()
            .push(if fresh { "rebuild" } else { "draw" });
        if *picture == 8 {
            assert_eq!(self.next, 2, "work and presentation share one renderer");
        }
        if *picture == 9 {
            return Err("draw failed".into());
        }
        Ok(())
    }
    fn destroy(self, device: &Device) {
        device.0.borrow_mut().push("destroy");
    }
}

struct Embedded(GlesVersion);
impl Backend for Embedded {
    type Requirements = GlesRequirements;
    type Frame<'a> = ();
    fn api(req: GlesRequirements) -> Api {
        Api::Gles(req)
    }
    fn frame(&self, _: (u32, u32), _: bool) {}
}

struct Tier<const MINOR: u8>;
impl<const MINOR: u8> Renderer<Embedded, u8> for Tier<MINOR> {
    const REQUIREMENTS: GlesRequirements = GlesRequirements::new(match MINOR {
        0 => GlesVersion::Es30,
        1 => GlesVersion::Es31,
        _ => GlesVersion::Es32,
    });
    fn create(context: &Embedded) -> Result<Self, GraphicsError> {
        assert!(context.0 >= Self::REQUIREMENTS.version);
        Ok(Self)
    }
    fn render(&mut self, _: (), expected: &u8) -> Result<(), GraphicsError> {
        assert_eq!(MINOR, *expected);
        Ok(())
    }
}

#[test]
fn gles_dispatch_uses_the_selected_minimum_not_the_actual_device_version() {
    const VIDEO: Video = Renderers::new()
        .with::<Embedded, Tier<2>>()
        .with::<Embedded, Tier<1>>()
        .with::<Embedded, Tier<0>>()
        .video();
    let api = VIDEO.apis().nth(1).unwrap();
    assert_eq!(api, Api::Gles(Tier::<1>::REQUIREMENTS));
    let mut driver = Driver::create(VIDEO, Embedded(GlesVersion::Es32), api).unwrap();
    driver
        .work(&mut |_, renderer, _| {
            assert!(renderer.is::<Tier<1>>());
            Ok(())
        })
        .unwrap();
    driver.render(&1u8, (1, 1), true).unwrap();
}

#[test]
fn duplicate_renderer_declarations_are_invalid_before_device_creation() {
    let video = Renderers::new()
        .with::<Embedded, Tier<1>>()
        .with::<Embedded, Tier<1>>()
        .video();
    assert!(video.validate().is_err());
    assert!(DISPLAY.with::<Device, Draw>().video().validate().is_err());
}

const DISPLAY: Renderers<u32> = Renderers::new().with::<Device, Draw>();
struct Machine<const FALLBACK: bool>(u32);
impl<const FALLBACK: bool> Emulator for Machine<FALLBACK> {
    const INFO: CoreInfo = CoreInfo {
        name: "test",
        version: "1",
        extensions: &[],
        supports_no_content: true,
    };
    const VIDEO: Video = if FALLBACK {
        DISPLAY.or_pixels(PixelFormat::Rgb565).video()
    } else {
        DISPLAY.video()
    };
    fn load(content: LoadContent<'_>, _: LoadConfig<'_>) -> Result<Self, CoreError> {
        let LoadContent::Bytes([n]) = content else {
            return Err("one byte required".into());
        };
        Ok(Self((*n).into()))
    }
    fn wants_hardware(&self) -> bool {
        self.0 != 12
    }
    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: 1,
                height: 1,
                aspect_ratio: None,
            },
            frames_per_second: 60.,
            sample_rate_hz: 0.,
        }
    }
    fn reset(&mut self) -> Result<(), CoreError> {
        Ok(())
    }
    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        match frame.output() {
            Output::Pixels if self.0 == 5 => {
                let _ = frame.present_xrgb8888(&[], 1, 1, 1);
            }
            Output::Pixels => frame.present(Pixels::Rgb565(&[[1]]))?,
            Output::Hardware if self.0 == 1 && frame.repeat_frame() => (),
            Output::Hardware if self.0 == 8 => {
                for expected in 1..=2 {
                    let readback = frame.with_renderer(&DISPLAY, |mut access| {
                        let rebuild = access.invalidated();
                        let (draw, device) = access.get::<Device, Draw>().unwrap();
                        if rebuild {
                            draw.next = 0;
                            device.0.borrow_mut().push("sync");
                        }
                        draw.next += 1;
                        device.0.borrow_mut().push("work");
                        Ok(draw.next)
                    })?;
                    assert_eq!(readback, expected);
                }
                frame.render(&DISPLAY, &self.0)?;
            }
            Output::Hardware if self.0 == 6 => {
                let _ = frame.with_renderer(&DISPLAY, |_| Err::<(), _>("work failed".into()));
            }
            Output::Hardware if self.0 == 7 => {
                frame.render(&DISPLAY, &self.0)?;
                let _: Result<(), _> =
                    frame.with_renderer(&DISPLAY, |_| panic!("work after presentation"));
            }
            Output::Hardware if self.0 == 10 => {
                frame.with_renderer(&DISPLAY, |mut access| {
                    let rebuild = access.invalidated();
                    let (_, device) = access.get::<Device, Draw>().unwrap();
                    device
                        .0
                        .borrow_mut()
                        .push(if rebuild { "sync" } else { "work" });
                    Ok(())
                })?;
                self.0 += 1;
            }
            Output::Hardware if self.0 == 11 => {
                frame.with_renderer(&DISPLAY, |access| {
                    assert!(!access.invalidated());
                    Ok(())
                })?;
                if !frame.repeat_frame() {
                    frame.render(&DISPLAY, &self.0)?;
                }
            }
            Output::Hardware => {
                let _ = frame.render(&DISPLAY, &self.0);
                if self.0 == 2 {
                    let _ = frame.render(&DISPLAY, &self.0);
                }
                if self.0 == 3 {
                    assert!(frame.present(Pixels::Rgb565(&[[1]])).is_err());
                }
                if self.0 == 4 {
                    let _ = frame.present_rgb565(&[], 1, 1, 1);
                }
            }
        }
        Ok(Step::Continue)
    }
}
impl ObservedEmulator<()> for Machine<false> {
    fn run_observed(
        &mut self,
        frame: &mut FrameContext<'_>,
        _: &mut (),
    ) -> Result<Step, CoreError> {
        self.run_frame(frame)?;
        Err("observer failed".into())
    }
}

#[derive(Default)]
struct Display {
    driver: Option<Driver<Device>>,
    events: Events,
    unavailable: bool,
    fail_publish: bool,
}
impl Graphics for Display {
    fn prepare(
        &mut self,
        _: SessionId,
        video: Video,
        _: (u32, u32),
    ) -> Result<Option<Generation>, CoreError> {
        if self.driver.is_none() {
            self.driver = Some(Driver::create(
                video,
                Device(self.events.clone()),
                Api::Vulkan(VkRequirements::GRAPHICS),
            )?);
        }
        Ok(self.driver.as_ref().map(Driver::generation))
    }
    fn work(&mut self, work: &mut RendererWork<'_>) -> Result<(), CoreError> {
        self.driver.as_mut().unwrap().work(work)
    }
    fn render(
        &mut self,
        p: &dyn Any,
        extent: (u32, u32),
        invalidated: bool,
    ) -> Result<(), CoreError> {
        self.driver.as_mut().unwrap().render(p, extent, invalidated)
    }
    fn finish(&mut self) -> Result<(), CoreError> {
        if self.fail_publish {
            return Err("publish failed".into());
        }
        self.events.borrow_mut().push("publish");
        Ok(())
    }
    fn discard(&mut self) {
        self.events.borrow_mut().push("discard");
    }
}
impl VideoSink for Display {
    fn graphics(&mut self) -> Option<&mut dyn Graphics> {
        if self.unavailable { None } else { Some(self) }
    }
    fn submit_frame(&mut self, _: VideoFrame<'_>) {
        self.events.borrow_mut().push("pixels");
    }
    fn supports_repeat(&self) -> bool {
        true
    }
    fn repeat_frame(&mut self) -> bool {
        self.events.borrow_mut().push("repeat");
        true
    }
}
struct Inputs(Events);
impl InputSource for Inputs {
    fn poll(&mut self) {
        self.0.borrow_mut().push("poll");
    }
    fn state(&self, _: u32, _: Control) -> i16 {
        0
    }
}
struct Sink;
impl AvSink for Sink {
    fn configure(&mut self, _: AvInfo) -> bool {
        true
    }
}
impl AudioSink for Sink {
    fn write_samples(&mut self, samples: &[StereoSample]) -> usize {
        samples.len()
    }
}
impl Display {
    fn step(&mut self, machine: &mut NativeSession<impl Emulator>) -> Result<Step, CoreError> {
        let mut input = Inputs(self.events.clone());
        machine.step(&mut Host {
            input: &mut input,
            video: self,
            av: &mut Sink,
            audio: &mut Sink,
        })
    }
    fn expect(&mut self, events: &[&str]) {
        assert_eq!(self.events.take(), events);
    }
}
fn load<const FALLBACK: bool>(n: u8) -> NativeSession<Machine<FALLBACK>> {
    NativeSession::load(Content::Bytes(&[n])).unwrap()
}

#[test]
fn no_device_before_poll_and_no_late_switch_in_either_direction() {
    let mut display = Display {
        unavailable: true,
        ..Default::default()
    };
    let mut required = load::<false>(0);
    assert!(display.step(&mut required).is_err());
    display.expect(&[]);
    let mut software = load::<true>(0);
    assert!(software.wants_hardware());
    display.step(&mut software).unwrap();
    assert!(!software.wants_hardware());
    display.unavailable = false;
    software.reset().unwrap();
    display.step(&mut software).unwrap();
    display.expect(&["poll", "pixels", "poll", "pixels"]);
    let mut accelerated = load::<true>(0);
    display.step(&mut accelerated).unwrap();
    display.step(&mut accelerated).unwrap();
    display.expect(&[
        "create", "poll", "rebuild", "publish", "poll", "draw", "publish",
    ]);
    display.unavailable = true;
    assert!(display.step(&mut accelerated).is_err());
    display.expect(&[]);
}

#[test]
fn a_load_can_decline_hardware_only_with_a_pixel_fallback() {
    let mut display = Display::default();
    let mut software = load::<true>(12);
    assert!(!software.wants_hardware());
    display.step(&mut software).unwrap();
    display.expect(&["poll", "pixels"]);
    assert!(load::<true>(0).wants_hardware());
    assert!(NativeSession::<Machine<false>>::load(Content::Bytes(&[12])).is_err());
}

#[test]
fn repeat_history_belongs_to_the_device_generation_and_guest_timeline() {
    let mut session = load::<false>(1);
    let mut display = Display::default();
    display.step(&mut session).unwrap();
    display.step(&mut session).unwrap();
    display.expect(&["create", "poll", "rebuild", "publish", "poll", "repeat"]);
    session.reset().unwrap();
    display.step(&mut session).unwrap();
    display.expect(&["poll", "rebuild", "publish"]);
    display.driver = None; // unexpected loss: no calls into the old context
    display.step(&mut session).unwrap();
    display.driver.take().unwrap().destroy();
    display.expect(&["create", "poll", "rebuild", "publish", "destroy"]);
}

#[test]
fn hidden_hardware_output_discards_the_target_and_requires_a_fresh_draw() {
    let mut session = load::<false>(1);
    let mut display = Display::default();
    display.step(&mut session).unwrap();
    display.expect(&["create", "poll", "rebuild", "publish"]);
    session
        .step_in(
            &mut Host {
                input: &mut Inputs(display.events.clone()),
                video: &mut display,
                av: &mut Sink,
                audio: &mut Sink,
            },
            retroflux_sdk::Execution {
                video: false,
                ..Default::default()
            },
        )
        .unwrap();
    display.expect(&["poll", "rebuild", "discard"]);
    display.step(&mut session).unwrap();
    display.expect(&["poll", "rebuild", "publish"]);
}

#[test]
fn ignored_render_errors_double_submission_and_publication_failure_are_terminal() {
    for n in [9, 2, 3, 0] {
        let mut session = load::<true>(n);
        let mut display = Display {
            fail_publish: n == 0,
            ..Default::default()
        };
        assert!(display.step(&mut session).is_err());
        assert!(display.step(&mut session).is_err());
        display.expect(&["create", "poll", "rebuild", "discard"]);
    }
}

#[test]
fn invalid_slice_cannot_hide_an_output_or_format_violation() {
    let mut display = Display::default();
    let mut hardware = load::<true>(4);
    assert!(display.step(&mut hardware).is_err());
    display.expect(&["create", "poll", "rebuild", "discard"]);

    display.unavailable = true;
    let mut pixels = load::<true>(5);
    assert!(display.step(&mut pixels).is_err());
    display.expect(&["poll"]);
}

#[test]
fn intermediate_work_returns_results_and_shares_the_renderer_until_loss() {
    let mut session = load::<false>(8);
    let mut display = Display::default();
    display.step(&mut session).unwrap();
    display.expect(&[
        "create", "poll", "sync", "work", "work", "rebuild", "publish",
    ]);
    session.reset().unwrap();
    display.step(&mut session).unwrap();
    display.expect(&["poll", "sync", "work", "work", "rebuild", "publish"]);
    display.driver = None;
    display.step(&mut session).unwrap();
    display.expect(&[
        "create", "poll", "sync", "work", "work", "rebuild", "publish",
    ]);
}

#[test]
fn work_without_a_draw_does_not_publish_or_enable_repeat() {
    let mut session = load::<false>(10);
    let mut display = Display::default();
    display.step(&mut session).unwrap();
    display.expect(&["create", "poll", "sync"]);
    display.step(&mut session).unwrap();
    display.expect(&["poll", "rebuild", "publish"]);
    display.step(&mut session).unwrap();
    display.expect(&["poll", "repeat"]);
}

#[test]
fn failed_or_late_work_poison_the_step_even_if_ignored() {
    for (n, expected) in [
        (6, &["create", "poll", "discard"][..]),
        (7, &["create", "poll", "rebuild", "discard"][..]),
    ] {
        let mut session = load::<false>(n);
        let mut display = Display::default();
        assert!(display.step(&mut session).is_err());
        assert!(session.is_failed());
        display.expect(expected);
    }
}

#[test]
fn observer_failure_does_not_publish_a_hardware_repeat() {
    let mut session = load::<false>(1);
    let mut display = Display::default();
    display.step(&mut session).unwrap();
    display.expect(&["create", "poll", "rebuild", "publish"]);
    let mut input = Inputs(display.events.clone());
    let mut host = Host {
        video: &mut display,
        input: &mut input,
        av: &mut Sink,
        audio: &mut Sink,
    };
    assert!(session.step_observed(&mut host, &mut ()).is_err());
    display.expect(&["poll"]);
}

#[test]
fn observer_failure_discards_the_frame() {
    let mut session = load::<false>(0);
    let mut display = Display::default();
    let mut input = Inputs(display.events.clone());
    let mut host = Host {
        video: &mut display,
        input: &mut input,
        av: &mut Sink,
        audio: &mut Sink,
    };
    assert!(session.step_observed(&mut host, &mut ()).is_err());
    display.expect(&["create", "poll", "rebuild", "discard"]);
}
