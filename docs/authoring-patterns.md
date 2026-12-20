# Optional building blocks for emulator authors

Start with `Emulator` and one trusted native test. Add the pieces that
match the hardware. There is no required scheduler, CPU model, device tree,
state format, clock provider or diagnostic interface. The architectural
lesson from [Mesen](mesen.md) is to share services **across** unlike
machines, not make the internals of those machines alike. Even two CPUs
on one board may need different debuggers.

## Run the pieces together

The synthetic [lamp board](../crates/retroflux-test-host/examples/lamp.rs)
uses a 150 Hz oscillator, 60 Hz refresh and a host-owned meter. The first
three refreshes see 2, 5 and 7 complete oscillator edges. Restoring at the
third refresh must preserve the half-edge or the next frame will be wrong.
The example checks cold replay, restore, reset and observation before writing
one report. No game, external core or project configuration is needed.

```sh
cargo run --locked -qp retroflux-test-host --example lamp > lamp.json
cargo run --locked -qp retroflux-lab -- capabilities lamp.json
cargo run --locked -qp retroflux-lab -- inspect-state lamp.json --component lamp
```

| Need | Choose | Keep in the machine |
|---|---|---|
| Stable binary snapshots | [retroflux-state](state-codecs.md) | version policy, valid combinations, commit after validation |
| Banked addresses or persistent transfers | [SDK storage](storage.md) | selection, side effects, ownership boundaries |
| Fractional clocks, epoch, entropy or sampled input | [retroflux-time](time.md) | deadlines, rate changes and external input policy |
| Stereo level transitions | [retroflux-signal](signal.md) | device, mixing law, gain and filtering |
| Self-consistency tests | [test-host conformance](conformance.md) | meaningful routes, reset expectations, required observations |
| State and capability queries | SDK `inspection` feature below | selected fields, safe boundaries and supported operations |
| Correlated execution | [trace timelines](timelines.md) | activity IDs and evidence of side effects |

These are independent dependencies. The three math and codec crates don't
require the SDK. Normal playback never requests a diagnostic capture. Use
[native comparison](native-comparison.md) for two implementations, not a
conformance check. None of these replaces a frozen compatibility run.

## Load firmware separately from game content

Declare `Emulator::FIRMWARE` as a slice of `FirmwareRequirement` values
with an exact filename, byte `size` and `required` flag. The combined size
of required and optional declarations cannot exceed 64 MiB. Implement
`load_with_firmware(content, options, firmware)` to use the resolved startup
options and borrow bytes with `firmware.get("boot.bin")`. Copy any bytes
needed after load. Optional absence returns `None`; missing required files
and wrong lengths fail before construction. To require a particular revision,
set `Emulator::FIRMWARE_BLAKE3` to a slice of `(filename, digest)` pairs.
The SDK checks these pins for byte loads and [full-path loads](../CORE_SDK.md#full-path-content-and-firmware)
before calling the core. Firmware-free cores need no changes.

Native callers use `NativeSession::<MyCore>::load_with_firmware(content,
&choices, &[("boot.bin", bytes)])`, or the same constructor on `TestHost`.
The [test host example](../crates/retroflux-test-host/tests/firmware.rs)
shows startup choices and per-machine isolation. The libretro export asks
the frontend for its [system directory](../crates/retroflux-libretro-sys/libretro.h#L866)
on each load. Provide a stable absolute UTF-8 path with regular files
under their exact declared names, not links. No working-directory fallback
is used. [Lab suites](suites.md#pin-firmware) verify and stage those files.

## Discover and inspect a loaded machine

Enable `features = ["inspection"]` on `retroflux-sdk` in the native
diagnostic build. Implement [InspectState](../crates/retroflux-sdk/src/inspection.rs).
Return `Capabilities` for this loaded build, model and settings. Use stable
component and clock names shared with traces. List known external influences
such as startup RAM entropy or microphone input. `host` and `unknown` are
warnings to the caller, not a license to suppress a comparison channel.
Declarations do not prove determinism or imply a libretro feature.

Call `session.inspection(domain, completed_steps, &[])` for discovery only,
or pass selected component names for sampling. Supply an opaque, reproducible
domain identifying build, content, settings, initial conditions and input
route. The caller owns that identity and step count. Count successful steps from
load without restarting on reset. Include any verified checkpoint prefix;
record a different route as a different domain. Step N ends timeline frame
N; the load boundary (0) has no timeline event. Use `serde_json::to_writer`
to serialize the returned `retroflux.inspection.v1` report. Don't publish
private data, paths, seeds or memory dumps in labels or text fields.

- `current`: safe at this boundary, possibly derived without bus reads.
- `materialized`: only valid through the supplied tick on the component's
  declared clock. Never run a deferred device to make the sample look current.
- `unavailable`: explicit reason, not a zero value. A component can also
  be advertised without a sample in this report.

Validate deserialized reports with `Report::validate`. Labels are nonblank,
without control characters, at most 128 UTF-8 bytes. Each list of named
items is limited to 128 unique names; field text is limited to 256 bytes.
Lab accepts one regular JSON file up to 8 MiB. `capabilities` omits field
values. `inspect-state` returns a single sample, with clock when declared.
For changes between two **current** samples in one replay, use:

```sh
retroflux-lab inspect-state later.json --component dsp --previous earlier.json
```

Only changed fields appear in `changes`; null means absent. Preserve tagged
signed and unsigned 64-bit integers when parsing. Both commands emit
`retroflux.inspection-query.v1`, exit 0 on a valid query (including an
explicit unavailable sample) or 2 if blocked. They read files only. They
neither execute the port nor independently verify the claimed identity or step count.
