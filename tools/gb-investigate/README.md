# Opt-in Game Boy bus capture

Use `capture.py` as a local capture adapter for the [GB trace tools](../../docs/traces.md).
It accepts one `retroflux.capture.v1` request on stdin and streams a complete
recording-driven `.rft` on stdout. Supply an uncompressed cartridge or a ZIP
containing only that cartridge. No saves, BIOS or arbitrary core options:
`core` and `options` are metadata, **not** code or settings for the trace tools.
Only pair this adapter with compatible core builds and settings.

Point `[paths].reference_adapter` and `[paths].candidate_adapter` in the
trusted local TOML at separate executable launchers outside the project.
For example, the reference launcher:

```sh
#!/bin/sh
export RF_LAB=/trusted/retroflux-lab
export RF_GAMBATTE_TRACE=/trusted/gambatte-trace
exec /trusted/python3 -I /trusted/retroflux/tools/gb-investigate/capture.py
```

For the candidate, replace both exports with
`export RF_GB_RFT=/trusted/retroflux-gb/target/release/examples/rft`.
Build that example from the same revision as the library with
`cargo build --locked --release --features trace --example rft`.

If that revision only reads `.rfm`, also set `RF_GB_LEGACY` to the absolute
path of this optional helper. It streams verified inputs through Retroflux's
recording library into a temporary legacy file, checking the logical checksum
and frame count. Build from the Retroflux root using a fresh target directory:

```sh
out=$(mktemp -d "$PWD/target/gb-legacy.XXXXXX")
cargo build --locked --release --target-dir "$out" -p retroflux-recording
rustc --edition=2024 -L dependency="$out/release/deps" \
  --extern retroflux_recording="$out/release/libretroflux_recording.rlib" \
  tools/gb-investigate/legacy.rs -o "$out/legacy"
```
