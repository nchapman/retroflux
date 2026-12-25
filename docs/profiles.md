# Desktop playback settings

Desktop playback settings now belong to the [library](library.md#launch-games),
not a standalone CLI profile. Start `retroflux ui ROOT`, launch the game and
press **F1** or **L3 + R3**. Under **Options**, adjust the frontend, core,
controller mappings or shortcuts. Changes apply to the current session.

Use **Save Changes → Save for Game** to remember overrides for this game or
**Save for System** to set the emulator defaults and clear this game's
overrides. Quitting saves progress, not unsaved settings. See
[in-game options](ui.md#in-game-options) for details.

For headless diagnostics, [core options](cli.md#core-options) are separate
from library preferences. `run` doesn't read or write desktop profiles.
