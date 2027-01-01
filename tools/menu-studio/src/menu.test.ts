import { test } from "node:test";
import assert from "node:assert/strict";
import {
  folders,
  gameSystem,
  menuRows,
  systemGrid,
  systemPage,
  menuScale,
  accent,
  initial,
  move,
  value,
  surfaceSeed,
  type Action,
  type State,
} from "./menu.ts";

function run(...actions: Action[]) {
  return actions.reduce<State>((state, action) => move(state, action), initial);
}

test("Stock follows the accent while Modern uses its scheme's primary color", () => {
  assert.equal(surfaceSeed(initial), undefined);
  const modern = run({ screen: "App settings" }, "left");
  assert.equal(surfaceSeed(modern), "#0afdca");
  const light = move(modern, { row: 3, delta: -1 });
  assert.equal(
    surfaceSeed(move(light, { screen: "Game settings" })),
    "#334ff0",
  );
});
test("Stock exposes the same accent as the studio without theme-specific rows", () => {
  const app = run({ screen: "App settings" }, { accent: 2 });
  assert.deepEqual(
    menuRows(app).map((row) => row.label),
    ["Theme", "UI Size", "Accent Color"],
  );
  assert.equal(accent(app), "Lilac");
  assert.equal(accent(move(app, { row: 2, delta: 1 })), "Pink");
});
test("A core toggle changes immediately; backing out of a picker keeps the original value", () => {
  const video = run({ screen: "Game settings" }, "next", "select", "select");
  assert.equal(value(video, 0), 1);
  const filter = move(move(move(video, { row: 2 }), "down"), "back");
  assert.equal(value(filter, 2), 0);
  assert.equal(move(filter, "back").group, undefined);
});
test("Reassigning a button swaps conflicts only for that player", () => {
  const controls = run(
    { screen: "Game settings" },
    { tab: 2 },
    { row: 1 },
    "down",
    "select",
  );
  assert.equal(value(controls, 1), 2);
  assert.equal(value(controls, 2), 1);
  assert.equal(value(move(controls, { row: 0, delta: 1 }), 1), 1);
  assert.equal(value(move(controls, "clear"), 1), 0);
});
test("Library navigation follows the grid and wraps between pages", () => {
  const root = run({ screen: "Library" });
  // Usable rectangles after the title, footer and margins.
  for (const [width, height, columns, size] of [
    [329, 513, 2, 6],
    [500, 499, 3, 9],
    [588, 492, 3, 6],
    [784, 482, 3, 6],
    [784, 359, 4, 8],
  ]) {
    const layout = systemGrid(width, height);
    const navigate = (...keys: Action[]) =>
      keys.reduce<State>((state, key) => move(state, key, layout), root);
    assert.equal(navigate("right", "down").row, columns + 1);
    assert.equal(navigate("left").row, folders.length - 1);
    assert.equal(navigate("up").row, folders.length - columns);
    assert.equal(navigate("left", "right").row, 0);
    const lastPage = navigate("next");
    assert.equal(lastPage.row, size);
    assert.equal(systemPage(lastPage.row, layout).page, 1);
    assert.equal(navigate("next", "prev").row, 0);
    assert.equal(navigate("prev", "next").row, 0);
  }
});

test("Resizing around the selection keeps paging and navigation in sync", () => {
  const root = run({ screen: "Library" });
  const wide = systemGrid(1766, 810);
  const square = systemGrid(500, 499);
  const selected = move(root, "next", wide);
  assert.equal(selected.row, 8);
  assert.equal(systemPage(selected.row, square).page, 0);
  const last = move(selected, "next", square);
  assert.equal(last.row, 11);
  assert.equal(move(last, "up", square).row, 8);
  assert.equal(move(last, "up", wide).row, 7);
  assert.equal(move(move(last, "select"), "back", wide).row, 11);
});

test("Paging to the short widescreen page preserves the column", () => {
  const layout = systemGrid(784, 359);
  const root = run({ screen: "Library" });
  const lower = move(move(root, "down", layout), "right", layout);
  const next = move(lower, "next", layout);
  assert.equal(next.row, 9);
  assert.equal(move(move(next, "select"), "back").row, next.row);
});

test("Library keeps systems grouped by maker and remembers each game cursor", () => {
  const root = run({ screen: "Library" });
  assert.deepEqual(
    menuRows(root).map((row) => row.label),
    [
      "Nintendo Game Boy",
      "Nintendo Game Boy Advance",
      "Nintendo GameCube",
      "Nintendo 64",
      "Nintendo Entertainment System",
      "Super Nintendo Entertainment System",
      "PICO-8 Fantasy Console",
      "Sega Dreamcast",
      "Sega Genesis",
      "Sega Saturn",
      "Sony PlayStation",
      "All Games",
    ],
  );
  for (const input of [
    "actions",
    "clear",
    "right",
    "next",
    { tab: 1 },
  ] as const) {
    const next = move(root, input);
    assert.equal(next.folder, undefined);
    assert.equal(next.tab, 0);
    assert.ok(!next.actions && !next.playing);
  }
  const games = move(move(root, "right"), "select");
  assert.equal(menuRows(games)[0].label, "Ember Coast");
  const selected = move(games, "down");
  assert.equal(move(move(selected, "start"), "back").row, 1);
  const back = move(selected, "back");
  assert.equal(back.row, 1);
  assert.equal(back.folder, undefined);
  const other = move(back, { row: 0 });
  assert.equal(other.row, 0);
  assert.equal(move(move(other, "back"), { row: 1 }).row, 1);
});
test("All Games launches with the right system and returns to the same list", () => {
  const all = run({ screen: "Library" }, "left", "select");
  const index = menuRows(all).findIndex((row) => row.label === "Skybound");
  const game = move(all, { row: index });
  assert.ok(game.playing);
  assert.equal(folders[game.system].name, "Sony PlayStation");
  const inputs: Action[] = ["back", "up", "select", "select"];
  const quit = inputs.reduce<State>(
    (state, action) => move(state, action),
    game,
  );
  assert.equal(quit.folder, all.folder);
  assert.equal(quit.row, index);
  assert.equal(move(quit, "back").row, folders.length - 1);
  const emulator = move(move(game, { screen: "Game settings" }), "next");
  assert.ok(menuRows(emulator).some((row) => row.label === "Disc"));
});
test("An empty search can be cleared without launching a game", () => {
  const games = run({ screen: "Library" }, "select", "down");
  assert.equal(games.folder, 0);
  const empty = move(games, { games: [] });
  assert.equal(menuRows(empty).length, 0);
  assert.deepEqual(move(empty, { choose: 0 }), empty);
  assert.equal(value(empty, 0), 0);
  const cleared = move(empty, "back");
  assert.equal(menuRows(cleared)[cleared.row].label, "Pocket Race");
});
test("Back clears the filter before leaving a system and restores the game", () => {
  const games = run({ screen: "Library" }, "select", "down");
  const filtered = move(games, { games: ["Mint Quest"] });
  const settings = move(filtered, "start");
  const restored = move(settings, "back");
  assert.deepEqual(menuRows(restored), menuRows(filtered));
  const cleared = move(restored, "back");
  assert.equal(menuRows(cleared)[cleared.row].label, "Mint Quest");
  assert.equal(move(cleared, "back").folder, undefined);
});
test("Game lists start alphabetically and sorting tracks the highlighted title", () => {
  const games = run({ screen: "Library" }, "select");
  assert.deepEqual(
    menuRows(games).map((row) => row.label),
    ["Mint Quest", "Pocket Race", "Tiny Peak"],
  );
  const sorted = move(games, {
    games: ["Tiny Peak", "Pocket Race", "Mint Quest"],
  });
  assert.equal(sorted.row, 2);
  const restored = move(move(sorted, "down"), "back");
  assert.equal(menuRows(restored)[restored.row].label, "Tiny Peak");
});
test("Ignore invalid studio slider and swatch values", () => {
  assert.deepEqual(run({ scale: 99 }, { accent: -1 }), initial);
});
test("UI Size is a bounded percentage choice with the same picker as other settings", () => {
  const max = run(
    { screen: "App settings" },
    { scale: 120 },
    { row: 1, delta: 1 },
  );
  assert.equal(menuScale(max), 120);
  assert.equal(
    menuScale(move(move(move(max, "select"), "down"), "select")),
    120,
  );
  const min = move(move(max, "select"), { choose: 0 });
  assert.equal(menuScale(move(min, "left")), 85);
  assert.equal(menuScale(move(min, "clear")), 100);
});
test("Disc navigation previews a choice and inserts only on confirmation", () => {
  const game = run(
    { screen: "Library" },
    { row: gameSystem("Skybound") },
    "down",
    "select",
    "back",
    { row: 3 },
    "next",
  );
  const disc = menuRows(game).findIndex((r) => r.label === "Disc");
  assert.notEqual(disc, -1);
  const preview = move(game, { row: disc, delta: 1 });
  assert.equal(value(move(preview, "back"), disc), 0);
  assert.equal(move(preview, "select").notice, "Disc 2 inserted");
});
test("Art Book uses the browsing system, not the highlighted game", () => {
  const library = run(
    { screen: "App settings" },
    "right",
    { screen: "Library" },
    "select",
  );
  const settings = move(library, { screen: "App settings" });
  assert.equal(surfaceSeed(settings), "#9bc008");
  assert.equal(surfaceSeed(move(library, "down")), surfaceSeed(settings));
  assert.equal(move(settings, "back").folder, library.folder);
  assert.equal(surfaceSeed(move(move(library, "back"), "right")), "#303034");
  const launched = move(library, "select");
  assert.equal(
    surfaceSeed(move(launched, { screen: "Game settings" })),
    surfaceSeed(library),
  );
});
test("studio screen shortcuts carry the preview palette without launching a game", () => {
  const library = run(
    { screen: "App settings" },
    "right",
    { screen: "Library" },
    { row: gameSystem("Orbit Dash") },
  );
  const game = move(library, { screen: "Game settings" });
  assert.equal(surfaceSeed(game), "#813e40");
  const pause = move(library, { screen: "Pause menu" });
  assert.equal(surfaceSeed(move(pause, { row: 3 })), surfaceSeed(library));
  assert.equal(move(game, { screen: "Library" }).folder, library.folder);
});
test("shoulders wrap categories and picking a tab resets the row, not values", () => {
  const state = run({ screen: "Game settings" }, "right", "down", "prev");
  assert.equal(state.tab, 4);
  assert.equal(state.row, 0);
  assert.equal(value(move(state, "next"), 0), 1);
});
test("pause settings return to the invoking row", () => {
  const state = run("down", "down", "down", "select", "next", "back");
  assert.equal(state.screen, "Pause menu");
  assert.equal(state.row, 3);
});
test("cancel leaves the game selected; confirming quit opens its system", () => {
  const state = run(
    { screen: "Library" },
    "right",
    "select",
    "down",
    "select",
    "back",
    "up",
    "select",
  );
  assert.equal(state.dialog, "Quit Game");
  assert.equal(move(state, "back").screen, "Pause menu");
  const library = move(state, "select");
  assert.equal(library.screen, "Library");
  assert.equal(library.folder, 1);
  assert.equal(menuRows(library)[library.row].label, "Night Rally");
});
test("simulated save slots belong to individual games", () => {
  const saved = run({ row: 1 }, { row: 2 });
  assert.ok(saved.playing);
  assert.equal(
    run({ row: 1 }, { screen: "Library" }, { row: 1 }, "select", "back", {
      row: 2,
    }).notice,
    "Slot 0 is empty",
  );
});
test("restoring game defaults leaves app choices alone", () => {
  const state = run(
    { screen: "App settings" },
    "left",
    { screen: "Game settings" },
    "right",
    "prev",
    { row: 2 },
    "select",
  );
  assert.equal(value(move(state, "next"), 0), 0);
  assert.equal(value(move(state, { screen: "App settings" }), 0), 2);
});
