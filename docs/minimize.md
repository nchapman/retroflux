# Reduce a frozen project regression

Use `minimize` to make a smaller **diagnostic recording**, not a new acceptance
case. Start with a failing [project](projects.md) case and choose a new `.rfr`
filename in an existing private directory:

```sh
lab=target/debug/retroflux-lab
"$lab" --local retroflux.local.toml minimize --case intro \
  --suite routes --output target/intro-small.rfr --attempts 32
```

Omit `--suite` for the usual frozen case lookup (acceptance first). Use
`--project FILE` to override upward discovery. The local file must authorize
both native cores. Keep the project, libraries and inputs unchanged throughout.
The command never edits the source recording, lock or pins, and never replaces
an existing output.

## What is preserved

Lab first runs the ordinary frozen comparison, including its project pins and
reference observations. Passing, blocked and live cases are not candidates.
Each proposed edit runs from power-on in a fresh pair of suite workers, using
the same content, reference options, mode's candidate options and comparison
channels. The edited route no longer has the frozen length, milestones or
reference observation stream, so those checks apply **only to the original**.

The first mismatch must have the same set of divergent channels, including
any shutdown difference. Where a memory byte differs, its offset and both
values must match. Lab also compares first-difference details such as pixel
position and color, audio sample and shutdown direction. An edit can move the
failure earlier. The same symptom does not prove the same root cause; strict
matching can also discard useful examples of the same bug.

## Search and result

1. If input continues past the first mismatch, replay just the prefix through
   that step. A changed result on the identical prefix blocks the search.
2. Try clearing individual buttons or stick axes across players, then neutralize
   or delete whole intervals, starting large and halving the interval size.
   Keep only successful simplifications. A blocked trial stops the search.
3. Replay the exact proposed output once more in fresh workers. The recording
   checksum, first mismatch and its step must repeat. Check core identities and
   project pins again before publishing the validated file without clobbering.

`--attempts` bounds trial comparisons (1–256, default 32), **in addition to**
the original and final replays. It is not a time limit. The greedy search
is not globally minimal and may simplify controls without shortening the route.
It buffers at most a million steps per input copy and rejects differences at
power-on (no input yet) or after that limit.

The command writes `retroflux.minimize.v1` JSON (`--json` is optional):

- **Exit 0**, `status: reduced`, `published: true`: `original` describes the
  frozen failure; `evidence` gives the rechecked reduction. `frames` is the
  recording length and `frame` the first differing step. `attempts` counts
  trial comparisons. `acceptance: false` means success is **not parity**.
- **Exit 2**, `status: blocked`: no output published. Check `error` for the
  stage, including an exhausted search with no improvement. Use `suite run`
  on the original case for local diagnostics.

The report excludes paths, options and worker error text. Treat it and the
recording as private: case identifiers, hashes, differing memory bytes and
controller input may still be sensitive. To reproduce the evidence, use
[diff](diff.md) with the new `--replay-input` and the same cores, options,
content and channels. Rerun the original frozen suite to verify a fix.
