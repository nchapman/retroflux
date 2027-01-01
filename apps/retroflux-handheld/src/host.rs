use retroflux_frontend::AppResult;
use retroflux_frontend::playback::Game;
use retroflux_frontend::playback::LaunchPlan;
use sdl2::event::{Event as SdlEvent, EventType, WindowEvent};
use sdl2::joystick::Joystick;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::drivers::{self, Pending, Screens};
use crate::input::Controls;
use crate::renderer::Renderer;
use crate::{Device, Storage, standalone};
use retroflux_handheld::{Mapping, Session};
use retroflux_libretro::HardwareApi;

// SDL can report the normal panel size even while minimized. Keep this
// separate from input focus: an unfocused window can still be visible.
#[derive(Default)]
pub struct Drawable {
    minimized: bool,
    empty: bool,
    pub suspended: Arc<AtomicBool>,
}

impl Drawable {
    fn input_active(&self, window: Option<u32>, keyboard_focus: Option<u32>) -> bool {
        // Direct displays have no SDL window to receive keyboard focus.
        !self.minimized && (window.is_none() || window == keyboard_focus)
    }

    fn reset(&mut self) {
        // A new native session may already hold this flag.
        self.minimized = false;
        self.empty = false;
        self.suspended.store(false, Ordering::Release);
    }

    fn update(&mut self, event: WindowEvent) {
        match event {
            WindowEvent::Minimized => self.minimized = true,
            WindowEvent::Restored | WindowEvent::Maximized => self.minimized = false,
            WindowEvent::SizeChanged(w, h) | WindowEvent::Resized(w, h) => {
                self.empty = w <= 0 || h <= 0;
            }
            _ => return,
        }
        self.suspended
            .store(self.minimized || self.empty, Ordering::Release);
    }
}

/// The triple buffer retains the latest image. Queue only one notice so
/// unlimited fast-forward can't fill SDL's input queue during a swap.
#[derive(Default)]
pub struct Wakes(Arc<AtomicBool>);

impl Wakes {
    pub fn sender(&self, events: &sdl2::EventSubsystem) -> impl Fn() + Send + Sync + 'static {
        let sender = events.event_sender();
        let queued = self.0.clone();
        move || {
            if queued.swap(true, Ordering::AcqRel) {
                return;
            }
            let notice = SdlEvent::User {
                timestamp: 0,
                window_id: 0,
                type_: EventType::User as u32,
                code: 0,
                data1: std::ptr::null_mut(),
                data2: std::ptr::null_mut(),
            };
            if sender.push_event(notice).is_err() {
                queued.store(false, Ordering::Release);
            }
        }
    }

    pub fn received(&self, event: &SdlEvent) -> bool {
        if !matches!(event, SdlEvent::User { type_, .. } if *type_ == EventType::User as u32) {
            return false;
        }
        // Rearm before sampling the latest frame or draining worker status.
        self.0.swap(false, Ordering::AcqRel)
    }
}

// Never substitute an arbitrary USB pad for the only way back to the launcher.
fn accepts_pad(device: Device, name: &str, buttons: u32, hats: u32) -> bool {
    match device {
        Device::Brick => true,
        Device::Rg40xxV => name.contains("ANBERNIC-keys") && buttons >= 9 && hats > 0,
    }
}

fn device_keys(
    device: Device,
    granted: bool,
    name: &str,
    buttons: u32,
    axes: u32,
    hats: u32,
) -> bool {
    granted
        && device == Device::Rg40xxV
        && name == "ANBERNIC-keys"
        && (buttons, axes, hats) == (17, 4, 1)
}

fn open(device: Device, joysticks: &sdl2::JoystickSubsystem, index: u32) -> Option<Joystick> {
    match joysticks.open(index) {
        Ok(stick) => {
            let name = stick.name();
            let buttons = stick.num_buttons();
            let hats = stick.num_hats();
            eprintln!(
                "{device:?} input: {name:?} ({buttons} buttons, {} axes, {hats} hats)",
                stick.num_axes()
            );
            if !accepts_pad(device, &name, buttons, hats) {
                eprintln!(
                    "Skipping joystick {index}: expected ANBERNIC-keys with MENU (8) and a hat"
                );
                return None;
            }
            Some(stick)
        }
        Err(err) => {
            eprintln!("Cannot open joystick {index}: {err}");
            None
        }
    }
}

pub fn open_core(path: &std::path::Path) -> Result<retroflux_libretro::LibretroCore, String> {
    #[allow(unsafe_code)]
    // SAFETY: Only the trusted installation or an explicit --trusted-core
    // can supply the path. The host joins each worker before reloading.
    unsafe { retroflux_libretro::LibretroCore::open_reusable(path) }.map_err(|e| e.to_string())
}

pub fn start(
    plan: LaunchPlan,
    api: HardwareApi,
    wake: impl Fn() + Send + 'static,
) -> Result<Game, String> {
    let plan = match api {
        HardwareApi::SharedGles(_) => plan.prefer_rgb565(),
        _ => plan,
    };
    plan.start(
        move |path| {
            let mut core = open_core(path)?;
            core.set_hardware_api(api);
            Ok(core)
        },
        wake,
    )
}

pub fn run(
    storage: Storage,
    fullscreen: bool,
    ready: Option<PathBuf>,
    trusted: Option<(PathBuf, String)>,
    session: Option<crate::session::Reader>,
    power: Option<std::os::unix::net::UnixStream>,
) -> AppResult<()> {
    let device = storage.device;
    eprintln!("Retroflux device: {device:?}");
    let sdl = sdl2::init()?;
    let mapping = trusted
        .map(|(path, types)| Mapping::new(&path, &types, &storage.roms))
        .transpose()?;
    let mut app = storage.application(mapping.iter().flat_map(Mapping::extensions))?;
    let resolver = retroflux_handheld::resolver(&storage, mapping.as_ref())?;
    app.set_resolver(resolver.clone());
    let mut screens = Screens::open(device, fullscreen, &mut app)?;
    let events = sdl.event()?;
    let mut pump = sdl.event_pump()?;
    let joysticks = sdl.joystick()?;
    let mut stick = (0..joysticks.num_joysticks()?).find_map(|i| open(device, &joysticks, i));
    if fullscreen && stick.is_none() {
        return Err(format!("Missing {device:?} controller").into());
    }
    let library_vulkan = screens.library_vulkan.clone();
    let (started, queued) = std::sync::mpsc::channel();
    let wakes = Wakes::default();
    let standalone = standalone::directory(power.is_some());
    let mut power = power
        .map(|stream| {
            crate::power::Client::start(stream, standalone.is_some(), wakes.sender(&events))
        })
        .transpose()?;
    if standalone.is_some() {
        app.require_resume_after_wake();
    }
    let mut hint = standalone
        .as_deref()
        .map(standalone::prepare)
        .transpose()?
        .flatten();
    let mut wait_release = standalone.is_some();
    let mut sleep_redraw = false;
    let mut quitting = false;
    let granted = session
        .as_ref()
        .is_some_and(|reader| reader.has_brightness || reader.has_speaker_volume);
    let shortcuts = |pad: Option<&Joystick>| {
        pad.is_some_and(|pad| {
            device_keys(
                device,
                granted,
                &pad.name(),
                pad.num_buttons(),
                pad.num_axes(),
                pad.num_hats(),
            )
        })
    };
    let mut controls = Controls::new(device);
    controls.device_keys = shortcuts(stick.as_ref());
    let start = |plan| -> Result<Game, String> {
        let (game, display) = drivers::start(plan, library_vulkan.get(), wakes.sender(&events))?;
        started.send(display).map_err(|_| "display closed")?;
        Ok(game)
    };
    let mut host = Session::new(app, device.size(), ready, |launch| {
        start(resolver.plan(launch)?)
    });
    // Publish only an observed library renderer, including after fallback
    // when a game gives the display back to the library.
    let identity = session.as_ref().and_then(|reader| reader.identity.clone());
    let publish_info = |app: &mut retroflux_frontend::Application<Game>| {
        if let Some((model, firmware)) = &identity {
            app.set_device_info(retroflux_frontend::menu::DeviceInfo {
                model: model.clone(),
                firmware: firmware.clone(),
                library_renderer: if library_vulkan.get() {
                    "Vulkan"
                } else {
                    "OpenGL ES"
                },
            });
        }
    };
    publish_info(&mut host.app);
    if let Some(reader) = session {
        if reader.has_brightness {
            let brightness = reader.clone();
            let provider = move |level| brightness.brightness(level);
            if standalone.is_some() {
                host.app.set_live_brightness_provider(provider);
            } else {
                host.app.set_brightness_provider(provider);
            }
        }
        if reader.has_speaker_volume {
            let volume = reader.clone();
            let provider = move |level| volume.speaker_volume(level);
            if reader.live_volume {
                host.app.set_live_speaker_volume_provider(provider);
            } else {
                host.app.set_speaker_volume_provider(provider);
            }
        }
        host.app.set_battery_reader(move || reader.battery());
    }
    let keyboard = sdl.keyboard();
    let input_active = |screens: &Screens| {
        screens
            .drawable
            .input_active(screens.window_id(), keyboard.focused_window_id())
    };
    host.set_focused(input_active(&screens));
    // Cancel pending requests before Game's join on every exit, including
    // propagation of a draw error. The actual windows outlive both.
    let launches = queued;
    let mut pending: Option<Pending> = None;
    let mut refresh_millihertz = screens.refresh();
    host.app.set_display_refresh_millihertz(refresh_millihertz);
    let result = (|| -> AppResult<()> {
        'main: loop {
            if let Some(launch) = &mut pending {
                host.advance(&mut launch.display);
            } else {
                match screens.panel.as_mut().expect("library presenter") {
                    Renderer::Gles(p) => host.advance(p.as_mut()),
                    Renderer::Vulkan(p) => host.advance(p.as_mut()),
                }
            }
            let previous_window = screens.window_id();
            if pending.is_some() && !host.app.playing() {
                pending = None;
                screens.restore(&mut host.app)?;
                publish_info(&mut host.app);
            }
            if !host.inhibited()
                && let Some(bytes) = &hint
                && let std::task::Poll::Ready(plan) = host.app.cold_resume(bytes)
            {
                hint = None;
                if let Some(plan) = plan {
                    eprintln!("Standalone: restoring selected game");
                    host.app.start(start(plan));
                } else {
                    eprintln!("Standalone: resume hint ignored");
                }
                host.dirty = true;
            }
            if let Ok(launch) = launches.try_recv() {
                pending = Some(launch);
            }
            let ready = match &mut pending {
                Some(launch) => screens.service(launch, &mut host.app)?,
                None => true,
            };
            if screens.window_id() != previous_window {
                screens.drawable.reset();
                controls.reset();
                host.set_focused(input_active(&screens));
                if host.focused() {
                    host.reset();
                }
                host.dirty = true;
                refresh_millihertz = screens.refresh();
                host.app.set_display_refresh_millihertz(refresh_millihertz);
            }
            let timeout = if ready && screens.drawable.suspended.load(Ordering::Acquire) {
                // Keep dirty work for restoration without spinning on a past deadline.
                1000
            } else if ready {
                let inhibited = host.inhibited();
                host.render_with(|app, _, before| {
                    // Only resubmit a native Pause after a missed swap.
                    if inhibited
                        && let Some(launch) = &pending
                        && launch.display.active() == Some(true)
                    {
                        if sleep_redraw {
                            let result = launch.display.overlay_redraw();
                            if result != Some(false) {
                                return Ok(retroflux_frontend::Draw {
                                    retry: result.is_none(),
                                    ..Default::default()
                                });
                            }
                        }
                        sleep_redraw = true;
                    }
                    let mut draw = screens.draw(pending.as_mut(), app, before)?;
                    draw.retry |= sleep_redraw;
                    Ok(draw)
                })?
            } else {
                // Also service requests when an SDL notice couldn't be queued.
                16
            };
            // Native redraws are asynchronous and don't wake SDL on success.
            let restoring = power
                .as_ref()
                .is_some_and(|client| client.waiting_for_release());
            let first = pump.wait_event_timeout(if wait_release || restoring {
                timeout.min(16)
            } else {
                timeout
            });
            let mut check_display = false;
            let mut drained = 0;
            for event in first.into_iter().chain(pump.poll_iter()).take(128) {
                drained += 1;
                let id = stick.as_ref().map(Joystick::instance_id);
                match event {
                    // Failed startup windows can leave focus or close events queued.
                    SdlEvent::Window { window_id, .. }
                        if Some(window_id) != screens.window_id() =>
                    {
                        continue;
                    }
                    SdlEvent::Quit { .. }
                    | SdlEvent::Window {
                        win_event: WindowEvent::Close,
                        ..
                    } => {
                        if !host.inhibited() {
                            break 'main;
                        }
                        quitting = true;
                    }
                    SdlEvent::Display { .. } => check_display = true,
                    SdlEvent::Window { win_event, .. } => {
                        screens.drawable.update(win_event);
                        check_display |= matches!(
                            win_event,
                            WindowEvent::DisplayChanged(_)
                                | WindowEvent::Moved(..)
                                | WindowEvent::Resized(..)
                                | WindowEvent::SizeChanged(..)
                                | WindowEvent::FocusGained
                                | WindowEvent::Restored
                        );
                        let focused = match win_event {
                            WindowEvent::FocusLost | WindowEvent::Minimized => false,
                            // Restoring a window need not generate a focus event.
                            WindowEvent::FocusGained
                            | WindowEvent::Exposed
                            | WindowEvent::Restored
                            | WindowEvent::Maximized => input_active(&screens),
                            WindowEvent::SizeChanged(..) | WindowEvent::Resized(..) => {
                                host.focused()
                            }
                            _ => continue,
                        };
                        if host.focused() && !focused {
                            controls.reset();
                        }
                        host.set_focused(focused);
                        host.dirty = true;
                    }
                    SdlEvent::JoyDeviceRemoved { which, .. } if Some(which) == id => {
                        stick = None;
                        controls.reset();
                        host.reset();
                    }
                    SdlEvent::JoyDeviceAdded { which, .. } if stick.is_none() => {
                        stick = open(device, &joysticks, which);
                        controls.device_keys = shortcuts(stick.as_ref());
                    }
                    _ if wakes.received(&event) => host.dirty |= host.app.playing(),
                    _ if !wait_release && host.focused() && !host.inhibited() => {
                        if let Some(action) = controls.handle(&event, id) {
                            if let Some(client) = &mut power {
                                client.interaction();
                            }
                            if !host.handle(action) {
                                break 'main;
                            }
                        }
                    }
                    _ => (),
                }
            }
            let inhibited = host.inhibited();
            let available = ready && !screens.drawable.suspended.load(Ordering::Acquire);
            let neutral = || {
                drained < 128
                    && pump.keyboard_state().pressed_scancodes().next().is_none()
                    && stick.as_ref().is_some_and(|pad| {
                        pad.attached()
                            && (0..pad.num_buttons()).all(|i| matches!(pad.button(i), Ok(false)))
                            && (0..pad.num_hats()).all(|i| {
                                matches!(pad.hat(i), Ok(sdl2::joystick::HatState::Centered))
                            })
                    })
            };
            // Drain startup presses (including dedicated Menu edges) through a
            // successful Pause swap. A native overlay isn't a core frame.
            if wait_release
                && hint.is_none()
                && available
                && host.focused()
                && !inhibited
                && !host.dirty
                && neutral()
                && pending
                    .as_ref()
                    .is_none_or(|p| p.display.active() != Some(true) || p.display.redraws() > 0)
            {
                controls.reset();
                host.reset();
                wait_release = false;
                if host.app.playing() {
                    eprintln!("Standalone: Pause ready");
                }
            }
            if !crate::power::Client::service(&mut power, &mut host, available, neutral)? {
                break;
            }
            if inhibited != host.inhibited() {
                sleep_redraw = false;
                controls.reset();
            }
            if quitting && !host.inhibited() {
                break;
            }
            if check_display {
                let rate = screens.refresh();
                if rate != refresh_millihertz {
                    refresh_millihertz = rate;
                    host.app.set_display_refresh_millihertz(rate);
                }
            }
        }
        Ok(())
    })();
    drop(launches);
    drop(pending);
    standalone::shutdown(standalone.as_deref(), &mut host.app, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_without_focus_event_uses_current_keyboard_focus() {
        let mut drawable = Drawable::default();
        let window = Some(7);
        drawable.update(WindowEvent::Minimized);
        drawable.update(WindowEvent::FocusGained);
        assert!(!drawable.input_active(window, window));
        drawable.update(WindowEvent::Restored);
        assert!(!drawable.input_active(window, None));
        assert!(drawable.input_active(window, window));
    }

    #[test]
    fn driver_switch_does_not_inherit_the_previous_windows_focus() {
        let mut drawable = Drawable::default();
        drawable.update(WindowEvent::Minimized);
        drawable.reset();
        assert!(!drawable.input_active(Some(8), Some(7)));
        assert!(drawable.input_active(Some(8), Some(8)));
        assert!(drawable.input_active(None, None));
    }

    #[test]
    fn minimized_suspends_host_and_worker_until_drawable_again() {
        let mut drawable = Drawable::default();
        let worker = drawable.suspended.clone();
        drawable.update(WindowEvent::FocusLost);
        assert!(!worker.load(Ordering::Acquire));
        drawable.update(WindowEvent::Minimized);
        for event in [
            WindowEvent::Exposed,
            WindowEvent::FocusGained,
            WindowEvent::SizeChanged(640, 480),
        ] {
            drawable.update(event);
            assert!(worker.load(Ordering::Acquire));
        }
        drawable.update(WindowEvent::Restored);
        assert!(!worker.load(Ordering::Acquire));
        drawable.update(WindowEvent::Resized(0, 480));
        assert!(worker.load(Ordering::Acquire));
        drawable.update(WindowEvent::SizeChanged(640, 480));
        assert!(!worker.load(Ordering::Acquire));
        drawable.update(WindowEvent::Minimized);
        drawable.reset();
        assert!(!worker.load(Ordering::Acquire));
    }

    #[test]
    fn anbernic_requires_its_builtin_pad_with_menu_and_dpad() {
        let device = Device::Rg40xxV;
        assert!(accepts_pad(device, "ANBERNIC-keys", 12, 1));
        assert!(!accepts_pad(device, "USB gamepad", 12, 1));
        assert!(!accepts_pad(device, "ANBERNIC-keys", 8, 1));
        assert!(!accepts_pad(device, "ANBERNIC-keys", 12, 0));
        assert!(accepts_pad(Device::Brick, "USB gamepad", 8, 0));
    }

    #[test]
    fn device_keys_require_the_supervised_controller_layout() {
        let v = Device::Rg40xxV;
        let name = "ANBERNIC-keys";
        assert!(device_keys(v, true, name, 17, 4, 1));
        assert!(!device_keys(v, false, name, 17, 4, 1));
        assert!(!device_keys(Device::Brick, true, name, 17, 4, 1));
        assert!(!device_keys(v, true, "ANBERNIC-keys USB", 17, 4, 1));
        assert!(!device_keys(v, true, name, 18, 4, 1));
        assert!(!device_keys(v, true, name, 17, 2, 1));
        assert!(!device_keys(v, true, name, 17, 4, 2));
    }

    #[test]
    fn a_stalled_display_queues_one_wake_ahead_of_quit() {
        let sdl = sdl2::init().unwrap();
        let events = sdl.event().unwrap();
        let mut pump = sdl.event_pump().unwrap();
        let wakes = Wakes::default();
        let wake = wakes.sender(&events);
        for _ in 0..10_000 {
            wake();
        }
        // An unrelated event must not rearm the producer while its notice is queued.
        let quit = SdlEvent::Quit { timestamp: 0 };
        assert!(!wakes.received(&quit));
        wake();
        events.push_event(quit).unwrap();
        let mut queued = pump
            .poll_iter()
            .filter(|event| matches!(event, SdlEvent::User { .. } | SdlEvent::Quit { .. }));
        assert!(wakes.received(&queued.next().unwrap()));
        assert!(matches!(queued.next(), Some(SdlEvent::Quit { .. })));
        assert!(queued.next().is_none());
        wake();
        assert!(pump.poll_iter().any(|event| wakes.received(&event)));
    }
}
