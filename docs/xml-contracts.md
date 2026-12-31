# ES-DE XML contracts

These are **Retroflux validation profiles**, not official ES-DE schemas.
The [pinned source](https://gitlab.com/es-de/emulationstation-de/-/tree/0b2897d7d266607cf239138e0a374a4f69a814ed)
contains parsers, examples and field declarations, but no XSDs. We use
XSD 1.0 for offline checks and editor integration. Strict authoring checks
are separate from the runtime readers: for example, an unknown metadata
field fails validation but doesn't break browsing.

| Profile | Reference in the pinned checkout | Examples of strict checks |
| --- | --- | --- |
| [gamelist](../schemas/es-de/gamelist.xsd) | `es-app/src/MetaData.cpp`, `GamelistFileParser.cpp` | Game vs. folder fields, required paths, uniqueness, flags, rating range, timestamps and counts |
| [es_systems](../schemas/es-de/es_systems.xsd) | `es-app/src/SystemData.cpp`, `resources/systems/*/es_systems.xml` | Field order, IDs, extensions, commands and labels |
| [capabilities](../schemas/es-de/capabilities.xsd) | `es-core/src/ThemeData.cpp`, `THEMES-DEV.md` | Options, named variants, override targets and transition routes |
| [theme](../schemas/es-de/theme.xsd) | `es-core/src/ThemeData.cpp`, `THEMES-DEV.md` | Views, conditional nesting, required attributes, component-specific properties and literal types |

For the complete game, folder and document mapping, see the
[ES-DE mapping](library-catalog.md#xml-to-sql-contract). The opt-in
[v2 SQL schema](../schemas/es-de/catalog.sql) stores typed metadata and
activity separately. The [adapter](../crates/retroflux-library/src/metadata/projection.rs)
owns XML names, not the [application schema](catalog-schema.md).

## Validate files

Install Python 3 and `xmllint` (libxml2 utilities). From this checkout:

```sh
mise run xml:validate -- gamelist "$HOME/ES-DE/gamelists/gb/gamelist.xml"
mise run xml:validate -- es_systems "$HOME/ES-DE/custom_systems/es_systems.xml"
mise run xml:validate -- capabilities "$THEME/capabilities.xml"
mise run xml:validate -- theme "$THEME/theme.xml" "$THEME/gb/theme.xml"
mise run xml:validate -- theme "$THEME/theme.xml" --capabilities "$THEME/capabilities.xml"
```

Pass one profile and one or more UTF-8 files. A nonzero exit means a file
failed to validate or the tool couldn't run. The [validator](../tools/library-oracle/test_schemas.py)
rejects DTDs, processing instructions and namespaces; it does not follow
includes, fetch resources or run commands. It normalizes ES-DE's optional
`alternativeEmulator` sibling of `gameList` and `loadExclusive` sibling of
`systemList` in memory. A generic XML editor will reject these two-root
fragments before applying an XSD. Diagnostics refer to normalized XML.

The capabilities profile rejects duplicate options and suppressed profiles.
The CLI also rejects the reserved variant name `all`, built-in transition
profile names, missing `en_US` when languages are declared, and duplicate
labels per locale, override triggers, routes and singleton fields. It checks
command labels for system definitions with multiple commands.

For `theme`, pass `--capabilities` to check selectors against an explicit
manifest. This checks each variant, aspect ratio, color scheme, font size,
language and transition profile, even in inactive blocks. `all` selects
all declared variants. If a theme declares no languages, ES-DE skips
language blocks; we still check their names against the supported locale
list. This allows dormant translations such as Art Book's. A standalone
file check without the manifest validates structure and literal types only.

## Strict literals versus runtime parsing

For theme properties the profiles require decimal floats (no exponents),
exactly two decimals for a pair, decimal `xs:unsignedInt` values, and
`true`, `false`, `1` or `0` for booleans. The pinned `ThemeData.cpp` and
Retroflux runtime accept numeric prefixes, exponents and base-prefixed
integers. They read a boolean property as true when its first character
is `1`, `t`, `T`, `y` or `Y`. The manifest's `selectable` uses a different
first-character test for false; the profile still requires XML booleans.
The bundled Linear theme's `folderLinkSize` of `0.48 0.5` fails validation:
it is one float, even though the runtime consumes `0.48`.

Values containing `${...}` are not evaluated. Date ranges are not full
calendar validation. A schema pass doesn't imply path safety, valid platform
IDs, valid resolved theme expressions, existing assets or playable content.
The [theme compiler](emulationstation-themes.md) and [library](library.md)
perform their own checks. Validating a custom system definition does **not**
install it or authorize a launch.

## Check the profiles

```sh
mise run xml:check
ESDE=/path/to/emulationstation-de THEME=/path/to/art-book-next-es-de mise run xml:check
```

The first command uses offline positive and negative fixtures and checks
for drift from the Rust theme vocabulary. It also exercises the opt-in v2
catalog schema in memory with Python's SQLite (3.37+ for STRICT tables),
including relationships, field scope, mixed inventory and pending edits.
Run `mise run library:check` for the Rust adapter's full field round trip,
migration and publication tests. The optional `ESDE` check reads
pinned Git objects, not the working tree. It validates seven system lists,
compares the XML fields and Rust field defaults by scope with
`MetaData.cpp`, and checks the Rust
and XSD component names, 472 property names and types, property attributes
and capability lists against `ThemeData.cpp`.
`THEME` checks a trusted local theme's manifest and all XML files under
its directory, including selectors in fragments not selected at runtime.
It does not follow `<include>` paths. To regenerate the theme vocabulary after
reviewing an upstream change, run `python3 -B tools/theme-oracle/test_schemas.py -u`.
