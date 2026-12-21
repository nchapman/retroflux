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

## Validate files

Install Python 3 and `xmllint` (libxml2 utilities). From this checkout:

```sh
mise run xml:validate -- gamelist "$HOME/ES-DE/gamelists/gb/gamelist.xml"
mise run xml:validate -- es_systems "$HOME/ES-DE/custom_systems/es_systems.xml"
mise run xml:validate -- capabilities "$THEME/capabilities.xml"
mise run xml:validate -- theme "$THEME/theme.xml" "$THEME/gb/theme.xml"
```

Pass one profile and one or more UTF-8 files. A nonzero exit means a file
failed to validate or the tool couldn't run. The [validator](../tools/library-oracle/test_schemas.py)
rejects DTDs, processing instructions and namespaces; it does not follow
includes, fetch resources or run commands. It normalizes ES-DE's optional
`alternativeEmulator` sibling of `gameList` and `loadExclusive` sibling of
`systemList` in memory. A generic XML editor will reject these two-root
fragments before applying an XSD. Diagnostics refer to normalized XML.

The profiles intentionally reject some input the C++ reader tolerates. For
example, `folderLinkSize` is one float; two coordinates are invalid even if
a reader consumes the first number. Date ranges are not full calendar
validation. The CLI also checks command labels when multiple commands are
present. A schema pass doesn't imply path safety, valid platform IDs,
valid resolved theme expressions, existing assets or playable content.
The [theme compiler](emulationstation-themes.md) and [library](library.md)
perform their own checks. Validating a custom system definition does **not**
install it or authorize a launch.

## Check the profiles

```sh
mise run xml:check
ESDE=/path/to/emulationstation-de THEME=/path/to/art-book-next-es-de mise run xml:check
```

The first command uses offline positive and negative fixtures and checks
for drift from the Rust theme vocabulary. The optional `ESDE` check reads
all seven system lists and compares the game and folder fields with
`MetaData.cpp` from the pinned Git object, not the working tree.
`THEME` checks a trusted local theme's manifest and XML files, including
fragments not selected at runtime. To regenerate the theme vocabulary after
reviewing an upstream change, run `python3 -B tools/theme-oracle/test_schemas.py -u`.
