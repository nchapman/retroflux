use super::{
    Cell, CoreError, Emulator, MAX_STATE_BYTES, NativeSession, StateContext, StatePortability,
    StateSupport,
};

impl<E: Emulator> NativeSession<E> {
    fn persistent_regions(&self) -> impl Iterator<Item = &[Cell<u8>]> {
        [self.battery(), self.rtc()]
            .into_iter()
            .chain(self.subsystem_memory().map(|(_, bytes)| bytes))
    }

    /// Exact size for a use, or zero if unsupported. Temporary states include
    /// save RAM, RTC and component saves in declaration order after the machine.
    pub fn state_bytes_for(&self, context: StateContext) -> usize {
        if self.state_bytes == 0 || context == StateContext::Normal {
            return self.state_bytes;
        }
        if E::STATE_SUPPORT == StateSupport::Basic
            || (context == StateContext::Rollback
                && E::STATE_SUPPORT != StateSupport::Deterministic)
            || (context == StateContext::SameBinary
                && E::STATE_PORTABILITY == StatePortability::SameSession)
        {
            return 0;
        }
        self.persistent_regions()
            .try_fold(self.state_bytes, |size, region| {
                size.checked_add(region.len())
            })
            .filter(|size| *size <= MAX_STATE_BYTES)
            .unwrap_or(0)
    }

    /// Capture a snapshot for the specified use. The caller must pair it with
    /// the same context, core, content, options and storage layout on restore.
    pub fn serialize_for(&self, context: StateContext, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.require_readable()?;
        Self::check_state_size(self.state_bytes_for(context), bytes.len())?;
        let (machine, mut storage) = bytes.split_at_mut(self.state_bytes);
        self.emulator.serialize_for(context, machine)?;
        if context != StateContext::Normal {
            for region in self.persistent_regions() {
                let (dst, rest) = storage.split_at_mut(region.len());
                crate::read_cells(region, dst)?;
                storage = rest;
            }
        }
        Ok(())
    }

    /// Restore a matching snapshot. Only apply the storage suffix after the
    /// machine accepts its payload and passes AV validation. The current AV
    /// mode must already match the checkpoint. For [`StatePortability::SameSession`],
    /// the caller must ensure the bytes came from this load.
    pub fn unserialize_for(
        &mut self,
        context: StateContext,
        bytes: &[u8],
    ) -> Result<(), CoreError> {
        self.require_active()?;
        Self::check_state_size(self.state_bytes_for(context), bytes.len())?;
        let (machine, mut storage) = bytes.split_at(self.state_bytes);
        self.apply_fixed_av(E::ATOMIC_RESTORE, |emu| {
            emu.unserialize_for(context, machine)
        })?;
        // A resumed machine is no longer at power-on, even before its
        // first local step. Never overwrite a restored tray with a boot hint.
        self.started = true;
        if context != StateContext::Normal {
            for region in self.persistent_regions() {
                let (src, rest) = storage.split_at(region.len());
                crate::write_cells(region, src)?;
                storage = rest;
            }
        }
        Ok(())
    }
}
