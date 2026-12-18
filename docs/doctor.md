# Check a Retroflux project

From a [project](projects.md) checkout, run this in CI without a local file,
core builds, recordings, locks or game content:

```sh
retroflux-lab doctor --public --json
```

`--public` validates `retroflux.toml` and parses each selected suite's JSON
plan. It checks the plan's SHA-256 against the pin manifest and requires a
pin for the exact workspace `lock.json` (frozen) or every workspace recording
(live). All entries, including extra pins, need a 64-digit hexadecimal digest
and a unique, safe project-relative path. Plan content and recording paths
must be safe relative paths too. Plan and pin manifest paths cannot traverse
symlinks.

The report says `Scope: public only` (`"scope": "public"` in JSON). Lab
ignores even an explicit `--local` in this mode. It does not check binaries,
open private inputs or verify the bytes of non-plan pins. A pass does not
mean the suite is ready to replay.

## Check local readiness

```sh
retroflux-lab --local retroflux.local.toml doctor
retroflux-lab --local retroflux.local.toml doctor --group acceptance
retroflux-lab --local retroflux.local.toml doctor --suite base
```

Without `--public`, doctor checks the reference digest and candidate path,
verifies all selected pins, compares frozen plans with their locks and checks
that recordings and content are present. It does not load cores or run cases.

Both modes default to **all suites**. Choose either `--group` (`acceptance`,
`compatibility` or `diagnostics`) or `--suite NAME` to narrow the checks.
The project schema is always validated as a whole. An unknown suite, empty
selection or failed check exits with status 2; success exits with status 0.
