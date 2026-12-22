// Representative content, not an emulator or a second settings store.
export const screens = [
  "Pause menu",
  "Game settings",
  "App settings",
  "Library",
] as const;
export type Screen = (typeof screens)[number];
export type Row = { label: string; choices?: string[] };
type Category = { name: string; rows: Row[] };
const option = (label: string, ...choices: string[]): Row => ({
  label,
  choices,
});
const actions = (...labels: string[]) => labels.map((label) => ({ label }));
const onOff = ["On", "Off"];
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
    name: "PICO-8",
    artBook: "#813e40",
    rows: actions("Orbit Dash", "Lemon Loop", "Wild Skies"),
  },
];
const shortcuts = [
  "None",
  "Select + L1",
  "Select + R1",
  "Select + X",
  "Select + Y",
];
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
        option("Screen Scaling", "Aspect", "Integer"),
        option("Screen Effect", "None", "Scanlines"),
        option("Sound", ...onOff),
        option("Fast Forward", "2×", "4×", "8×", "Unlimited"),
      ],
    },
    {
      name: "Emulator",
      rows: [
        option("Region", "Automatic", "NTSC", "PAL"),
        option("Show Overscan", "Off", "On"),
        option("Color Correction", ...onOff),
      ],
    },
    {
      name: "Controls",
      rows: [
        option("Player", "1", "2"),
        ...["A", "B", "X", "Y"].map((key) =>
          option(
            "Button " + key,
            key,
            ...["A", "B", "X", "Y", "None"].filter((other) => other !== key),
          ),
        ),
      ],
    },
    {
      name: "Shortcuts",
      rows: [
        option("Open Menu", "L3 + R3", "Start + Select"),
        ...["Save State", "Load State", "Fast Forward", "Mute"].map((name) =>
          option(name, ...shortcuts),
        ),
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
      rows: [
        option("Theme", "Stock", "Art Book Next", "Modern"),
        option("UI Size", "100%", "110%", "120%", "90%"),
        option("Variant", "List", "Grid", "Carousel"),
        option("Color Scheme", "Default", "Dark", "Light"),
        option("Font Size", "Medium", "Large", "Small"),
      ],
    },
    {
      name: "Display",
      rows: [
        option("Aspect Ratio", "Automatic", "4:3", "16:9"),
        option("Transitions", "Automatic", "Slide", "Fade", "Instant"),
        option("Video Previews", ...onOff),
        option("Animations", ...onOff),
      ],
    },
    {
      name: "General",
      rows: [
        option("Language", "English", "Français", "Deutsch", "Español"),
        option("Navigation Sounds", ...onOff),
      ],
    },
  ],
  Library: systems,
};
export type Input =
  "up" | "down" | "left" | "right" | "prev" | "next" | "select" | "back";
export type Action =
  | Input
  | { screen: Screen }
  | { tab: number }
  | { row: number; delta?: number }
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
  slots: {},
};
export function key(s: State, row: number) {
  return [s.screen, s.tab, row].join("/");
}
export function value(s: State, row: number) {
  return s.values[key(s, row)] ?? 0;
}

function visibleSystem(s: State) {
  return s.screen === "Library" ? s.tab : s.previewSystem;
}

// Stock follows the studio accent. A theme without a usable tint gets graphite.
export function surfaceSeed(s: State): string | undefined {
  const appearance = { ...s, screen: "App settings" as const, tab: 0 };
  function setting(label: string) {
    const rows = pages["App settings"][0].rows;
    const row = rows.findIndex((item) => item.label === label);
    return rows[row].choices?.[value(appearance, row)];
  }
  switch (setting("Theme")) {
    case "Stock":
      return undefined;
    case "Modern":
      return setting("Color Scheme") === "Light" ? "#334ff0" : "#0afdca";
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
    previewSystem: visibleSystem(s),
    tab: screen === "Library" ? visibleSystem(s) : 0,
    dialog: undefined,
    playing: false,
    notice: undefined,
  };
}
export function move(state: State, action: Action): State {
  const s = { ...state, notice: undefined };
  if (action === "dismiss") return s;
  if (typeof action === "object" && "screen" in action)
    return open(s, action.screen);
  if (s.playing) return open(s, "Pause menu");
  if (s.dialog) {
    if (action === "back") return { ...s, dialog: undefined };
    if (action !== "select") return state;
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
  if (action === "back") {
    switch (s.screen) {
      case "Pause menu":
        return { ...s, playing: true };
      case "Game settings":
        return open(s, "Pause menu", 3);
      case "App settings":
        return open(s, "Library");
      case "Library":
        return { ...s, notice: "At library root" };
    }
  }
  const tabs = pages[s.screen];
  const rows = tabs[s.tab].rows;
  if (typeof action === "object") {
    if ("tab" in action) return { ...s, row: 0, tab: action.tab };
    return move(
      { ...s, row: action.row },
      action.delta === -1 ? "left" : action.delta === 1 ? "right" : "select",
    );
  }
  if (action === "up" || action === "down")
    return { ...s, row: wrap(s.row + (action === "up" ? -1 : 1), rows.length) };
  const { label, choices } = rows[s.row];
  if (
    action === "prev" ||
    action === "next" ||
    (!choices && action !== "select")
  ) {
    if (tabs.length === 1) return state;
    return {
      ...s,
      row: 0,
      tab: wrap(
        s.tab + (["left", "prev"].includes(action) ? -1 : 1),
        tabs.length,
      ),
    };
  }
  if (choices)
    return {
      ...s,
      values: {
        ...s.values,
        [key(s, s.row)]: wrap(
          value(s, s.row) + (action === "left" ? -1 : 1),
          choices.length,
        ),
      },
    };
  if (s.screen === "Library")
    return {
      ...open(s, "Pause menu"),
      system: s.tab,
      game: label,
      playing: true,
    };
  switch (label) {
    case "Resume":
      return { ...s, playing: true };
    case "Game Settings":
      return open(s, "Game settings");
    case "Save State":
      return {
        ...s,
        slots: { ...s.slots, [s.game]: true },
        notice: "State saved · Slot 1",
      };
    case "Load State":
      return s.slots[s.game]
        ? { ...s, playing: true, notice: "State loaded · Slot 1" }
        : { ...s, notice: "Slot 1 is empty" };
    case "Reset":
    case "Quit Game":
    case "Restore Defaults":
      return { ...s, dialog: label };
    default:
      return {
        ...s,
        notice:
          label === "Save for Game"
            ? "Saved for " + s.game
            : "Saved for " + systems[s.system].name,
      };
  }
}
