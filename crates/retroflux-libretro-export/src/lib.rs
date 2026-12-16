//! Future core-side adapter: export an SDK emulator as a libretro cdylib.
//!
//! This is the opposite direction from `retroflux-libretro` (the frontend loader).
//! No C entry points or export macro until the shared ABI is pinned and verified.
//! The independent oracle fixture must not depend on this adapter.
