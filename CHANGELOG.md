# Retroflux changelog

## 0.1.0 — unreleased

- Desktop libretro frontend with windowed and headless playback, input
  recording, saves and state slots.
- Native emulator SDK, software libretro exporter and Pulse example. Dense
  joypad layouts now advertise RetroPad choices; bitmask support is negotiated
  separately for each load.
- Lab scaffolding, frozen replay and lifecycle comparisons, plus
  [export conformance and RetroArch metadata](docs/export-conformance.md).
- [Native checks](docs/conformance.md) for atomic rejection of malformed
  snapshots and restoring an earlier machine with newer host persistence.

Emulators ship independently. See [release qualification](docs/releases.md)
for the initial target set, verification requirements and publication gates.
