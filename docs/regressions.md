# Shared gameplay and boot regressions

Use a Git checkout of Retroflux, not a release archive. Under `regressions/`,
we keep fresh AI gameplay recordings with reviewed events, neutral boot plans
for other titles, and compact reference fingerprints. A boot-only set
has just `boot.json` and `baseline.json`; it makes no gameplay claim.
No model, previous workspace or emulator project checkout is required for
standalone replay.

## Start in the emulator repository

For parity work, use the port's `mise run verify`. The 920 reviewed recordings
are additional [acceptance suites](projects.md), not opt-in diagnostics. Each
suite is called `shared-<system>` using the IDs below. Original suites stay in
the gate. A candidate difference fails verification even if it was already
known when the suite was added. Neutral boot checks are separate from gameplay.

For example, in `retroflux-gb` on Apple silicon, first review the trusted
paths in `suites/gameplay/macos-arm64.toml`. That port's `tools/project-lab.sh`
builds the export and passes `--local` for you on private replay commands:

```sh
mise run lab -- suite list
mise run lab -- verify
mise run lab -- suite run --suite shared-gb --case pinball-dreams
```

Use **both** IDs: a title can have several acceptance recordings. For other
ports, see the local `AGENTS.md` and `suites/gameplay/README.md` for build,
`--local` and restoration commands. Keep the port's plan and SHA-256 pins.
The first pilot is marked `fast` there, so a standalone lock is not a drop-in
replacement. That selection flag changes neither the review ID nor the
per-frame reference observations.

**PICO-8 is separate.** In the P8 port, follow `docs/official-capture.md`
and `suites/gameplay/README.md`, then run `mise run doctor` and `mise run verify`.
Its library routes compare SDK video and PCM to licensed desktop PICO-8 0.2.7.
Lab reads the recordings; there is no libretro reference or `shared-pico8`
suite. These private trials are not part of the 920 recordings above.

## Run against a port

Use Unix, Python 3.11+, and trusted libretro builds. Set `LIBRARY` to the system
directory with the exact filenames and editions in the plans (including `.zst`),
`REF` to the pinned reference and `CANDIDATE` to the core under test. Reference
fingerprints include the **binary**, not just its source revision. The original
builds were macOS arm64:

| System | Reference | SHA-256 |
| --- | --- | --- |
| ng | FBNeo-RTC-20180601 88e7f4a5 | `f3f431af71d1b5146498ea911cac12df4b09d6975c3b3f9e4915b890d9dd9b64` |
| psx | Beetle PSX 0.9.44.1 0e58788 | `534feef47358eeff193f8c257c0140b306120b52f9f5a5633af40e1ca4f98986` |
| dc | Flycast 6c979875 (HLE) | `cef171b09dc5e45f9780a05b89efbd8640058bbd408a7779fbfdfc9c2af915b6` |
| nes | FCEUmm (SVN) fb919fb | `f6a5441013fe5a807e8ad97273e3d980660f44aa632bd6af2079dfd392521fe8` |
| snes | Snes9x 1.63 af870e0 | `f8176c8eb3df1a3bf7a537413e16f13d812227af4bfc8107f7868e427330293a` |
| gb, gbc | Gambatte c0d68b5 | `fd398a8f88e35a5bc6a0e1067c4650e69dfbeeb0baf7a7b08ae0de07bb14cdb1` |
| gba | mGBA 26b7884 | `e2525c40c10715ac8d391a643e4b8002d3396d87093d928db91620c0f9aa93ed` |
| genesis, sms, gg, sg1000, segapico, segacd | Genesis Plus GX 51348f6 | `1bfec64f6fdd3bb7db35a5db148245054dac8afd14d51b6e282a09984c820afe` |

The gameplay sets contain 100 titles apiece for NES, SNES, GB, GBC, GBA and
Genesis, 60 apiece for Master System and Game Gear, and 40 for SG-1000.
Preserve any `Title/Title.md` subdirectories listed in the Genesis plan. The
SG-1000 set excludes the SF-7000 disk. Lock-on combinations are not tested.
Sega Pico (`segapico`, not PICO-8) gets 327 neutral 600-frame boots only:
the model player doesn't operate its pen or storybook pages.

Neo Geo (`ng`) covers 40 fresh MVS games plus 112 neutral 900-frame boots.
Keep each parent ZIP intact under its original short name. Supply the BIOS
separately with `--firmware "neogeo.zip=$BIOS"` on **both** commands below.
Use the fixed-clock FBNeo build listed above, not stock FBNeo at the same
revision. The wrapper selects `retroflux_ng_clock=verification` on the port.
The candidate must advertise `block_extract = true` to receive whole ZIPs.
The export at SDK revision `b849c518` always sets it to false, so builds using
that export can stop before frame zero with `no matching archive member`.
This is a blocked comparison, not a gameplay difference.

For **large disc systems**, use a sample of 40 reviewed games and 60 other
boot titles for now. Do not scan the whole library or infer a compatibility
rate from the sample. Only the CHDs named in `gameplay.json` and `boot.json`
are needed. A fast local copy avoids repeated reads over the network.

- PlayStation (`psx`): US discs, 900-frame boots. Pass
  `--firmware "scph5501.bin=$BIOS"` on both commands below. The recordings
  pin P1 device 1 and P2 device 0 explicitly. A candidate that only labels
  digital buttons without advertising those ports blocks at controller
  selection, even if its default pad is digital. This does not affect boots.
  For new campaigns that need descriptor-only cores, use the `psx` default
  (`--single-pad`) rather than explicit controller IDs.
- Dreamcast (`dc`): 1,200-frame boots. The pinned Flycast build uses its
  built-in BIOS. Do not supply external firmware.
- Sega CD (`segacd`): US discs, 900-frame boots. Pass
  `--firmware "bios_CD_U.bin=$BIOS"` on both commands. Genesis Plus GX
  51348f6 loads the regional CD boot ROM even with its cartridge BIOS option
  disabled (`core/loadrom.c`, `load_bios(SYSTEM_MCD)`). The port uses US
  region and no audio filter. The sample excludes 32X and later discs.

PlayStation and Dreamcast comparisons use the port's interpreter. Their boot
samples use ascending boot IDs (derived from the filename hash) among the discs
already scanned, skipping gameplay titles, repeated titles and later discs.
The scans reached F on PlayStation and M on Dreamcast. Sega CD instead starts
with a fixed 100-title subset and boots every title not selected for gameplay.
Candidate outcomes are not selection criteria.

Restore once per system into a new directory. This links the library as `roms/`,
copies the inputs and replays the reference to reconstruct private per-frame
locks. Lab checks gameplay against the committed inspection IDs and the tool
checks the boot lock checksums. A changed recording, reference or result isn't
a new baseline. Keep the library mounted at the same location.

```sh
system=nes  # any system ID from the table
work=.retroflux/regressions/$system
mise run lab:regressions -- restore "regressions/$system" \
  --library "$LIBRARY" --reference "$REF" --output "$work" -j 6
```

If the plans list `firmware`, pass each `--firmware NAME=FILE` to both
`restore` and `compare`. Lab checks the file size and BLAKE3 against the pins
before starting workers. Do not put firmware or local paths in the plans.

Rebuild the **candidate**, not the locks, as you fix the emulator. Run the
available suites offline with the port's comparison options. Add `--json` for full Lab
reports, including the first difference in each failing case.

```sh
mise run lab:regressions -- compare "$work" --system "$system" \
  --reference "$REF" --candidate "$CANDIDATE" -j 6
```

The wrapper uses the NES reference mixer and defaults for SNES and Nintendo
handhelds. Sega cartridge comparisons force USA except on Pico, which uses
automatic region selection. They disable the Genesis/Pico audio filter or
SMS/SG-1000 FM and select the appropriate hardware. Game Gear boots run in
two groups: native `.gg` and `.sms` compatibility (`gg-sms`). For one case,
use Lab directly with the corresponding [candidate options](../tools/playtest_regressions.py).
For example, for NES:

```sh
lab=target/release/retroflux-lab
"$lab" suite run "$work/lock.json" --reference "$REF" --candidate "$CANDIDATE" \
  --candidate-option retroflux_nes_audio=reference --case super-mario-bros
```

Exit 0 means all selected cases matched, 1 means differences, 2 means blocked or
invalid (possibly with differences too). A `null` boot pin means the reference
could not reliably reproduce the case. These cases stay in the plan as blocked:
four NES mapper 547 titles, one SNES BS-X title, two GB and three GBC cartridges,
and four GBA cases. The Daigassou DS expansion cartridge failed at frame zero;
Rockman EXE 4.5, Boktai 2 and Shin Bokura no Taiyou produced inconsistent
results across cold reference runs. Five Neo Geo sets (`bakatono`, `irrmaze`,
`janshin`, `mahretsu`, `minasan`) stopped at frame zero in the reference worker.
Four sampled Dreamcast boots differed between cold reference runs: Chicken Run,
Harusame Youbi, Heisei Mahjong-sou and Love Hina - Smile Again.
Use the [diff tools](diff.md) to investigate a mismatch. Do not treat an
existing candidate failure as the expected output.

## Add a system

1. Follow the [library campaign](playtest.md#split-a-library-into-playtests-and-boot-tests).
   Keep trials private. Watch and review actual gameplay before selecting inputs.
2. Assemble the final disjoint library split in a private directory. Keep
   `recordings/<id>.rfr`, `plan.json`, the [suite](suites.md#review-then-freeze)
   `inspect.json` and `freeze.json` reports (`--json`), `lock.json`, `boot.json`,
   `boots/` and the final `boot record --json` report as `record.json`.
3. Confirm the inputs and annotations can be shared. Check for names, passwords
   and private paths. Promote to a **new** directory and review the diff. Add
   `--bundles` to preserve same-title cartridge directories on Genesis. For
   `--boot-only`, supply just `boot.json`, `boots/` and `record.json` and
   omit all gameplay files:

   ```sh
   mise run lab:regressions -- promote "$PRIVATE_CORPUS" --output "regressions/$system"
   ```

4. Restore and compare as above. If repeated cold runs on the same content and
   pinned reference disagree, keep the case in the plan with a `null` boot pin.
   Never replace a pin with a candidate result. Restore again from scratch.
5. Only commit the portable plans, `baseline.json`
   and approved `.rfr` inputs. The baseline stores hashes, not emulator output,
   candidate failures or raw trial reports. Keep source trials until promotion
   has been verified.
6. Register reviewed gameplay in the port's normal acceptance group alongside
   existing locks. Pin the port plan and reproduced lock, document a single-case
   command and run it from the port. Keep the candidate's first difference or
   blocker visible; don't filter the roster by candidate success.
