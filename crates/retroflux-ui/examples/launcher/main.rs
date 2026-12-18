//! An example browser. Only the host knows about winit, gamepads and surfaces.

mod graphics;
mod host;
mod menu;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    host::run()
}
