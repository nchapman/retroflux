# {{name}} port plan

**This is a port, not a clean-room rewrite.** Read the pinned upstream
emulator source and follow [the port policy](AGENTS.md). Implement the
power-on path early, then use replay to isolate differences.
Target the behavior of one pinned reference build in one documented mode.
Record its source revision, build options, binary SHA-256, settings and
exclusions. Use only authorized content; do not import reference code.

Reuse an existing frozen pilot. If missing, record one in parallel with an approved player,
watch the replay and name the event and frame. Freeze the reviewed inputs,
check that the reference matches itself and demonstrate a known mismatch.
Have someone else reproduce the case offline without saves or a player.
See [port verification](https://github.com/nchapman/retroflux/blob/{{retroflux_rev}}/docs/port-verification.md).

Before writing a decoder or starting a thread, check the
[shared building blocks](https://github.com/nchapman/retroflux/blob/{{retroflux_rev}}/docs/authoring-patterns.md).
For disc images see [retroflux-disc](https://github.com/nchapman/retroflux/blob/{{retroflux_rev}}/crates/retroflux-disc/README.md);
for ordered batches see [retroflux-worker](https://github.com/nchapman/retroflux/blob/{{retroflux_rev}}/crates/retroflux-worker/src/lib.rs).
Use the same Git source and revision as the SDK for optional crates.

Only enable the commented project tables after preparing the actual files.
With trusted private paths configured:

```sh
mise run doctor:public
mise run build:export
mise run doctor
mise run verify
```
