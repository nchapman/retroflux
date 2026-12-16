# Clean-room policy and provenance

Use the [public libretro documentation](https://docs.libretro.com/development/cores/developing-cores/)
and the standalone public `include/libretro.h` from
[libretro-common](https://github.com/libretro/libretro-common) as the API contract.
Do not read, copy or translate RetroArch implementation code, or infer its internal
design from reverse engineering. Observe released binaries only through public
interfaces, using our own diagnostic core.

## Evidence required for changes

- **ABI:** before generating bindings, record the header commit permalink,
  SHA-256, license, notices, generator version, inputs and regeneration command.
  Verify layouts independently against that header.
- **Behavior:** record the public contract, the scenario, the pinned frontend and
  core builds, the configuration and observable results. Separate required API
  behavior from optional capabilities and quirks.
- **Differences:** link a regression test and explain why a compatibility
  exception is needed. A reference trace alone is not a specification.

## Provenance log

The native SDK and Pulse use original Rust code. The public Rust core-authoring
patterns in [libretro-rs at c7f414d](https://github.com/libretro-rs/libretro-rs/tree/c7f414d19d837921b8762656e53e7f1b8f892179)
were reviewed for design ideas (traits, scoped contexts and typed pixels), not
as an ABI specification or a source of frontend behavior.

### Libretro API 1

- Source: [libretro-common, commit ae22debd425c33fe355ac2e51d9a140d7e8b3fa6](https://github.com/libretro/libretro-common/blob/ae22debd425c33fe355ac2e51d9a140d7e8b3fa6/include/libretro.h).
  The [vendored header](../crates/retroflux-libretro-sys/libretro.h) is unchanged,
  SHA-256 `469b0fbe2919ca9f5372b48a94ff8af51f70ee00c364798ec70670ecf6b7f9da`.
  Its MIT license and copyright (C) 2010–2024 The RetroArch team are preserved
  in the header. Retain that notice when redistributing the declarations.
- Run `mise run bindings:generate` with libclang installed. The
  [script](../tools/bindings.sh) verifies the hash, runs bindgen-cli 0.72.1 on
  `retro_.*` functions, their referenced types, legacy and modern core option types,
  pixel formats, save/system/video RAM and RTC, serialization quirks, region, language, messages, log,
  timing, input, content-info types, selected device IDs, all environment constants
  and `RETRO_API_VERSION`. It generates a numeric command-name lookup and
  keeps the declarations and typed export table without bindgen's loader.
  Ordinary builds use the [checked-in result](../crates/retroflux-libretro-sys/src/bindings.rs).
- Run `mise run bindings:check` on the target host. It regenerates in a temporary
  directory, checks for drift and uses a [C11 probe](../crates/retroflux-libretro-sys/layout.c)
  to compare sizes, alignments and field offsets with Rust. Review any ABI update
  alongside the header, hash, probe, loader and independent C fixture.

### RetroArch 1.22.2, macOS ARM64

The [release pin and commands](compatibility.md#phase-3-retroarch-oracle) and
[reviewed observations](../tests/compatibility/README.md) use only the signed
release, public CLI and settings, and calls observed at our fixtures' ABI.
`retro_get_system_info` is permitted at any time by the header. During
`SET_SYSTEM_AV_INFO` we also observed nested environment probes. The fixture
answers those transient requests separately; Retroflux is not required to
issue them. See the [C reproduction](../tests/test-core/smoke.c). Only authored
assertions and provenance are tracked, not external binaries or raw traces.
