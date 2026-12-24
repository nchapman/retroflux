"""Turn a researched game guide into a small menu of Lab previews, not a route."""

import json
import re


# Physical label -> Lab joypad button. See the ports' input descriptors, especially
# Genesis src/lib.rs (4713de3) and Flycast shell/libretro/libretro.cpp (6c979875).
_BUTTONS = {
    "nes": {"A": "a", "B": "b", "Select": "select"},
    "snes": {"A": "a", "B": "b", "X": "x", "Y": "y", "L": "l", "R": "r", "Select": "select"},
    "gba": {"A": "a", "B": "b", "L": "l", "R": "r", "Select": "select"},
    "genesis": {"A": "y", "B": "b", "C": "a"},  # default three-button pad
    "dc": {"A": "b", "B": "a", "X": "y", "Y": "x", "L": "l2", "R": "r2"},
}
_DIRECTIONS = ("left", "right", "up", "down")
_TEXT = ("game", "system", "start", "objective")
_LISTS = ("controls", "basics", "tips", "progress")


def _boot(system):
    if not isinstance(system, str) or system not in _BUTTONS:
        raise ValueError("unsupported guide system")
    confirm = _BUTTONS[system]["C" if system == "genesis" else "A"]
    return ["idle", "start!", confirm + "!"]


def guide_prompt(game: str, system: str) -> str:
    boot = _boot(system)
    mapping = ", ".join(f"{k}={v}" for k, v in _BUTTONS[system].items())
    stick = (" For analog movement use lx or ly with a nonzero integer -32768..32767; "
             "negative is left/up. Example: lx=-24000+r2." if system == "dc" else "")
    return f"""Write a short JSON guide for this exact version. Copy these identifiers unchanged:
{json.dumps({'game': game, 'system': system})}
start: how to reach ordinary single-player gameplay from boot, including menu confirmation.
objective: a nearby, visible way to stay alive and interact, not winning or finishing.
Use single-line text (max 320 characters each). Give arrays of up to 8 short strings each: controls (button effects), basics (how to play), tips (survival),
progress (visible evidence of player control, not menus, demos or cutscenes).
Translate physical buttons into lowercase libretro Lab inputs everywhere: {mapping}.
D-pad: left, right, up, down. Start=start!.{stick}
recommended_actions: rank 2-8 distinct Lab choice strings for this game, best first.
Lab already provides {', '.join(boot)}. Include them and up to five gameplay options.
Prioritize useful movement in both directions, primary actions and movement+action chords.
Include any different required confirm. Each choice is simultaneous, not a sequence or script.
For a 30 or 60 frame hold use bare buttons for sustained input, ! for a fresh press with
release at end, ~ for a one-frame tap. Join up to four terms with +, e.g. right+b!.
Use idle and start! only alone. No player prefixes, macros, opposing directions or other inputs."""


def guide_schema() -> dict:
    text = {"type": "string", "minLength": 1, "maxLength": 320}
    properties = {key: dict(text) for key in _TEXT}
    properties["system"]["enum"] = list(_BUTTONS)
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
    if action in ("idle", "start!"):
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


def validate_guide(value) -> dict:
    properties = guide_schema()["properties"]
    if not isinstance(value, dict) or value.keys() != properties.keys():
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
            if (not isinstance(item, str) or not item.strip() or len(item) > spec["maxLength"]
                    or not item.isprintable()):
                raise ValueError(f"expected short nonblank printable text in {key}")
    system = value["system"]
    if system not in _BUTTONS:
        raise ValueError("unsupported guide system")
    actions = value["recommended_actions"]
    if len({_action_key(action, system) for action in actions}) != len(actions):
        raise ValueError("recommended_actions must be distinct")
    return value


def controls(guide: dict, system: str) -> list[str]:
    if validate_guide(guide)["system"] != system:
        raise ValueError("guide system does not match campaign system")
    boot = _boot(system)
    # A guide may omit boot choices. Reserve their slots before applying Lab's cap.
    choices = list(dict.fromkeys(boot + guide["recommended_actions"]))
    # Supplement sparse recommendations, never displacing a model choice. Prefer
    # the guide's own movement (including a DC stick) when offering a chord.
    moves = [c for c in choices if c.rstrip("!~") in _DIRECTIONS or ("=" in c and "+" not in c)]
    if not moves:
        moves = ["left", "right"]
        choices.extend(moves)
    if not any("+" in c for c in choices):
        choices.extend(f"{move}+{boot[2]}" for move in moves)
    return choices[:8]


def goal(guide: dict, system: str) -> str:
    choices = controls(guide, system)
    return " ".join([
        f"Play {guide['game']} ({system}). Reach interactive gameplay and stay alive as long as possible.",
        "Choose safe moves to demonstrate control, not to win. Don't just wait.",
        "Menus, cutscenes and demos don't count. Choose single-player defaults.",
        f"Start: {guide['start']} Use start! only outside gameplay; never pause. Retry after loss.",
        f"Nearby objective: {guide['objective']}",
        *(f"{key.title()}: {'; '.join(guide[key])}" for key in _LISTS if guide[key]),
        f"Available inputs: {', '.join(choices)}. ! presses afresh, ~ taps, + combines inputs.",
    ])
