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

No vendored header, generated
bindings, external core, or oracle baseline is included. Add the first ABI
record here in phase 1. Track behavioral evidence using the
[compatibility procedure](compatibility.md).
