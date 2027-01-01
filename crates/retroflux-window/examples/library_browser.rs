//! cargo run -p retroflux-window --example library_browser -- [directory]
//! A read-only browser for small local libraries. No core or game is loaded.

use std::error::Error;
use std::mem;

use retroflux_library::{Catalog, Entry};
use retroflux_ui::{
    Color, Frame, ListState, Navigation, Renderer, Ui, Viewport, column, list, row, text,
};
use retroflux_video::{Presenter, Scale};
use retroflux_window::{Action, Application, KeyCode, Window, WindowEvent, run_ui};
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, TouchPhase};
use winit::keyboard::PhysicalKey;

const EXTENSIONS: &[&str] = &["gb", "gbc", "gba", "nes", "sfc", "zip"];

fn main() -> Result<(), Box<dyn Error>> {
    let root = std::env::args_os().nth(1).unwrap_or_else(|| ".".into());
    // Share the in-memory SQLite catalog across pages; this viewer never commits edits.
    let catalog = Catalog::new(root.into(), Default::default());
    let entries = catalog.read_root(EXTENSIONS)?;
    let attributes = Window::default_attributes()
        .with_title("Pocket shelf")
        .with_inner_size(LogicalSize::new(720, 500));
    run_ui(attributes, |window| {
        Ok(Browser {
            catalog,
            page: Page::new("Library".into(), entries),
            parents: vec![],
            ui: Ui::default(),
            presenter: Presenter::new(window, Scale::Fit)?,
            renderer: None,
            frame: None,
            cursor: None,
            retrying: false,
        })
    })
}

struct Page {
    title: String,
    entries: Vec<Entry>,
    selection: ListState,
    detail: String,
}

impl Page {
    fn new(title: String, entries: Vec<Entry>) -> Self {
        let detail = if entries.is_empty() {
            "Empty folder"
        } else {
            "Enter: inspect"
        };
        Self {
            title,
            entries,
            selection: ListState::default(),
            detail: detail.into(),
        }
    }

    fn layout(&mut self, ui: &mut Ui, viewport: Viewport) -> Frame<usize> {
        let entries = &self.entries;
        let items = list(&mut self.selection, entries.len(), 38.0, |i, selected| {
            let prefix = if matches!(entries[i], Entry::Folder(_)) {
                "+ "
            } else {
                ""
            };
            let item = row([text(format!("{prefix}{}", entries[i].name()), 21.0)])
                .padding_x(10.0)
                .on_click(i);
            if selected {
                item.background(Color::rgb(35, 95, 125)).radius(8.0)
            } else {
                item
            }
        });
        ui.layout(
            viewport,
            column([
                text(self.title.as_str(), 28.0).bold(),
                items,
                text(format!("Esc: back/quit   |   {}", self.detail), 16.0),
            ])
            .padding(18.0)
            .gap(12.0)
            .background(Color::rgb(16, 25, 42)),
        )
    }
}

struct Browser {
    catalog: Catalog,
    page: Page,
    parents: Vec<Page>,
    ui: Ui,
    presenter: Presenter,
    renderer: Option<Renderer>,
    frame: Option<Frame<usize>>,
    cursor: Option<PhysicalPosition<f64>>,
    retrying: bool,
}

impl Browser {
    fn open(&mut self, index: usize) {
        self.page.selection.select(index);
        match &self.page.entries[index] {
            Entry::Game(game) => self.page.detail = game.path.display().to_string(),
            Entry::Folder(folder) => match self.catalog.read_folder(folder, EXTENSIONS) {
                Ok(entries) => {
                    let next = Page::new(folder.name.clone(), entries);
                    self.parents.push(mem::replace(&mut self.page, next));
                }
                Err(error) => self.page.detail = error.to_string(),
            },
        }
    }

    fn click(&mut self, position: PhysicalPosition<f64>) -> Action {
        if let Some(&index) = self
            .frame
            .as_ref()
            .and_then(|f| f.hit_test(position.x as f32, position.y as f32))
        {
            self.open(index);
            self.frame = None;
            return Action::Redraw;
        }
        Action::Continue
    }
}

impl Application for Browser {
    fn window_event(&mut self, event: &WindowEvent) -> Action {
        match event {
            WindowEvent::CursorMoved { position, .. } => self.cursor = Some(*position),
            WindowEvent::CursorLeft { .. } | WindowEvent::Focused(false) => self.cursor = None,
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state: ElementState::Pressed,
                ..
            } => {
                if let Some(position) = self.cursor {
                    return self.click(position);
                }
            }
            WindowEvent::Touch(touch) if touch.phase == TouchPhase::Started => {
                return self.click(touch.location);
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic: false,
                ..
            } if event.state.is_pressed() => {
                let PhysicalKey::Code(key) = event.physical_key else {
                    return Action::Continue;
                };
                match key {
                    KeyCode::ArrowUp | KeyCode::ArrowDown => {
                        let direction = if key == KeyCode::ArrowUp {
                            Navigation::Up
                        } else {
                            Navigation::Down
                        };
                        if !self.page.selection.navigate(direction) {
                            return Action::Continue;
                        }
                        self.page.detail = "Enter: inspect".into();
                    }
                    KeyCode::Enter if !event.repeat => {
                        if let Some(index) = self.page.selection.selected() {
                            self.open(index);
                        }
                    }
                    KeyCode::Escape if !event.repeat => {
                        let Some(parent) = self.parents.pop() else {
                            return Action::Exit;
                        };
                        self.page = parent;
                    }
                    _ => return Action::Continue,
                }
                self.frame = None;
                return Action::Redraw;
            }
            _ => {}
        }
        Action::Continue
    }

    fn draw(&mut self, window: &Window) -> Result<(), Box<dyn Error>> {
        let size = window.inner_size();
        let Some(viewport) = Viewport::new(size.width, size.height, 480.0, 1.0) else {
            return Ok(());
        };
        let frame = self.page.layout(&mut self.ui, viewport);
        let drawn = self.presenter.draw_composite(
            size.into(),
            None,
            |device, queue, format, view| {
                let renderer = self
                    .renderer
                    .get_or_insert_with(|| Renderer::new(device, format));
                renderer.render_to_view(
                    device,
                    queue,
                    view,
                    &mut self.ui,
                    &frame,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                )?;
                Ok(())
            },
            || window.pre_present_notify(),
        )?;
        // Retry a stale surface once, without spinning if the window is hidden.
        if !drawn && !self.retrying {
            window.request_redraw();
        }
        self.retrying = !drawn;
        self.frame = drawn.then_some(frame);
        Ok(())
    }
}
