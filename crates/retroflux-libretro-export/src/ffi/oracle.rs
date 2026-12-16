//! Best-effort observations for one process/session. Never fail an ABI call over tracing.
use std::fmt::Arguments;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::OnceLock;

use retroflux_core::PixelFormat;

pub(super) fn append(event: Arguments<'_>) {
    static TRACE: OnceLock<Option<File>> = OnceLock::new();
    // Some observations (e.g. the final load result) are outside Export::call.
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| {
        if let Some(mut file) = TRACE
            .get_or_init(|| {
                let path = std::env::var_os("RETROFLUX_TRACE")?;
                OpenOptions::new().create(true).append(true).open(path).ok()
            })
            .as_ref()
        {
            let _ = file.write_all(format!("{event}\n").as_bytes());
        }
    })) {
        std::mem::forget(payload);
    }
}

pub(super) fn format_name(format: PixelFormat) -> &'static str {
    match format {
        PixelFormat::Rgb565 => "rgb565",
        PixelFormat::Xrgb1555 => "xrgb1555",
        PixelFormat::Xrgb8888 => "xrgb8888",
    }
}
