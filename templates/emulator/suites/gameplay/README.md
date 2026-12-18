# Gameplay verification

Start with one mode and a single route. Use an approved player and a trusted
reference binary. Capture an observable event from power-on, watch the replay,
then inspect and freeze it. A reference self-match proves reproducibility,
not parity with this emulator.

- `presets/`: source plans for new trials, never generation over approved files.
- `acceptance/`: portable plans and SHA-256 pin manifests for release gates.
- `compatibility/`: broader frozen comparisons, including known differences.
- `diagnostics/`: live observations with explicit blockers, not parity claims.

Configure `retroflux.toml` and keep actual inputs and locks in `.retroflux/`.
With a project-aware Retroflux Lab on `PATH`, run from the project root:

```sh
retroflux-lab suite list
retroflux-lab --local retroflux.local.toml doctor
retroflux-lab --local retroflux.local.toml verify
```

The first command starts empty. The other two require real pins, private
inputs and trusted binaries. No synthetic route counts as game coverage.
Keep setup instructions, measured results and resolved investigations separate.
