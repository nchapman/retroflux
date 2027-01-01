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
// Four interaction types. Decorations don't introduce new navigation modes.
type Label = { label: string; help?: string };
export type Choice = Label & {
  kind: "choice";
  choices: string[];
  defaultIndex?: number;
  variant?: "color" | "binding" | "disc";
  clamp?: boolean;
  restart?: boolean;
};
type Toggle = Label & {
  kind: "switch";
  choices: ["Off", "On"];
  defaultIndex: number;
};
export type Row =
  | Choice
  | Toggle
  | (Label & { kind: "action"; slots?: boolean })
  | (Label & { kind: "group"; children: Row[] });
export type Setting = Choice | Toggle;
export function isBinding(row: Row): row is Choice & { variant: "binding" } {
  return row.kind === "choice" && row.variant === "binding";
}
export function isDisc(row: Row) {
  return row.kind === "choice" && row.variant === "disc";
}
type Category = { name: string; rows: Row[] };
const option = (label: string, ...choices: string[]): Choice => ({
  kind: "choice",
  label,
  choices,
});
const actions = (...labels: string[]) =>
  labels.map((label) => ({ kind: "action" as const, label }));
const byTitle = (a: Label, b: Label) => a.label.localeCompare(b.label);

// Studio fixtures: largest non-neutral cluster covering at least 5% of
// the 64×36 system artwork sample (Art Book Next d772d07, Screenshots).
// GBA has no such cluster. Never take the hue from a game's cover.
// Keep the grid grouped by maker even when a product name starts with "Super".
export const systems = [
  {
    name: "Nintendo Game Boy",
    shortName: "Game Boy",
    icon: "game-boy",
    artBook: "#9bc008",
    rows: actions("Tiny Peak", "Pocket Race", "Mint Quest"),
  },
  {
    name: "Nintendo Game Boy Advance",
    shortName: "GBA",
    icon: "game-boy-advance",
    artBook: null,
    rows: actions("Ember Coast", "Night Rally", "Paper Wings"),
  },
  {
    name: "Nintendo GameCube",
    shortName: "GameCube",
    icon: "controllercons/gamecube",
    artBook: null,
    rows: actions("Coral Reef", "Turnip Cup"),
  },
  {
    name: "Nintendo 64",
    shortName: "N64",
    icon: "controllercons/n64",
    artBook: null,
    rows: actions("Snow Rush", "Jet Bay"),
  },
  {
    name: "Nintendo Entertainment System",
    shortName: "NES",
    icon: "controllercons/nes",
    artBook: null,
    rows: actions("Copper Knight", "Pixel Patrol", "Space Orchard"),
  },
  {
    name: "Super Nintendo Entertainment System",
    shortName: "SNES",
    icon: "controllercons/snes",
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
    name: "PICO-8 Fantasy Console",
    shortName: "PICO-8",
    icon: "pico-8",
    artBook: "#813e40",
    rows: actions("Orbit Dash", "Lemon Loop", "Wild Skies"),
  },
  {
    name: "Sega Dreamcast",
    shortName: "Dreamcast",
    icon: "controllercons/dreamcast",
    artBook: null,
    rows: actions("Solar Drift"),
  },
  {
    name: "Sega Genesis",
    shortName: "Genesis",
    icon: "controllercons/mega-drive",
    artBook: null,
    rows: actions("Crater Run", "Volt Runner"),
  },
  {
    name: "Sega Saturn",
    shortName: "Saturn",
    icon: "controllercons/sega-saturn",
    artBook: null,
    rows: actions("Prism Arena"),
  },
  {
    name: "Sony PlayStation",
    shortName: "PS1",
    icon: "controllercons/ps1",
    artBook: null,
    rows: actions("Skybound", "Ocean Circuit"),
  },
].map((system) => ({ ...system, rows: system.rows.sort(byTitle) }));
export const folders = [
  ...systems,
  {
    name: "All Games",
    shortName: "All Games",
    icon: "all-games",
    rows: systems.flatMap((system) => system.rows).sort(byTitle),
  },
];
// Studio titles are unique across the fixture catalog, even when filtered.
export function gameSystem(title: string) {
  return systems.findIndex((system) =>
    system.rows.some((row) => row.label === title),
  );
}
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
const binding = (
  label: string,
  choices: string[],
  defaultIndex = 0,
): Choice => ({
  label,
  choices,
  defaultIndex,
  kind: "choice",
  variant: "binding",
  help: "Assign a button or clear it. Buttons already in use swap places.",
});
const toggle = (label: string, enabled = true, help?: string): Toggle => ({
  label,
  choices: ["Off", "On"],
  defaultIndex: enabled ? 1 : 0,
  kind: "switch",
  help,
});
const scale = Array.from({ length: 8 }, (_, i) => 85 + i * 5 + "%");
const appearance = [
  option("Theme", "Stock", "Art Book Next", "Modern"),
  { ...option("UI Size", ...scale), clamp: true, defaultIndex: 3 },
  {
    ...option("Accent Color", ...Object.keys(colors)),
    variant: "color",
    help: "Stock uses this color for both the selection and background tint.",
  },
  option("Color Scheme", "Default", "Dark", "Light"),
  option("Variant", "List", "Grid", "Carousel"),
  option("Font Size", "Medium", "Large", "Small"),
] satisfies Choice[];
const stockAppearance = appearance.slice(0, 3);
// A dense emulator page with long help, restart notes and repeated numeric values.
const audio: Row[] = [
  {
    ...option("PSG Audio Chip", "HuC6280A", "HuC6280"),
    restart: true,
    help: "Choose which revision of the sound chip to emulate. Restart the game to apply this setting.",
  },
  {
    ...option("Sound Output Rate", "Native", "44100 Hz", "48000 Hz"),
    restart: true,
    help: "Choose the sample rate for game audio. Restart the game to apply this setting.",
  },
  {
    ...option("Owl Resampler Quality", "0", "1", "2", "3", "4", "5"),
    help: "Only for a 'Sound Output Rate' of 44100 Hz. Higher values give better signal-to-noise ratio and preservation of higher frequencies but increase the computation cost and may cause higher latency and clipping if the volume is set too high.",
  },
  ...Array.from({ length: 6 }, (_, channel) => ({
    ...option(
      `PSG Channel ${channel} Volume`,
      ...Array.from({ length: 21 }, (_, i) => i * 5 + "%"),
    ),
    defaultIndex: 20,
    clamp: true,
    help: `Adjust channel ${channel} independently of the other sound channels. Set it to 0% to mute it.`,
  })),
  toggle("Stereo", true, "Play the left and right channels separately."),
];
const pause: Row[] = [
  ...actions("Resume"),
  { kind: "action", label: "Save State", slots: true },
  { kind: "action", label: "Load State", slots: true },
  ...actions("Game Settings", "Reset", "Quit Game"),
];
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
          kind: "group",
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
          kind: "group",
          label: "Audio",
          children: audio,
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
  Library: [
    { name: "Library", rows: actions(...folders.map((folder) => folder.name)) },
  ],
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
  // Keep the library position independent of settings and the simulated game.
  folder?: number;
  libraryRow: number;
  gameCursors: Record<number, string>;
  values: Values;
  slots: Record<string, boolean>;
  slot: number;
  games?: Row[];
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
  system: gameSystem("Summit Trail"),
  libraryRow: 0,
  gameCursors: {},
  values: {},
  slot: 0,
  slots: {},
};
function appearanceValue(s: State, label: string) {
  const row = appearance.find((r) => r.label === label)!;
  return row.choices[
    s.values["App settings/0/" + label] ?? row.defaultIndex ?? 0
  ];
}
export function menuScale(s: State) {
  return parseInt(appearanceValue(s, "UI Size"), 10);
}
export function accent(s: State) {
  return appearanceValue(s, "Accent Color") as keyof typeof colors;
}
export const slotKey = (s: State, slot = s.slot) => s.game + "/" + slot;
export function menuRows(s: State): Row[] {
  const category = pages[s.screen][s.tab];
  if (s.screen === "Library" && s.folder !== undefined)
    return s.games ?? folders[s.folder].rows;
  if (
    s.screen === "App settings" &&
    s.tab === 0 &&
    appearanceValue(s, "Theme") === "Stock"
  )
    return stockAppearance;
  if (s.screen === "Game settings" && category.name === "Emulator") {
    const group = s.group === undefined ? undefined : category.rows[s.group];
    if (group?.kind === "group") return group.children;
    if (s.game === "Skybound")
      return [
        ...category.rows,
        {
          label: "Disc",
          kind: "choice",
          variant: "disc",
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
    s.screen === "Game settings" && s.tab === 2 && isBinding(row)
      ? (s.values[base + "Player"] ?? 0) + "/"
      : "";
  return (
    base + player + (s.group === undefined ? "" : s.group + "/") + row.label
  );
}
export function indexOfValue(s: State, row: Setting) {
  return s.values[key(s, row)] ?? row.defaultIndex ?? 0;
}
export function value(s: State, index: number) {
  const row = menuRows(s)[index];
  return row && "choices" in row ? indexOfValue(s, row) : 0;
}

function visibleSystem(s: State) {
  const row = s.screen === "Library" ? s.row : s.libraryRow;
  if (s.folder === undefined) return row;
  if (s.folder < systems.length) return s.folder;
  const game = (s.games ?? folders[s.folder].rows)[row];
  return game ? gameSystem(game.label) : s.system;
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
      return systems[visibleSystem(s)]?.artBook ?? "#303034";
    default:
      return "#303034";
  }
}
const wrap = (index: number, length: number) => (index + length) % length;
function stepSetting(row: Setting, next: number) {
  return row.kind === "choice" && row.clamp
    ? Math.max(0, Math.min(row.choices.length - 1, next))
    : wrap(next, row.choices.length);
}
function open(s: State, screen: Screen, row = 0): State {
  const libraryRow = s.screen === "Library" ? s.row : s.libraryRow;
  return {
    ...s,
    screen,
    libraryRow,
    row: screen === "Library" ? libraryRow : row,
    group: undefined,
    picker: undefined,
    actions: false,
    tab: 0,
    dialog: undefined,
    playing: false,
    notice: undefined,
  };
}
function apply(s: State, row: Row, index: number): State {
  if (!("choices" in row) || !row.choices[index]) return s;
  const values = { ...s.values, [key(s, row)]: index };
  if (isBinding(row) && index !== 0) {
    const occupied = menuRows(s).find(
      (other) =>
        isBinding(other) &&
        other.label !== row.label &&
        indexOfValue(s, other) === index,
    );
    if (occupied) values[key(s, occupied)] = indexOfValue(s, row);
  }
  const updated = { ...s, values, picker: undefined };
  if (isDisc(row))
    return {
      ...open(updated, "Pause menu"),
      notice: row.choices[index] + " inserted",
    };
  return updated;
}

function gameRow(rows: Row[], title: string | undefined) {
  return Math.max(
    0,
    rows.findIndex((row) => row.label === title),
  );
}
function activate(s: State, label: string): State {
  if (s.screen === "Library") {
    if (s.folder === undefined)
      return {
        ...s,
        folder: s.row,
        row: gameRow(folders[s.row].rows, s.gameCursors[s.row]),
      };
    return {
      ...open(s, "Pause menu"),
      system: gameSystem(label),
      game: label,
      playing: true,
      slot: 0,
    };
  }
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
function filterGames(s: State, games?: string[]): State {
  if (s.screen !== "Library" || s.folder === undefined) return s;
  const title = menuRows(s)[s.row]?.label ?? s.gameCursors[s.folder];
  const filtered = games && actions(...games);
  return {
    ...s,
    gameCursors: { ...s.gameCursors, [s.folder]: title },
    games: filtered,
    row: gameRow(filtered ?? folders[s.folder].rows, title),
    actions: false,
  };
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
      if (s.games) return filterGames(s);
      if (s.folder === undefined) return { ...s, notice: "At library root" };
      return {
        ...s,
        gameCursors: { ...s.gameCursors, [s.folder]: menuRows(s)[s.row].label },
        row: s.folder,
        folder: undefined,
      };
  }
}

// Reuse the same layout while resizing within a breakpoint.
const tallGrid = { columns: 2, rows: 3 };
const squareGrid = { columns: 3, rows: 3 };
export const defaultGrid = { columns: 3, rows: 2 };
const wideGrid = { columns: 4, rows: 2 };
export type SystemGridLayout = typeof defaultGrid;

export function systemGrid(width: number, height: number) {
  // Allow a third row and column within 15% of square. A fourth
  // column needs 90% of the width of an ideal 4×2 grid.
  if (width < 0.85 * height) return tallGrid;
  if (height >= 0.85 * width) return squareGrid;
  return width >= 1.8 * height ? wideGrid : defaultGrid;
}

export function systemPage(row: number, layout: SystemGridLayout) {
  const size = layout.rows * layout.columns;
  const page = Math.floor(row / size);
  return {
    size,
    page,
    start: page * size,
    count: Math.ceil(folders.length / size),
  };
}

export function move(
  state: State,
  action: Action,
  layout = defaultGrid,
): State {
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
    if ("games" in action) return filterGames(s, action.games);
    if ("tab" in action)
      return s.screen !== "Library" && pages[s.screen][action.tab]
        ? {
            ...s,
            tab: action.tab,
            group: undefined,
            picker: undefined,
            row: 0,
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
  if (s.picker !== undefined && row?.kind === "choice") {
    if (action === "select") return apply(s, row, s.picker);
    return ["up", "down", "left", "right"].includes(action)
      ? { ...s, picker: stepSetting(row, s.picker + delta) }
      : s;
  }
  if (action === "start" && s.screen === "Library")
    return open(s, "App settings");
  if (s.screen === "Library" && s.folder === undefined) {
    const { columns } = layout;
    if (action === "left" || action === "right")
      return { ...s, row: wrap(s.row + delta, rows.length) };
    if (action === "up" || action === "down")
      return { ...s, row: wrap(s.row + delta * columns, rows.length) };
    if (action === "prev" || action === "next") {
      const { page, size, count } = systemPage(s.row, layout);
      const start = wrap(page + delta, count) * size;
      // Keep the column even when the last page has just one row.
      const target = start + (s.row % size);
      return {
        ...s,
        row: target < rows.length ? target : start + (s.row % columns),
      };
    }
  }
  if (action === "prev" || action === "next") {
    const count = pages[s.screen].length;
    return count === 1 ? s : move(s, { tab: wrap(s.tab + delta, count) });
  }
  if (!row) return action === "select" ? back(s) : s;
  if (action === "up" || action === "down")
    return { ...s, row: wrap(s.row + delta, rows.length) };
  if (action === "actions" && s.screen === "Library" && s.folder !== undefined)
    return { ...s, actions: true };
  if (action === "clear") {
    if (isDisc(row)) return s;
    if (s.screen === "Library" && s.folder !== undefined)
      return activate(s, row.label);
    return "choices" in row
      ? apply(s, row, isBinding(row) ? 0 : (row.defaultIndex ?? 0))
      : s;
  }
  if (action !== "select" && action !== "left" && action !== "right") return s;
  if ("choices" in row) {
    const current = indexOfValue(s, row);
    if (action === "select" && row.kind !== "switch")
      return { ...s, picker: current };
    const next = stepSetting(row, current + delta);
    return isDisc(row) ? { ...s, picker: next } : apply(s, row, next);
  }
  if (action !== "select")
    return row.kind === "action" && row.slots
      ? move(s, { slot: s.slot + delta })
      : s;
  if (row.kind === "group") return { ...s, group: s.row, row: 0 };
  return activate(s, row.label);
}
