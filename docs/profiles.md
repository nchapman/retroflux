# Windowed profiles

`retroflux run` reads and writes frontend profiles **only when asked**. For
example, start with a keyboard and gamepad layout, then give one game its own
volume and scaling:

```sh
retroflux run --core "$core" "$game" --bind 1:b=tab --bind-pad 2:a=south \
  --save-profile global
retroflux run --core "$core" "$game" --load-profile global \
  --volume 40 --integer-scale --save-profile game
retroflux run --core "$core" "$game" --load-profile game
```

Each command runs the game. To configure without opening a window, add
`--frames 0` (the trusted core and content still load). Profiles aren't allowed
with `--headless`, input recording or replay, or option/controller inspection.
Always supply `--core` yourself.

- `--load-profile global|game` loads **one** profile. Missing or invalid files
  are errors, not a fallback to another profile. Without this flag the frontend
  uses its normal defaults.
- `--save-profile global|game` replaces the named profile on successful exit
  using a temporary file in the same directory and an atomic rename. Load and
  save the same scope to update it. Save without loading to start over. A game
  profile is a snapshot, not a link to a global profile.
- Profiles live under `--save-dir` (default `.retroflux/saves`), in
  `profiles/global.rfp` or `profiles/<BLAKE3 hex>.rfp`. Game scope requires a
  content file. The hash covers the supplied file bytes, including the entire
  archive for zipped games. Renames keep the same profile. Different cores
  share profiles in the same directory; check controller IDs when switching
  cores or use a different save directory.

## What carries over

Only explicit startup settings are stored, not changes made by hotkeys.
The flags that cancel stored settings (`--windowed`, `--fit-scale`,
`--gamepads` and `--unmute`) require `--load-profile`.

| Saved settings | Command-line overrides |
| --- | --- |
| `--bind`, `--bind-pad` | Applied after stored bindings, in order. Use `none` to unbind. |
| `--controller` | Replaces the selection for that player only. |
| `--fullscreen`, `--integer-scale` | `--windowed`, `--fit-scale` turn them off. |
| `--no-gamepads` | `--gamepads` or `--bind-pad` enables pads. `--no-gamepads` drops stored pad bindings. |
| `--volume`, `--audio-latency`, `--mute` | Explicit values win. `--mute` drops stored audio values; `--unmute` or any explicit audio setting cancels stored mute. |

See [CLI controls](cli.md) for mapping syntax. The versioned UTF-8 files are
limited to 64 KiB. Unknown settings and invalid values are rejected. Profiles
never supply paths, core options, device output IDs, save or state operations,
recordings, or frame limits. Core option preferences and battery saves follow their
own rules independently of profiles.
