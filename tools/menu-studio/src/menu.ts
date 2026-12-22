// Representative content, not an emulator or a second settings store.
export const screens = [
  "Pause menu",
  "Game settings",
  "App settings",
  "Library",
] as const;
export type Screen = (typeof screens)[number];
export const colors = {
  Mint: "#69eed1",
  Sky: "#7dc9ff",
  Lilac: "#c0a3ff",
  Pink: "#ff98c5",
  Coral: "#ff967e",
  Gold: "#ffd568",
};
export type Row = {
  label: string;
  choices?: string[];
  kind?: "switch" | "scale" | "color" | "binding" | "disc";
  help?: string;
  children?: Row[];
  defaultIndex?: number;
};
type Category = { name: string; rows: Row[] };
const option = (label: string, ...choices: string[]): Row => ({
  label,
  choices,
});
const actions = (...labels: string[]) => labels.map((label) => ({ label }));

// Studio fixtures: largest non-neutral cluster covering at least 5% of
// the 64×36 system artwork sample (Art Book Next d772d07, Screenshots).
// GBA has no such cluster. Never take the hue from a game's cover.
const systems = [
  {
    name: "Super Nintendo",
    artBook: "#547c71",
    rows: actions(
      "Summit Trail",
      "Star Circuit",
      "Moon Garden",
      "Harbor Lights",
      "Wind Valley",
      "Cloud Castle",
    ),
  },
  {
    name: "Game Boy",
    artBook: "#9bc008",
    rows: actions("Tiny Peak", "Pocket Race", "Mint Quest"),
  },
  {
    name: "Game Boy Advance",
    artBook: null,
    rows: actions("Ember Coast", "Night Rally", "Paper Wings"),
  },
  {
    name: "PlayStation",
    artBook: null,
    rows: actions("Skybound", "Ocean Circuit"),
  },
  {
    name: "PICO-8",
    artBook: "#813e40",
    rows: actions("Orbit Dash", "Lemon Loop", "Wild Skies"),
  },
];
const buttons = [
  "A",
  "B",
  "X",
  "Y",
  "L1",
  "R1",
  "L2",
  "R2",
  "L3",
  "R3",
  "Up",
  "Down",
  "Left",
  "Right",
  "Start",
  "Select",
];
const shortcuts = ["None", ...buttons.slice(0, -2).map((b) => "Select + " + b)];
const binding = (label: string, choices: string[], defaultIndex = 0): Row => ({
  label,
  choices,
  defaultIndex,
  kind: "binding",
  help: "Assign a button or clear it. Buttons already in use swap places.",
});
const toggle = (label: string, enabled = true, help?: string): Row => ({
  label,
  choices: enabled ? ["On", "Off"] : ["Off", "On"],
  kind: "switch",
  help,
});
const scale = Array.from({ length: 8 }, (_, i) => 85 + i * 5 + "%");
const appearance = [
  option("Theme", "Stock", "Art Book Next", "Modern"),
  { ...option("UI Size", ...scale), kind: "scale", defaultIndex: 3 },
  {
    ...option("Accent Color", ...Object.keys(colors)),
    kind: "color",
    help: "Stock uses this color for both the selection and background tint.",
  },
  option("Color Scheme", "Default", "Dark", "Light"),
  option("Variant", "List", "Grid", "Carousel"),
  option("Font Size", "Medium", "Large", "Small"),
] satisfies Row[];
const pause = actions(
  "Resume",
  "Save State",
  "Load State",
  "Game Settings",
  "Reset",
  "Quit Game",
);
export const pages: Record<Screen, Category[]> = {
  "Pause menu": [{ name: "Pause", rows: pause }],
  "Game settings": [
    {
      name: "Frontend",
      rows: [
        {
          ...option("Screen Scaling", "Aspect", "Integer"),
          help: "Integer uses whole pixels when the picture fits.",
        },
        {
          ...option("Screen Effect", "None", "Scanlines"),
          help: "Add horizontal lines to the game image.",
        },
        toggle("Sound", true, "Play game audio at the current volume."),
        {
          ...option("Fast Forward", "2×", "4×", "8×", "Unlimited"),
          help: "Limit playback speed while fast-forwarding.",
        },
      ],
    },
    {
      name: "Emulator",
      rows: [
        {
          label: "Video",
          children: [
            toggle(
              "Show Overscan",
              false,
              "Show the outer edges of the original video signal.",
            ),
            toggle("Color Correction"),
            {
              ...option(
                "Video Filter",
                "Disabled",
                "Composite",
                "S-Video",
                "RGB",
                "Monochrome",
              ),
              help: "Simulate the signal from a classic console.",
            },
            {
              ...option(
                "Internal Rendering Resolution",
                "Native",
                "2× native",
                "3× native",
                "4× native",
                "6× native",
                "8× native",
              ),
              help: "Higher resolutions may affect performance on slower devices.",
            },
          ],
        },
        {
          label: "Audio",
          children: [
            option("Sample Rate", "Automatic", "32 kHz", "44.1 kHz", "48 kHz"),
            toggle("Stereo", true),
          ],
        },
        {
          ...option("Region", "Automatic", "NTSC", "PAL"),
          help: "Some changes require restarting the game.",
        },
      ],
    },
    {
      name: "Controls",
      rows: [
        option("Player", "1", "2", "3", "4"),
        ...buttons.map((btn, i) =>
          binding("Button " + btn, ["None", ...buttons], i + 1),
        ),
      ],
    },
    {
      name: "Shortcuts",
      rows: [
        option("Open Menu", "L3 + R3", "Start + Select"),
        ...[
          "Save State",
          "Load State",
          "Previous Slot",
          "Next Slot",
          "Fast Forward",
          "Mute",
        ].map((name) => binding(name, shortcuts)),
      ],
    },
    {
      name: "Save",
      rows: actions("Save for Game", "Save for System", "Restore Defaults"),
    },
  ],
  "App settings": [
    {
      name: "Appearance",
      rows: appearance,
    },
    {
      name: "Display",
      rows: [
        option("Aspect Ratio", "Automatic", "4:3", "16:9"),
        option("Transitions", "Automatic", "Slide", "Fade", "Instant"),
        toggle("Video Previews"),
        toggle("Animations"),
      ],
    },
    {
      name: "General",
      rows: [
        option("Language", "English", "Français", "Deutsch", "Español"),
        toggle("Navigation Sounds"),
      ],
    },
  ],
  Library: systems,
};
export type Input =
  | "up"
  | "down"
  | "left"
  | "right"
  | "prev"
  | "next"
  | "select"
  | "back"
  | "clear"
  | "actions"
  | "start";
export type Action =
  | Input
  | { screen: Screen }
  | { tab: number }
  | { row: number; delta?: number }
  | { choose: number }
  | { slot: number }
  | { scale: number }
  | { accent: number }
  | { focus: number }
  | { games: string[] | undefined }
  | "dismiss";
type Values = Record<string, number>;
export type State = {
  screen: Screen;
  tab: number;
  row: number;
  game: string;
  system: number;
  // The studio can switch screens without launching the highlighted game.
  previewSystem: number;
  values: Values;
  slots: Record<string, boolean>;
  slot: number;
  games?: string[];
  actions?: boolean;
  group?: number;
  picker?: number;
  dialog?: string;
  playing?: boolean;
  notice?: string;
};
export const initial: State = {
  screen: "Pause menu",
  tab: 0,
  row: 0,
  game: "Summit Trail",
  system: 0,
  previewSystem: 0,
  values: {},
  slot: 0,
  slots: {},
};
function appearanceValue(s: State, label: string) {
  const row = appearance.find((r) => r.label === label)!;
  return row.choices![
    s.values["App settings/0/" + label] ?? row.defaultIndex ?? 0
  ];
}
export function menuScale(s: State) {
  return parseInt(appearanceValue(s, "UI Size"), 10);
}
export function accent(s: State) {
  return appearanceValue(s, "Accent Color") as keyof typeof colors;
}
export const slotKey = (s: State) => s.game + "/" + s.slot;
export function menuRows(s: State): Row[] {
  const category = pages[s.screen][s.tab];
  if (s.screen === "Library" && s.games) return actions(...s.games);
  if (
    s.screen === "App settings" &&
    s.tab === 0 &&
    appearanceValue(s, "Theme") === "Stock"
  )
    return appearance.slice(0, 3);
  if (s.screen === "Game settings" && category.name === "Emulator") {
    if (s.group !== undefined) return category.rows[s.group].children!;
    if (s.game === "Skybound")
      return [
        ...category.rows,
        {
          label: "Disc",
          kind: "disc",
          choices: ["Disc 1", "Disc 2", "Disc 3"],
          help: "Insert a disc for this session.",
        },
      ];
  }
  return category.rows;
}
function key(s: State, row: Row) {
  const base = s.screen + "/" + s.tab + "/";
  const player =
    s.screen === "Game settings" && s.tab === 2 && row.kind === "binding"
      ? (s.values[base + "Player"] ?? 0) + "/"
      : "";
  return (
    base + player + (s.group === undefined ? "" : s.group + "/") + row.label
  );
}
function indexOfValue(s: State, row: Row) {
  return s.values[key(s, row)] ?? row.defaultIndex ?? 0;
}
export function value(s: State, index: number) {
  const row = menuRows(s)[index];
  return row ? indexOfValue(s, row) : 0;
}

function visibleSystem(s: State) {
  return s.screen === "Library" ? s.tab : s.previewSystem;
}

// Stock follows the studio accent. A theme without a usable tint gets graphite.
export function surfaceSeed(s: State): string | undefined {
  switch (appearanceValue(s, "Theme")) {
    case "Stock":
      return undefined;
    case "Modern":
      return appearanceValue(s, "Color Scheme") === "Light"
        ? "#334ff0"
        : "#0afdca";
    case "Art Book Next":
      return systems[visibleSystem(s)].artBook ?? "#303034";
    default:
      return "#303034";
  }
}
const wrap = (index: number, length: number) => (index + length) % length;
function open(s: State, screen: Screen, row = 0): State {
  return {
    ...s,
    screen,
    row,
    group: undefined,
    picker: undefined,
    games: undefined,
    actions: false,
    previewSystem: visibleSystem(s),
    tab: screen === "Library" ? visibleSystem(s) : 0,
    dialog: undefined,
    playing: false,
    notice: undefined,
  };
}
function apply(s: State, row: Row, index: number): State {
  if (!row.choices?.[index]) return s;
  const values = { ...s.values, [key(s, row)]: index };
  if (row.kind === "binding" && index !== 0) {
    const occupied = menuRows(s).find(
      (other) =>
        other.kind === "binding" &&
        other.label !== row.label &&
        indexOfValue(s, other) === index,
    );
    if (occupied) values[key(s, occupied)] = indexOfValue(s, row);
  }
  const updated = { ...s, values, picker: undefined };
  if (row.kind === "disc")
    return {
      ...open(updated, "Pause menu"),
      notice: row.choices[index] + " inserted",
    };
  return updated;
}

function activate(s: State, label: string): State {
  if (s.screen === "Library")
    return {
      ...open(s, "Pause menu"),
      system: s.tab,
      game: label,
      playing: true,
      slot: 0,
    };
  switch (label) {
    case "Resume":
      return { ...s, playing: true };
    case "Game Settings":
      return open(s, "Game settings");
    case "Save State":
      return {
        ...s,
        slots: { ...s.slots, [slotKey(s)]: true },
        notice: "State saved · Slot " + s.slot,
      };
    case "Load State":
      return s.slots[slotKey(s)]
        ? { ...s, playing: true, notice: "State loaded · Slot " + s.slot }
        : { ...s, notice: "Slot " + s.slot + " is empty" };
    case "Reset":
    case "Quit Game":
    case "Restore Defaults":
      return { ...s, dialog: label };
    case "Save for Game":
      return { ...s, notice: "Saved for " + s.game };
    case "Save for System":
      return { ...s, notice: "Saved for " + systems[s.system].name };
    default:
      return s;
  }
}
function confirm(s: State): State {
  if (s.dialog === "Quit Game") return open(s, "Library");
  if (s.dialog === "Restore Defaults")
    return {
      ...s,
      dialog: undefined,
      values: Object.fromEntries(
        Object.entries(s.values).filter(
          ([k]) => !k.startsWith("Game settings/"),
        ),
      ),
      notice: "Defaults restored",
    };
  return { ...s, dialog: undefined, playing: true, notice: "Game reset" };
}
function back(s: State): State {
  if (s.picker !== undefined) return { ...s, picker: undefined };
  if (s.group !== undefined) return { ...s, row: s.group, group: undefined };
  switch (s.screen) {
    case "Pause menu":
      return { ...s, playing: true };
    case "Game settings":
      return open(s, "Pause menu", 3);
    case "App settings":
      return open(s, "Library");
    case "Library":
      return s.games
        ? { ...s, games: undefined, row: 0 }
        : { ...s, notice: "At library root" };
  }
}
export function move(state: State, action: Action): State {
  const s = { ...state, notice: undefined } as State;
  if (action === "dismiss") return s;
  if (typeof action === "object") {
    if ("screen" in action) return open(s, action.screen);
    if ("scale" in action) {
      const index = scale.indexOf(action.scale + "%");
      if (index < 0) return state;
      return {
        ...s,
        values: {
          ...s.values,
          "App settings/0/UI Size": index,
        },
      };
    }
    if ("accent" in action && !Object.keys(colors)[action.accent]) return state;
    if ("accent" in action)
      return {
        ...s,
        values: { ...s.values, "App settings/0/Accent Color": action.accent },
      };
    if ("slot" in action) return { ...s, slot: wrap(action.slot, 10) };
    if ("focus" in action) return { ...s, row: action.focus };
    if ("games" in action)
      return {
        ...s,
        games: action.games,
        row: action.games === s.games ? s.row : 0,
        actions: false,
      };
    if ("tab" in action)
      return pages[s.screen][action.tab]
        ? {
            ...s,
            tab: action.tab,
            group: undefined,
            picker: undefined,
            row: 0,
            games: undefined,
          }
        : s;
    if ("choose" in action) {
      const row = menuRows(s)[s.row];
      return row ? apply(s, row, action.choose) : s;
    }
    if (!menuRows(s)[action.row]) return s;
    return move(
      { ...s, row: action.row },
      action.delta === -1 ? "left" : action.delta === 1 ? "right" : "select",
    );
  }
  if (s.playing) return open(s, "Pause menu");
  if (s.dialog)
    return action === "back"
      ? { ...s, dialog: undefined }
      : action === "select"
        ? confirm(s)
        : state;
  if (s.actions) return action === "back" ? { ...s, actions: false } : state;
  if (action === "back") return back(s);
  const rows = menuRows(s);
  const row = rows[s.row];
  const delta =
    action === "left" || action === "up" || action === "prev" ? -1 : 1;
  if (s.picker !== undefined && row?.choices) {
    if (action === "select") return apply(s, row, s.picker);
    return ["up", "down", "left", "right"].includes(action)
      ? { ...s, picker: wrap(s.picker + delta, row.choices.length) }
      : s;
  }
  if (action === "start" && s.screen === "Library")
    return open(s, "App settings");
  if (
    action === "prev" ||
    action === "next" ||
    (s.screen === "Library" && (action === "left" || action === "right"))
  ) {
    const count = pages[s.screen].length;
    return count === 1 ? s : move(s, { tab: wrap(s.tab + delta, count) });
  }
  if (!row) return action === "select" ? back(s) : s;
  if (action === "up" || action === "down")
    return { ...s, row: wrap(s.row + delta, rows.length) };
  if (action === "actions" && s.screen === "Library")
    return { ...s, actions: true };
  if (action === "clear") {
    if (row.kind === "disc") return s;
    if (s.screen === "Library") return activate(s, row.label);
    return row.choices
      ? apply(s, row, row.kind === "binding" ? 0 : (row.defaultIndex ?? 0))
      : s;
  }
  if (action !== "select" && action !== "left" && action !== "right") return s;
  if (row.choices) {
    const current = indexOfValue(s, row);
    if (action === "select" && row.kind !== "switch")
      return { ...s, picker: current };
    const next = current + delta;
    if (row.kind === "disc")
      return { ...s, picker: wrap(next, row.choices.length) };
    return apply(
      s,
      row,
      row.kind === "scale"
        ? Math.max(0, Math.min(row.choices.length - 1, next))
        : wrap(next, row.choices.length),
    );
  }
  if (action !== "select")
    return s.screen === "Pause menu" && [1, 2].includes(s.row)
      ? move(s, { slot: s.slot + delta })
      : s;
  if (row.children) return { ...s, group: s.row, row: 0 };
  return activate(s, row.label);
}
