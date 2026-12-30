"""Turn a researched game guide into a small menu of Lab previews, not a route."""

import json
import re


# Physical label -> Lab joypad button. See the ports' input descriptors, especially
# NES src/options.rs (532d2ac), FCEUmm src/drivers/libretro/libretro.c (fb919fb),
# Genesis src/lib.rs (4713de3) and Flycast shell/libretro/libretro.cpp (6c979875).
# Gambatte libgambatte/libretro/libretro.cpp (c0d68b5) maps both models directly.
_TWO_BUTTON = {"A": "a", "B": "b", "Select": "select"}
# Genesis Plus GX 51348f6: libretro/libretro.c DEVICE_PAD2B maps 1/2 to B/A.
# core/system.c treats Start as console Pause except in Game Gear mode.
_SEGA_PAD = {"1": "b", "2": "a"}
_PAUSE_ONLY = ("sms", "sg1000")
_BUTTONS = {
    "nes": _TWO_BUTTON,
    "gb": _TWO_BUTTON,
    "gbc": _TWO_BUTTON,
    "snes": {"A": "a", "B": "b", "X": "x", "Y": "y", "L": "l", "R": "r", "Select": "select"},
    "gba": {"A": "a", "B": "b", "L": "l", "R": "r", "Select": "select"},
    "sms": _SEGA_PAD,
    "gg": _SEGA_PAD,
    "sg1000": _SEGA_PAD,
    "genesis": {"A": "y", "B": "b", "C": "a"},  # default three-button pad
    # FBNeo 88e7f4a5 retro_input.cpp (Classic), Beetle PSX 0e58788 input.c (digital).
    "ng": {"A": "b", "B": "a", "C": "y", "D": "x"},
    "psx": {"Cross": "b", "Circle": "a", "Square": "y", "Triangle": "x",
            "L1": "l", "R1": "r", "L2": "l2", "R2": "r2", "Select": "select"},
    "dc": {"A": "b", "B": "a", "X": "y", "Y": "x", "L": "l2", "R": "r2"},
}
SYSTEMS = tuple(_BUTTONS)
_START_HINTS = {
    "dc": "Dreamcast A (b!) usually confirms menu selections; Dreamcast B (a!) usually cancels. "
          "If a! goes back, use b! instead.",
    "ng": "Neo Geo MVS arcade P1: select! inserts one coin if no credit. Use start! at PUSH P1 START. "
          "Do not insert more coins during tutorials or play.",
    "psx": "PlayStation P1 digital pad: wait through BIOS startup. Use b! for Cross and a! for Circle.",
}
_DIRECTIONS = ("left", "right", "up", "down")
_MAX_CHOICES = 8  # Lab playtest --choice includes idle and chords in this limit.
_TEXT = ("game", "system", "start", "objective")
_LISTS = ("controls", "basics", "tips", "progress")


def _boot(system):
    if not isinstance(system, str) or system not in _BUTTONS:
        raise ValueError("unsupported guide system")
    if system in _PAUSE_ONLY:
        return ["idle", "b!", "a!"]
    if system == "gg":
        return ["idle", "start!", "b!", "a!"]
    if system == "ng":
        return ["idle", "start!", "b!", "select!"]
    label = {"genesis": "C", "psx": "Cross"}.get(system, "A")
    confirm = _BUTTONS[system][label]
    return ["idle", "start!", confirm + "!"]


def _startup_options(system):
    boot = _boot(system)
    presses = [button + '!' for button in _BUTTONS[system].values()]
    return list(_DIRECTIONS) + [press for press in presses if press not in boot]


def guide_prompt(game: str, system: str) -> str:
    boot = _boot(system)
    mapping = ", ".join(f"{k}={v}" for k, v in _BUTTONS[system].items())
    start = ("No Start button. Use b! or a! to begin; never press Pause."
             if system in _PAUSE_ONLY else "Start=start!.")
    alone = "idle" if system in _PAUSE_ONLY else "idle and start!"
    if system in _START_HINTS:
        start += " " + _START_HINTS[system]
    if system == "ng":
        alone = "idle, start! and select!"
    stick = (" For analog movement use lx or ly with a nonzero integer -32768..32767; "
             "negative is left/up. Example: lx=-24000+r2." if system == "dc" else "")
    return f"""Write a short JSON guide for this exact version. Copy these identifiers unchanged:
{json.dumps({'game': game, 'system': system})}
start: how to reach ordinary single-player gameplay from boot, including menu confirmation.
objective: a nearby, visible way to stay alive and interact, not winning or finishing.
Use single-line text (max 320 characters each). Give arrays of up to 8 short strings each: controls (button effects), basics (how to play), tips (survival),
progress (visible evidence of player control, not menus, demos or cutscenes).
Translate physical buttons into lowercase libretro Lab inputs everywhere: {mapping}.
D-pad: left, right, up, down. {start}{stick}
The controller has ONLY the buttons above. Lab offers {_MAX_CHOICES} actions total. Always available: {', '.join(boot)}.
startup_actions: list every EXTRA button needed to reach play, once, from: {', '.join(_startup_options(system))}.
Use [] if none. Reserve menu navigation, name entry, file selection, world map movement and any different confirm.
For a name grid include left, right, up, down when needed. In start, use ONLY always available or reserved actions.
recommended_actions: rank 2-8 distinct gameplay choices, best first. You have {_MAX_CHOICES - len(boot)} slots shared with
startup_actions. Startup always takes priority. Prioritize movement, primary actions and movement+action chords.
Each choice is simultaneous, not a sequence or script.
For a 30 or 60 frame hold use bare buttons for sustained input, ! for a fresh press with
release at end, ~ for a one-frame tap. Join up to four terms with +, e.g. right+b!.
Use {alone} only alone. No player prefixes, macros, opposing directions or other inputs."""


def guide_schema(system=None) -> dict:
    text = {"type": "string", "minLength": 1, "maxLength": 320}
    properties = {key: dict(text) for key in _TEXT}
    properties["system"]["enum"] = list(_BUTTONS) if system is None else [system]
    if system is not None:
        properties['startup_actions'] = {
            'type': 'array', 'maxItems': _MAX_CHOICES - len(_boot(system)),
            'items': {'type': 'string', 'enum': _startup_options(system)},
        }
    for key in _LISTS:
        properties[key] = {"type": "array", "maxItems": 8, "items": dict(text)}
    properties["recommended_actions"] = {
        "type": "array", "minItems": 2, "maxItems": 8,
        "items": {"type": "string", "minLength": 1, "maxLength": 48},
    }
    return {"type": "object", "properties": properties, "required": list(properties),
            "additionalProperties": False}


def _action_key(action, system):
    """Restrict Lab's grammar to one pad and identify reordered equivalent chords."""
    if action == "idle" or (action == "start!" and system not in _PAUSE_ONLY):
        return (action,)
    if system == "ng" and action == "select!":
        return (action,)
    terms = action.split("+")
    if len(terms) > 4:
        raise ValueError("recommended_actions: at most four simultaneous inputs")
    used = set()
    for term in terms:
        axis = re.fullmatch(r"(lx|ly)=(-?[1-9][0-9]{0,4})", term)
        if system == "dc" and axis and -32768 <= int(axis[2]) <= 32767:
            name = axis[1]
        else:
            name = term[:-1] if term.endswith(("!", "~")) else term
            if name not in _DIRECTIONS and name not in _BUTTONS[system].values():
                raise ValueError(f"recommended_actions: invalid {system} input {term!r}")
        if name in used:
            raise ValueError("recommended_actions: repeated input in chord")
        used.add(name)
    if {"left", "right"} <= used or {"up", "down"} <= used:
        raise ValueError("recommended_actions: opposing directions")
    return tuple(sorted(terms))


def validate_guide(value, *, require_startup=False) -> dict:
    # Saved guides and manual overrides may predate the reserved startup slots.
    system = value.get('system') if isinstance(value, dict) else None
    if not isinstance(system, str) or system not in _BUTTONS:
        raise ValueError('unsupported guide system')
    grounded = require_startup or 'startup_actions' in value
    properties = guide_schema(system if grounded else None)["properties"]
    if value.keys() != properties.keys():
        raise ValueError("expected exactly these guide fields: " + ", ".join(properties))
    for key, spec in properties.items():
        items = value[key]
        if spec["type"] == "array":
            if (not isinstance(items, list)
                    or not spec.get("minItems", 0) <= len(items) <= spec["maxItems"]):
                raise ValueError(f"invalid guide array size or type: {key}")
            spec = spec["items"]
        else:
            items = [items]
        for item in items:
            if 'enum' in spec and item not in spec['enum']:
                raise ValueError(f'invalid {system} choice in {key}')
            if (not isinstance(item, str) or not item.strip() or len(item) > spec.get('maxLength', 320)
                    or not item.isprintable()):
                raise ValueError(f"expected short nonblank printable text in {key}")
    startup = value.get('startup_actions', [])
    if len(set(startup)) != len(startup):
        raise ValueError('startup_actions must be distinct')
    actions = value["recommended_actions"]
    if len({_action_key(action, system) for action in actions}) != len(actions):
        raise ValueError("recommended_actions must be distinct")
    return value


def controls(guide: dict, system: str) -> list[str]:
    if validate_guide(guide)["system"] != system:
        raise ValueError("guide system does not match campaign system")
    boot = _boot(system)
    # A guide may omit boot choices. Reserve their slots before applying Lab's cap.
    choices = list(dict.fromkeys(boot + guide.get('startup_actions', []) + guide["recommended_actions"]))
    # Supplement sparse recommendations, never displacing a model choice. Prefer
    # the guide's own movement (including a DC stick) when offering a chord.
    moves = [c for c in choices if c.rstrip("!~") in _DIRECTIONS or ("=" in c and "+" not in c)]
    if not moves:
        moves = ["left", "right"]
        choices.extend(moves)
    if not any("+" in c for c in choices):
        choices.extend(f"{move}+{boot[2]}" for move in moves)
    return choices[:_MAX_CHOICES]


def goal(guide: dict, system: str) -> str:
    choices = controls(guide, system)
    start = ("Use b! or a! to begin; never pause." if system in _PAUSE_ONLY
             else "Use start! only outside gameplay; never pause.")
    if system in _START_HINTS:
        start = _START_HINTS[system] + " " + start
    return " ".join([
        f"Play {guide['game']} ({system}). Reach interactive gameplay and stay alive as long as possible.",
        "Choose safe moves to demonstrate control, not to win. Don't just wait.",
        "Menus, cutscenes and demos don't count. Choose single-player defaults.",
        f"Start: {guide['start']} {start} Retry after loss.",
        f"Nearby objective: {guide['objective']}",
        *(f"{key.title()}: {'; '.join(guide[key])}" for key in _LISTS if guide[key]),
        f"Available inputs: {', '.join(choices)}. ! presses afresh, ~ taps, + combines inputs.",
    ])
