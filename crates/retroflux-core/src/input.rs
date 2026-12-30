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

/// RetroPad stick indices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnalogStick {
    Left = 0,
    Right = 1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnalogAxis {
    X = 0,
    Y = 1,
}

impl Control {
    pub const fn analog(stick: AnalogStick, axis: AnalogAxis) -> Self {
        Self {
            device: Device::Analog,
            index: stick as u32,
            id: axis as u32,
        }
    }

    pub const fn analog_button(button: Button) -> Self {
        Self {
            device: Device::Analog,
            index: 2,
            id: button as u32,
        }
    }
}

/// Virtual joypad buttons, ordered by the control IDs used by the core contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Button {
    B,
    Y,
    Select,
    Start,
    Up,
    Down,
    Left,
    Right,
    A,
    X,
    L,
    R,
    L2,
    R2,
    L3,
    R3,
}

impl Button {
    pub const ALL: [Self; 16] = [
        Self::B,
        Self::Y,
        Self::Select,
        Self::Start,
        Self::Up,
        Self::Down,
        Self::Left,
        Self::Right,
        Self::A,
        Self::X,
        Self::L,
        Self::R,
        Self::L2,
        Self::R2,
        Self::L3,
        Self::R3,
    ];
}

impl std::str::FromStr for Button {
    type Err = String;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        const NAMES: [&str; Button::ALL.len()] = [
            "b", "y", "select", "start", "up", "down", "left", "right", "a", "x", "l", "r", "l2",
            "r2", "l3", "r3",
        ];
        Self::ALL
            .into_iter()
            .find(|&b| NAMES[b as usize].eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("unknown virtual button '{name}'"))
    }
}

impl Button {
    pub const fn control(self) -> Control {
        Control {
            device: Device::Joypad,
            index: 0,
            id: self as u32,
        }
    }
}

/// All digital controls from one port at a single poll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Joypad(pub u16);

impl Joypad {
    pub fn pressed(self, button: Button) -> bool {
        self.0 & (1 << button as usize) != 0
    }

    /// Fallback for sources without a native bitmask operation.
    pub fn read(input: &(impl InputSource + ?Sized), port: u32) -> Self {
        let mut bits = 0;
        for button in Button::ALL {
            if input.state(port, button.control()) != 0 {
                bits |= 1 << button as usize;
            }
        }
        Self(bits)
    }
}

pub trait InputSource {
    /// Read without advancing the current input snapshot.
    fn joypad(&self, port: u32) -> Joypad {
        Joypad::read(self, port)
    }

    /// Device classes this source can supply, independent of current button state.
    /// By default no support is advertised; individual queries still work.
    fn supported_devices(&self) -> &[Device] {
        &[]
    }

    /// Exclusive upper bound on active ports, or `None` if unknown.
    fn max_users(&self) -> Option<u32> {
        None
    }

    fn poll(&mut self);
    fn state(&self, port: u32, control: Control) -> i16;
}
