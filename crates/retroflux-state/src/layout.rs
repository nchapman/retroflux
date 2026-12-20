/// Implement a port's in-place field trait in explicit wire order.
///
/// The header names the trait, error, size member (`const SIZE` or `fn size`),
/// writer and reader methods. Fields must implement that same trait. Each method
/// uses this crate's cursor and returns `Result<(), PortError>`.
///
/// ```
/// use retroflux_state::{Error, Kind, Reader, Result, Writer, state_record, state_tags};
/// trait Field {
///     const SIZE: usize;
///     fn save(&self, w: &mut Writer<'_>) -> Result<()>;
///     fn load(&mut self, r: &mut Reader<'_>) -> Result<()>;
/// }
/// enum Level { Low, High }
/// state_tags!(Field, Error, const SIZE, save, load; Level { Low = 1, High = 9 });
/// struct Gate { level: Level, connected: bool }
/// state_record!(Field, Error, const SIZE, save, load;
///     Gate { level } skip { connected }
///     check |g| g.connected => Error::new(0, Kind::Invariant("disconnected"))
/// );
/// assert_eq!(Gate::SIZE, 1);
/// ```
///
/// All fields must be listed or explicitly skipped. `skip { .. }` opts out
/// of exhaustiveness, e.g. for tuples. Skipped fields keep their loaded values.
/// The optional predicate runs after reading, never on write. On any error
/// discard the partially changed candidate. Runtime widths must fit `usize`;
/// derive them only from trusted, bounded dimensions.
///
/// ```compile_fail,E0027
/// use retroflux_state::{Error, Reader, Result, Writer, state_record};
/// trait Field {
///     const SIZE: usize;
///     fn save(&self, w: &mut Writer<'_>) -> Result<()>;
///     fn load(&mut self, r: &mut Reader<'_>) -> Result<()>;
/// }
/// struct Device { mode: Mode, new_field: bool }
/// enum Mode { Off }
/// retroflux_state::state_tags!(Field, Error, const SIZE, save, load; Mode { Off = 0 });
/// state_record!(Field, Error, const SIZE, save, load; Device { mode });
/// ```
#[macro_export]
macro_rules! state_record {
    ($codec:path, $error:ty, $mode:ident $size:ident, $write:ident, $read:ident;
        $record:ty { $($member:tt),+ $(,)? } $(skip $ignored:tt)?
        $(check |$candidate:ident| $valid:expr => $failure:expr)?
    ) => {
        impl $codec for $record {
            $crate::state_record!(@size $mode $size, $codec; $($member),+);

            fn $write(&self, dst: &mut $crate::Writer<'_>) -> ::core::result::Result<(), $error> {
                $crate::state_record!(@audit self, [$($member),+] $($ignored)?);
                $(<_ as $codec>::$write(&self.$member, dst)?;)+
                Ok(())
            }

            fn $read(&mut self, src: &mut $crate::Reader<'_>) -> ::core::result::Result<(), $error> {
                $(<_ as $codec>::$read(&mut self.$member, src)?;)+
                $(
                    let $candidate = &*self;
                    if !($valid) {
                        return Err($failure);
                    }
                )?
                Ok(())
            }
        }
    };
    (@audit $value:ident, [$($member:tt),+] { .. }) => {};
    (@audit $value:ident, [$($member:ident),+] $({ $($(#[$attr:meta])* $omit:ident),* $(,)? })?) => {
        let Self { $($member: _,)+ $($($(#[$attr])* $omit: _,)*)? } = $value;
    };
    (@size const $size:ident, $codec:path; $($member:tt),+) => {
        const $size: usize = {
            // Infer each member type without constructing the containing record.
            const fn width<R, F: $codec>(_: fn(&R) -> &F) -> usize {
                <F as $codec>::$size
            }
            0usize $(+ width(|item: &Self| &item.$member))+
        };
    };
    (@size fn $size:ident, $codec:path; $($member:tt),+) => {
        fn $size(&self) -> usize {
            0usize $(.checked_add(<_ as $codec>::$size(&self.$member))
                .expect("snapshot record width overflow"))+
        }
    };
}

/// Implement a port field trait for a fieldless enum using explicit byte tags.
/// Uses the same header as [`state_record!`]. The port error must accept
/// [`crate::Error`]. Unknown tags report the enum name and absolute byte offset.
/// Append `invalid error_expression` to override only the unknown-tag error.
///
/// Tags must be unique:
/// ```compile_fail
/// use retroflux_state::{Error, Reader, Result, Writer, state_tags};
/// trait Field {
///     const SIZE: usize;
///     fn save(&self, w: &mut Writer<'_>) -> Result<()>;
///     fn load(&mut self, r: &mut Reader<'_>) -> Result<()>;
/// }
/// enum Mode { Idle, Run }
/// state_tags!(Field, Error, const SIZE, save, load; Mode { Idle = 0, Run = 0 });
/// ```
#[macro_export]
macro_rules! state_tags {
    ($codec:path, $error:ty, $mode:ident $size:ident, $write:ident, $read:ident;
        $kind:ty { $($case:ident = $code:literal),+ $(,)? } $(invalid $failure:expr)?
    ) => {
        impl $codec for $kind {
            $crate::state_tags!(@size $mode $size);

            fn $write(&self, dst: &mut $crate::Writer<'_>) -> ::core::result::Result<(), $error> {
                #[deny(unreachable_patterns)]
                let byte: u8 = match self { $(Self::$case => $code,)+ };
                dst.write(&byte)?;
                Ok(())
            }

            fn $read(&mut self, src: &mut $crate::Reader<'_>) -> ::core::result::Result<(), $error> {
                let byte = src.read::<u8>()?;
                #[deny(unreachable_patterns)]
                let decoded = match byte {
                    $($code => Self::$case,)+
                    _ => return Err($crate::state_tags!(@invalid src, byte, $kind $(, $failure)?)),
                };
                *self = decoded;
                Ok(())
            }
        }
    };
    (@size const $size:ident) => { const $size: usize = 1; };
    (@size fn $size:ident) => { fn $size(&self) -> usize { 1 } };
    (@invalid $src:ident, $byte:ident, $kind:ty, $failure:expr) => { $failure };
    (@invalid $src:ident, $byte:ident, $kind:ty) => {
        $crate::Error::new($src.position() - 1, $crate::Kind::Invalid {
            field: stringify!($kind), value: $byte,
        }).into()
    };
}
