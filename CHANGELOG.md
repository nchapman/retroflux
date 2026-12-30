# Retroflux changelog

## Unreleased

- SDK (breaking): implement one [`Emulator::load`](CORE_SDK.md#add-a-core)
  with `LoadContent` and `LoadConfig`. Apply startup choices in that hook;
  declare labels, startup-only behavior and firmware digests on the entries.
  [Native hosts](CORE_SDK.md#lifecycle-and-boundaries), checks and benchmarks
  take a reusable `Load`. Use `session_mut()` for test-host mutations.
- Software presentation now returns a result and requires the accepted raster
  in both adapters. For SNES, use the existing export machine's exact-width
  negotiation natively too. Share the export's `VideoGeometry` with
  [`Parity::start_with_geometry`](docs/native-comparison.md#test-a-native-core-against-its-export)
  to check nominal AV and actual pixels separately.
- Test hosts: use `CountingHost<E>` and `parts_with_input` for replay and
  profiling without rebuilding sinks or queueing individual input frames.
  Custom probes can use `bench::summarize` for the same report as an SDK trial.
- Declare bounded firmware archives and beside-game lookup per file. Set
  `Emulator::JOYPAD_PORTS` for mixed digital/analog pads and empty ports
  without a custom libretro wrapper.
- SDK: expose [disc control](docs/sdk-discs.md) and core-native cheats. Native
  hosts can query support without editing the playlist or cheat list.
- `retroflux-disc` (breaking): replace `Chd::open` with `Chd::from_reader` and
  `identity` with `fingerprint(&mut file, size, 64)`. Instead of `Playlist::open`
  and `Cue::open`, use [`Playlist::parse` and `Cue::mount`](crates/retroflux-disc/README.md#sets-and-cue)
  with `RelativeFile` to confine lookups to the descriptor directory.
- `PathContent` includes the original path as `source` for metadata. Tests that
  construct it directly, such as the PSX disc fixtures, must supply that field.
- Native comparison, parity and seek use [live RAM](docs/sdk-memory.md) when
  available. Memory maps and [session-local snapshots](docs/sdk-execution.md)
  belong to the load that created them.
- [Conformance checks](docs/conformance.md) accept file and subsystem loads,
  verify component saves and reject incompatible AV modes before restore.
- `retroflux-recompiler`: test interrupts with `Subject::events`, skip idle loops
  with `Clock::remaining` and mark DMA writes with `CodeMap::wrote_range`.
- Play single-file games compressed with Zstandard, such as `Game.nes.zst`.
  Keep the original extension. See [content handling](docs/architecture.md#content).
- Keep a game's original filename when extracting it from an archive for cores
  that need a file, instead of naming it `content`. Rename any `content.*` files
  that such a core made in its save directory to keep using them.
- Extract archives unless a core sets `block_extract`, as RetroArch does. Cores
  that only list `zip` or `7z` no longer get the archive, so those that read
  archives themselves must be rebuilt with the new `Emulator::BLOCK_EXTRACT`.
  Other such cores start without saves made under the archive's identity.
- Load the first matching game, alphabetically, from an archive that contains
  several, as RetroArch does, instead of refusing the archive.
- Load games and archives over 256 MiB, large 7z solid blocks, ZIP64 archives and
  archives with up to 65,536 entries. Games are limited by available memory, or
  by disk space if the core needs a file.
- Load ZIP files that use Deflate64, bzip2, LZMA or Zstandard, and 7z files that
  use PPMd or bzip2. Accept archived names with backslashes or colons.
- Load the game from ZIP files made on a Mac, not the metadata stored beside it.
- Skip unsafe paths and links in an archive instead of refusing its game.
- `retroflux-recompiler`: generate cheaper code for ARM64 and x86-64. Cores must set
  the new `Layout::burst`, to `None` if they have no bursts. `Compiler::new` now
  refuses a `Region::mask` with bits below `size`.
- Include 14 more emulators in the Android and macOS apps, for arcade, Neo Geo,
  Sega CD, 32X, PC Engine, Atari and several handhelds, along with all of
  Retroflux's own.
- Start disc games without reading the whole image first, which helps most on SD
  cards. Identifying a disc for saves reads just the CHD v5 header when it
  has a digest, or samples of other large images. Checking older named saves
  and states can require one full read. Cores that use `PathContent::content_id`
  call it as a method, which reads the image then.
- Play faster with OpenGL ES cores on Linux handhelds. The emulator and the
  window no longer wait for the GPU to finish each picture if the driver has
  `EGL_KHR_fence_sync`.
- Give Vulkan cores a Vulkan 1.1 instance on every host whose loader has it, as
  RetroArch does. Linux builds without the `gpu` feature gave them 1.0, which
  does not allow the storage buffers that compute shaders use.
- Use separate libretro libraries for all emulator playback, including Pulse,
  on desktop, Android and Linux handhelds. Remove the `--native` mode and
  built-in emulator features. See [launching games](docs/library.md#launch-games).
- After Retroflux's own emulators, try others in ES-DE's order. Arcade and CPS now
  prefer MAME to FBNeo, PC Engine prefers Beetle PCE to PCE Fast, and NES and
  PlayStation fallbacks change too. States belong to one emulator, so choose the
  old one in **Game Actions → Emulator** to keep using them.

## 0.2.0 — 2026-12-21

- Play supported cartridges with built-in cores on desktop and Android.
  Desktop also accepts a ZIP containing a single supported cartridge.
- Update the Android launcher icon and support selecting the installed Android
  resource platform at build time.

- Recover empty battery and clock files with warnings and a checked previous
  generation. Malformed nonempty files still require manual recovery.
- Keep healthy native audio running silently across menu pauses and fade
  between playback and silence. Physical device qualification is pending.
- Let audited cores reject bad snapshots without ending their sessions.
  Add runtime joypad subclass selection. Generic libretro hosts cannot infer
  atomicity from a failed load; see [playtest limits](docs/public-playtest.md).

## 0.1.0 — 2026-12-19

- Desktop libretro frontend with windowed and headless playback, input
  recording, saves and state slots.
- Native emulator SDK, software libretro exporter and Pulse example. Dense
  joypad layouts now advertise RetroPad choices; bitmask support is negotiated
  separately for each load. Viewport-only changes no longer request a
  full driver restart when timing and maximum dimensions stay fixed.
- Lab scaffolding, frozen replay and lifecycle comparisons, plus
  [export conformance and RetroArch metadata](docs/export-conformance.md).
- [Native checks](docs/conformance.md) for atomic rejection of malformed
  snapshots and restoring an earlier machine with newer host persistence.
- [Local core packaging](docs/core-packaging.md) and a macOS ARM64
  [paired playback check](docs/compatibility.md#paired-core-playback)
  for Retroflux and RetroArch save and reload.

Emulators ship independently. See [release qualification](docs/releases.md)
for the initial target set, verification requirements and publication gates.
