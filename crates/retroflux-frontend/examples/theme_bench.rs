//! Headless theme probe. No ROMs, native cores, window or device required.
use std::hint::black_box;
use std::path::Path;
use std::time::{Duration, Instant};

use retroflux_frontend::menu::{Menu, Message, Movement, ThemeSettings};
use retroflux_theme::Theme;
use retroflux_ui::{Frame, Navigation, SoftwareRenderer, Ui, Viewport};

fn connect(menu: &mut Menu) {
    let owner = std::thread::current();
    menu.set_waker(std::sync::Arc::new(move || owner.unpark()));
}

fn settle(menu: &mut Menu, ui: &mut Ui, viewport: Viewport) -> Frame<Message> {
    let start = Instant::now();
    let mut frame = menu.layout(ui, viewport);
    while menu.loading() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "theme didn't settle"
        );
        if menu.update() {
            frame = menu.layout(ui, viewport);
        } else if menu.loading() {
            // Use the native-host contract rather than busy-polling a core
            // against the worker whose latency we're trying to measure.
            let end = start + Duration::from_secs(15);
            let mut due = menu.deadline().unwrap_or(end).min(end);
            if menu.needs_tick() {
                due = due.min(Instant::now() + Duration::from_millis(30));
            }
            std::thread::park_timeout(due.saturating_duration_since(Instant::now()));
        }
    }
    frame
}

fn measure(label: &str, n: u32, mut run: impl FnMut()) {
    let start = Instant::now();
    for _ in 0..n {
        run();
    }
    println!("{label}: {:?} mean ({n} iterations)", start.elapsed() / n);
}

// Model the host's deadline-driven rendering separately from the tight
// layout loop. Include a single move and the idle tail after it settles.
fn motion(
    menu: &mut Menu,
    ui: &mut Ui,
    viewport: Viewport,
    renderer: &mut SoftwareRenderer,
    pixels: &mut [u16],
    width: usize,
) -> retroflux_frontend::AppResult<()> {
    let start = Instant::now();
    let end = start + Duration::from_secs(1);
    let mut costs = Vec::new();
    let mut dirty = menu.navigate(Movement::List(Navigation::Down), false);
    while Instant::now() < end {
        let before = Instant::now();
        if menu.update() || dirty {
            dirty = false;
            let frame = menu.layout(ui, viewport);
            renderer.draw(ui, &frame, pixels, width)?;
            costs.push(before.elapsed());
        }
        let deadline = menu.deadline().unwrap_or(end).min(end);
        std::thread::park_timeout(deadline.saturating_duration_since(Instant::now()));
    }
    costs.sort_unstable();
    if !costs.is_empty() {
        println!(
            "one move, 1s window: {} redraws, median {:?}, p95 {:?} (update + layout + RGB565)",
            costs.len(),
            costs[costs.len() / 2],
            costs[costs.len() * 95 / 100]
        );
    }
    Ok(())
}

// Measure the actual shared navigation, not just SQL reads. Include worker
// completion, active writes and artwork, not the cursor idle timer or index build.
fn indexed(
    managed: bool,
    theme: Option<&Path>,
    settings: ThemeSettings,
    viewport: Viewport,
) -> retroflux_frontend::AppResult<()> {
    use retroflux_frontend::environment::catalog::{Mode, Policy};
    use retroflux_library::Catalog;
    use std::fs;
    let home = tempfile::tempdir()?;
    let root = home.path().join("roms");
    let state = home.path().join("state");
    fs::create_dir(&state)?;
    fs::create_dir(home.path().join("ES-DE"))?;
    fs::create_dir_all(root.join("gb"))?;
    for i in 0..2000 {
        fs::write(root.join(format!("gb/Game {i:04}.gb")), [])?;
    }
    let policy = Policy::new(Mode::BrowseOnly, []);
    let mut menu = if managed {
        let library = retroflux_frontend::Library {
            root,
            options: Default::default(),
        };
        Menu::catalog(library, home.path().into(), &policy)
    } else {
        let catalog = Catalog::open_working(root, Default::default(), &state)?;
        catalog.index_all_games(policy.extensions())?;
        Menu::indexed(catalog, home.path().into(), &policy)?
    };
    if let Some(path) = theme {
        menu.set_theme(path, settings)?;
    }
    connect(&mut menu);
    let mut ui = retroflux_frontend::ui::new();
    let start = Instant::now();
    settle(&mut menu, &mut ui, viewport);
    println!("Root, first settled frame: {:?}", start.elapsed());
    let start = Instant::now();
    menu.apply(Message::Browse(1));
    let frame = settle(&mut menu, &mut ui, viewport);
    assert_eq!(frame.confirm(), Some(&Message::Browse(0)));
    println!(
        "All Games (2000), first settled frame: {:?}",
        start.elapsed()
    );
    for (name, jump) in [("scroll", false), ("jump", true)] {
        let mut times = Vec::new();
        for i in 0..100 {
            let nav = if !jump {
                Navigation::Down
            } else if i % 2 == 0 {
                Navigation::Last
            } else {
                Navigation::First
            };
            let start = Instant::now();
            assert!(menu.navigate(Movement::List(nav), false));
            let frame = settle(&mut menu, &mut ui, viewport);
            times.push(start.elapsed());
            if jump {
                assert_eq!(
                    frame.confirm(),
                    Some(&Message::Browse(if i % 2 == 0 { 1999 } else { 0 }))
                );
            }
        }
        times.sort_unstable();
        println!(
            "{name}, input to settled layout: median {:?}, p95 {:?}",
            times[50], times[95]
        );
    }
    menu.shutdown()?;
    Ok(())
}

fn main() -> retroflux_frontend::AppResult<()> {
    let mut args = std::env::args().skip(1).peekable();
    let managed = args.next_if(|s| s == "--managed").is_some();
    let use_index = managed || args.next_if(|s| s == "--indexed").is_some();
    let dir = args
        .next()
        .ok_or("usage: theme_bench (THEME_DIR [VARIANT] | --clean) [WIDTH HEIGHT]")?;
    let path = Path::new(&dir);
    let stock = dir == "--clean";
    let settings = ThemeSettings {
        // Repeated selections measure steady-state frames, not animation starts.
        transitions: "builtin-instant".into(),
        variant: if stock {
            String::new()
        } else {
            args.next().unwrap_or_default()
        },
        ..Default::default()
    };
    let w = args.next().map(|s| s.parse()).transpose()?.unwrap_or(640);
    let h = args.next().map(|s| s.parse()).transpose()?.unwrap_or(480);
    let viewport = Viewport::new(w, h, 480., 1.).ok_or("invalid viewport")?;
    if use_index {
        return indexed(managed, (!stock).then_some(path), settings, viewport);
    }
    let aspect = w as f32 / h as f32;
    let mut menu = Menu::new(None, false);
    if !stock {
        let start = Instant::now();
        let mut theme = Theme::open(path)?;
        let snes = theme.compile("snes", "Super Nintendo", &settings, aspect)?;
        println!(
            "{w}×{h}, {:?}: manifest + first compilation {:?}",
            snes.selection,
            start.elapsed()
        );
        for view in ["system", "gamelist"] {
            assert!(
                snes.view(view)
                    .iter()
                    .any(|e| matches!(e.kind.as_str(), "textlist" | "grid" | "carousel")),
                "no {view} primary"
            );
        }
        measure("cached XML → views", 100, || {
            black_box(
                theme
                    .compile("snes", "Super Nintendo", &settings, aspect)
                    .unwrap(),
            );
        });

        menu.set_theme(path, settings)?;
    }
    connect(&mut menu);
    let mut ui = retroflux_frontend::ui::new();
    let mut renderer = SoftwareRenderer::default();
    let mut pixels = vec![0; w as usize * h as usize];
    for label in ["system", "gamelist"] {
        let start = Instant::now();
        let frame = settle(&mut menu, &mut ui, viewport);
        println!(
            "{label} first layout through settled assets: {:?}",
            start.elapsed()
        );
        renderer.draw(&mut ui, &frame, &mut pixels, w as usize)?;
        if let Some(out) = std::env::var_os("THEME_PREVIEW_DIR") {
            let mut bytes = format!("P6\n{w} {h}\n255\n").into_bytes();
            for &p in &pixels {
                bytes.extend([(p >> 8) as u8 & 248, (p >> 3) as u8 & 252, (p << 3) as u8]);
            }
            std::fs::write(Path::new(&out).join(format!("{label}.ppm")), bytes)?;
        }
        measure(&format!("{label} RGB565 draw"), 30, || {
            renderer
                .draw(&mut ui, &frame, black_box(&mut pixels), w as usize)
                .unwrap()
        });
        if stock && label == "gamelist" {
            use retroflux_ui::clean::{Direction, Transition};
            for effect in [Transition::Reveal, Transition::Fade] {
                let mut ms = 0;
                measure(
                    &format!("{} overlay + RGB565 draw", effect.name()),
                    30,
                    || {
                        let overlay = effect
                            .overlay(Direction::Launch, Duration::from_millis(ms), &frame)
                            .unwrap();
                        renderer
                            .draw(&mut ui, &overlay, black_box(&mut pixels), w as usize)
                            .unwrap();
                        ms += 16;
                    },
                );
            }
        }
        motion(
            &mut menu,
            &mut ui,
            viewport,
            &mut renderer,
            &mut pixels,
            w as usize,
        )?;
        let movement = Movement::List(Navigation::Down);
        for _ in 0..10 {
            menu.navigate(movement, false);
            settle(&mut menu, &mut ui, viewport);
        }
        measure(&format!("{label} warm selection + layout"), 500, || {
            menu.navigate(movement, false);
            black_box(menu.layout(&mut ui, viewport));
        });
        if label == "system" {
            menu.apply(*frame.confirm().ok_or("missing system focus")?);
        }
    }
    Ok(())
}
