//! A fixed ABI size doesn't identify the encoding. In particular, ordinary
//! disk saves must never supply the persistence suffix for a rollback restore.
use retroflux_core::MAX_STATE_BYTES;
use retroflux_sdk::{Emulator, NativeSession, StateContext};

const MAGIC: &[u8] = b"RFXSTATE";
const VERSION: u8 = 1;

#[derive(Default)]
pub(super) struct StateFormat {
    pub capacity: usize,
    machine: usize,
    // Empty for ordinary-only cores, which retain their original wire format.
    layout: Vec<u8>,
}

impl StateFormat {
    pub fn new<E: Emulator>(session: &NativeSession<E>) -> Self {
        let machine = session.state_bytes();
        let mut format = Self {
            capacity: machine,
            machine,
            layout: Vec::new(),
        };
        let complete = session.state_bytes_for(StateContext::SameInstance);
        if complete == 0 {
            return format;
        }

        // Compare the entire layout on restore, including equal-size regions
        // with different IDs or boundaries. The SDK bounds all sizes to 256 MiB.
        let mut layout = MAGIC.to_vec();
        layout.push(VERSION);
        for size in [machine, session.battery().len(), session.rtc().len()] {
            layout.extend_from_slice(&(size as u32).to_be_bytes());
        }
        for (id, bytes) in session.subsystem_memory() {
            layout.extend_from_slice(&id.to_be_bytes());
            layout.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
        }
        let capacity = layout.len() + 1 + complete;
        if capacity <= MAX_STATE_BYTES {
            format.layout = layout;
            format.capacity = capacity;
        }
        format
    }

    pub fn temporary(&self) -> bool {
        !self.layout.is_empty()
    }

    pub fn output<'a>(&self, context: StateContext, bytes: &'a mut [u8]) -> Option<&'a mut [u8]> {
        if !self.temporary() {
            return (context == StateContext::Normal).then_some(bytes);
        }
        let (header, rest) = bytes.split_at_mut(self.layout.len());
        header.copy_from_slice(&self.layout);
        rest[0] = tag(context);
        Some(&mut rest[1..])
    }

    pub fn accepts_size(&self, len: usize) -> bool {
        len == self.capacity || len == self.machine
    }

    pub fn input<'a>(&self, context: StateContext, bytes: &'a [u8]) -> Option<&'a [u8]> {
        if bytes.len() == self.machine {
            // Legacy raw machine states predate temporary contexts. Don't
            // interpret a truncated framed snapshot as a legacy machine.
            let prefix = &self.layout[..self.layout.len().min(self.machine)];
            return (context == StateContext::Normal
                && (!self.temporary() || !bytes.starts_with(prefix)))
            .then_some(bytes);
        }
        let (&actual, payload) = bytes.strip_prefix(self.layout.as_slice())?.split_first()?;
        (actual == tag(context)).then_some(payload)
    }
}

fn tag(context: StateContext) -> u8 {
    match context {
        StateContext::Normal => 0,
        StateContext::SameInstance => 1,
        StateContext::SameBinary => 2,
        StateContext::Rollback => 3,
    }
}
