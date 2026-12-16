//! The only provider of libretro symbols in this dynamic library.
//! With `--features oracle`, set `RETROFLUX_TRACE` to append ABI events to a file.

retroflux_libretro_export::export_core!(retroflux_pulse::Pulse, Rgb565);
