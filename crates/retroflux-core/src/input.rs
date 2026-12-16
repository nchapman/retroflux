#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Device {
    Joypad,
    Analog,
    Mouse,
    Keyboard,
    Pointer,
    LightGun,
}

/// Device-local index (e.g. which stick) and control (e.g. which axis).
/// The port is separate because multiple players can use the same control.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Control {
    pub device: Device,
    pub index: u32,
    pub id: u32,
}

pub trait InputSource {
    fn poll(&mut self);
    fn state(&self, port: u32, control: Control) -> i16;
}
