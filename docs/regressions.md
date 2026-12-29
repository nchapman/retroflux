# Shared cartridge regressions

Use a Git checkout of Retroflux, not a release archive. Each system under
`regressions/` (NES, SNES, Game Boy and Game Boy Color) has 100 fresh AI gameplay
recordings, a plan with reviewed events, a 600-frame neutral boot plan for the
rest of the library, and compact reference fingerprints. No model, previous
workspace or emulator project checkout is required. These are compatibility
tests, not a requirement that a port already matches every game.

## Run against a port

Use Unix, Python 3.11+, and trusted libretro builds. Set `LIBRARY` to the flat
directory with the exact filenames and editions in the plans (including `.zst`),
`REF` to the pinned reference and `CANDIDATE` to the core under test. Reference
fingerprints include the **binary**, not just its source revision. The original
builds were macOS arm64:

| System | Reference | SHA-256 |
| --- | --- | --- |
| nes | FCEUmm (SVN) fb919fb | `f6a5441013fe5a807e8ad97273e3d980660f44aa632bd6af2079dfd392521fe8` |
| snes | Snes9x 1.63 af870e0 | `f8176c8eb3df1a3bf7a537413e16f13d812227af4bfc8107f7868e427330293a` |
| gb, gbc | Gambatte c0d68b5 | `fd398a8f88e35a5bc6a0e1067c4650e69dfbeeb0baf7a7b08ae0de07bb14cdb1` |

Restore once per system into a new directory. This links the library as `roms/`,
copies the inputs and replays the reference to reconstruct private per-frame
locks. Lab checks gameplay against the committed inspection IDs and the tool
checks the boot lock checksums. A changed recording, reference or result isn't
a new baseline. Keep the library mounted at the same location.

```sh
system=nes  # or snes, gb, gbc
work=.retroflux/regressions/$system
mise run lab:regressions -- restore "regressions/$system" \
  --library "$LIBRARY" --reference "$REF" --output "$work" -j 6
```

Rebuild the **candidate**, not the locks, as you fix the emulator. Run either
command separately. Add `--case ID` to narrow a run or `--json` for automation.
The NES comparison uses its reference mixer; SNES, GB and GBC use defaults.

```sh
lab=target/release/retroflux-lab
set --
if [ "$system" = nes ]; then set -- --candidate-option retroflux_nes_audio=reference; fi
"$lab" suite run "$work/lock.json" --reference "$REF" --candidate "$CANDIDATE" "$@" -j 6
"$lab" boot check "$work/boot.json" --candidate "$CANDIDATE" "$@" -j 6
```

Exit 0 means all selected cases matched, 1 means differences, 2 means blocked or
invalid (possibly with differences too). A `null` boot pin means the reference
could not record the case. These cases stay in the plan as blocked: four NES
mapper 547 titles, one SNES BS-X title, two GB and three GBC cartridges.
Use the [diff tools](diff.md) to investigate a mismatch. Do not treat an
existing candidate failure as the expected output.

## Add a system

1. Follow the [library campaign](playtest.md#split-a-library-into-100-playtests-and-boot-tests).
   Keep trials private. Watch and review actual gameplay before selecting inputs.
2. Assemble the final disjoint library split in a private directory. Keep
   `recordings/<id>.rfr`, `plan.json`, the [suite](suites.md#review-then-freeze)
   `inspect.json` and `freeze.json` reports (`--json`), `lock.json`, `boot.json`,
   `boots/` and the final `boot record --json` report as `record.json`.
3. Confirm the inputs and annotations can be shared. Check for names, passwords
   and private paths. Promote to a **new** directory and review the diff:

   ```sh
   mise run lab:regressions -- promote "$PRIVATE_CORPUS" --output "regressions/$system"
   ```

4. Restore and compare as above. Only commit the portable plans, `baseline.json`
   and approved `.rfr` inputs. The baseline stores hashes, not emulator output,
   candidate failures or raw trial reports. Keep source trials until promotion
   has been verified. No need to replace a port's existing acceptance suites.
