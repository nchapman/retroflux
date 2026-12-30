/// Define a local in-place field trait and implement it for the fixed-width
/// scalars supported by [`crate::State`] and for arrays of fields. Use the
/// same header as [`crate::state_record!`], with visibility on the trait name.
/// The error must accept [`crate::Error`]. Host indices, options, and any
/// length prefixes are deliberately left to the port.
///
/// ```
/// use retroflux_state::{Error, state_fields, state_record};
/// state_fields!(pub(crate) Field, Error, const SIZE, save, load);
/// struct Registers { words: [u16; 4], enabled: bool }
/// state_record!(Field, Error, const SIZE, save, load; Registers { words, enabled });
/// assert_eq!(Registers::SIZE, 9);
/// ```
///
/// `fn size` also provides `slice_size`, `save_slice` and `load_slice`.
/// They sum individual widths (which may differ), except for scalars with
/// known widths. Byte slices use a single bulk copy. See [`crate::state_slice!`]
/// for containers with trusted, preallocated lengths. As with `state_record!`,
/// widths must fit `usize`; discard the candidate on any read error.
#[macro_export]
macro_rules! state_fields {
    ($vis:vis $field:ident, $error:ty, const $size:ident, $write:ident, $read:ident) => {
        $vis trait $field {
            const $size: usize;
            fn $write(&self, dst: &mut $crate::Writer<'_>) -> ::core::result::Result<(), $error>;
            fn $read(&mut self, src: &mut $crate::Reader<'_>) -> ::core::result::Result<(), $error>;
        }
        $crate::state_fields!(@scalars $field, $error, const $size, $write, $read;
            u8, i8, u16, i16, u32, i32, u64, i64, u128, i128, f32, f64, bool);

        impl<T: $field, const N: usize> $field for [T; N] {
            const $size: usize = N * T::$size;
            fn $write(&self, dst: &mut $crate::Writer<'_>) -> ::core::result::Result<(), $error> {
                self.iter().try_for_each(|item| item.$write(dst))
            }
            fn $read(&mut self, src: &mut $crate::Reader<'_>) -> ::core::result::Result<(), $error> {
                self.iter_mut().try_for_each(|item| item.$read(src))
            }
        }
    };
    ($vis:vis $field:ident, $error:ty, fn $size:ident, $write:ident, $read:ident) => {
        $vis trait $field: Sized {
            fn $size(&self) -> usize;
            fn $write(&self, dst: &mut $crate::Writer<'_>) -> ::core::result::Result<(), $error>;
            fn $read(&mut self, src: &mut $crate::Reader<'_>) -> ::core::result::Result<(), $error>;

            fn slice_size(items: &[Self]) -> usize {
                items.iter().map(Self::$size).try_fold(0usize, usize::checked_add)
                    .expect("snapshot slice width overflow")
            }
            fn save_slice(items: &[Self], dst: &mut $crate::Writer<'_>) -> ::core::result::Result<(), $error> {
                items.iter().try_for_each(|item| item.$write(dst))
            }
            fn load_slice(items: &mut [Self], src: &mut $crate::Reader<'_>) -> ::core::result::Result<(), $error> {
                items.iter_mut().try_for_each(|item| item.$read(src))
            }
        }
        $crate::state_fields!(@scalars $field, $error, fn $size, $write, $read;
            i8, u16, i16, u32, i32, u64, i64, u128, i128, f32, f64, bool);
        impl $field for u8 {
            $crate::state_fields!(@scalar $error, fn $size, $write, $read);
            fn save_slice(items: &[Self], dst: &mut $crate::Writer<'_>) -> ::core::result::Result<(), $error> {
                dst.bytes(items)?;
                Ok(())
            }
            fn load_slice(items: &mut [Self], src: &mut $crate::Reader<'_>) -> ::core::result::Result<(), $error> {
                src.bytes_into(items)?;
                Ok(())
            }
        }
        impl<T: $field, const N: usize> $field for [T; N] {
            $crate::state_slice!($field, $error, fn $size, $write, $read; T);
        }
    };
    (@scalars $field:ident, $error:ty, $mode:ident $size:ident, $write:ident, $read:ident; $($ty:ty),+) => {$(
        impl $field for $ty {
            $crate::state_fields!(@scalar $error, $mode $size, $write, $read);
        }
    )+};
    (@scalar $error:ty, $mode:ident $size:ident, $write:ident, $read:ident) => {
        $crate::state_fields!(@width $mode $size);
        fn $write(&self, dst: &mut $crate::Writer<'_>) -> ::core::result::Result<(), $error> {
            dst.write(self)?;
            Ok(())
        }
        fn $read(&mut self, src: &mut $crate::Reader<'_>) -> ::core::result::Result<(), $error> {
            *self = src.read()?;
            Ok(())
        }
    };
    (@width const $size:ident) => { const $size: usize = <Self as $crate::State>::SIZE; };
    (@width fn $size:ident) => {
        fn $size(&self) -> usize { <Self as $crate::State>::SIZE }
        fn slice_size(items: &[Self]) -> usize { items.len() * <Self as $crate::State>::SIZE }
    };
}

/// Implement the runtime [`crate::state_fields!`] methods inside a port's
/// container impl. The element type follows the semicolon. No length is
/// stored, and the destination is never resized.
///
/// ```
/// use retroflux_state::{Error, state_fields, state_slice};
/// state_fields!(Field, Error, fn size, save, load);
/// impl<T: Field> Field for Box<[T]> {
///     state_slice!(Field, Error, fn size, save, load; T);
/// }
/// ```
#[macro_export]
macro_rules! state_slice {
    ($field:path, $error:ty, fn $size:ident, $write:ident, $read:ident; $item:ty) => {
        fn $size(&self) -> usize {
            <$item as $field>::slice_size(&self[..])
        }
        fn $write(&self, dst: &mut $crate::Writer<'_>) -> ::core::result::Result<(), $error> {
            <$item as $field>::save_slice(&self[..], dst)
        }
        fn $read(&mut self, src: &mut $crate::Reader<'_>) -> ::core::result::Result<(), $error> {
            <$item as $field>::load_slice(&mut self[..], src)
        }
    };
}
