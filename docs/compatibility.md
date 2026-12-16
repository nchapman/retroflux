# Compatibility status

**No external libretro cores have been tested.** The [Pulse tests](../cores/pulse/tests/headless.rs)
cover the native SDK and headless runtime, not the libretro ABI. The [candidate matrix](../PLAN.md#candidate-real-core-matrix)
is a list of future targets, not a support claim.

## Phase 2: Local checks (planned)

Compare native Pulse with the same emulator exported as a libretro `cdylib` and
loaded into Retroflux. Replay identical content, inputs and resets, then compare
AV configuration, pixels and stereo samples. This check requires no RetroArch.
Build the [independent diagnostic core](../tests/test-core) separately, without
the SDK or exporter, to catch ABI mistakes that a round trip might hide.

## Phase 3: Oracle workflow (planned)

1. Use both exported Pulse and the independent diagnostic core. Build each once per host target.
   `mise run test-core` currently builds only the shared library skeleton:
   it has no libretro entry points and is not loadable by a frontend.
2. For each fixture, run the same binary and bounded scenario in a pinned RetroArch release and
   Retroflux with equivalent, isolated configuration. Record observations inside
   the core. No RetroArch source or internal instrumentation is involved.
3. Use the [oracle tool](../tools/oracle) to check scenario-specific values and
   ordering. Capture and comparison are not implemented yet. Normalized diffs
   will help review discrepancies; they will not decide pass/fail on their own.
4. Test delivered pixels and stereo samples separately in headless sinks. A core
   can observe callback results, not what the user actually sees or hears.

For example, after a successful load require unload before deinitialization;
after a rejected load require no unload. Allow different absolute path prefixes,
but not a change of directory role. List allowed differences per scenario.

## Recording a result

Include host OS and architecture, frontend version and configuration, core build
and hash, scenario or lawful content hash, required firmware, options, frame
budget, expected assertions, deviations and observed result. Keep raw local
artifacts under `target/`. Never commit proprietary ROMs, firmware, or personal
paths. Run only trusted native binaries; the frontend is not a sandbox.
