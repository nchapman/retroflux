# {{name}} port plan

Target the behavior of one pinned reference build in one documented mode.
Record its source revision, build options, binary SHA-256, settings and
exclusions. Use only authorized content; do not import reference code.

Before implementing devices, generate a pilot with an approved player,
watch the replay and name the event and frame. Freeze the reviewed inputs,
check that the reference matches itself and demonstrate a known mismatch.
Have someone else reproduce the case offline without saves or a player.
See [port verification](https://github.com/nchapman/retroflux/blob/main/docs/port-verification.md).

Only enable the commented project tables after preparing the actual files.
With trusted private paths configured:

```sh
mise run lab -- --local retroflux.local.toml doctor
mise run lab -- --local retroflux.local.toml suite list
mise run lab -- --local retroflux.local.toml suite run
```
