import { test } from "node:test";
import assert from "node:assert/strict";
import { initial, move, value, surfaceSeed, type Action } from "./menu.ts";

function run(...actions: Action[]) {
  return actions.reduce(move, initial);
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
test("Art Book uses the browsing system, not the highlighted game", () => {
  const library = run(
    { screen: "App settings" },
    "right",
    { screen: "Library" },
    "next",
  );
  const settings = move(library, { screen: "App settings" });
  assert.equal(surfaceSeed(settings), "#9bc008");
  assert.equal(surfaceSeed(move(library, "down")), surfaceSeed(settings));
  assert.equal(move(settings, "back").tab, library.tab);
  assert.equal(surfaceSeed(move(library, "next")), "#303034");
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
    "prev",
  );
  const game = move(library, { screen: "Game settings" });
  assert.equal(surfaceSeed(game), "#813e40");
  const pause = move(library, { screen: "Pause menu" });
  assert.equal(surfaceSeed(move(pause, { row: 3 })), surfaceSeed(library));
  assert.equal(move(game, { screen: "Library" }).tab, library.tab);
});
test("shoulders wrap categories and picking a tab resets the row, not values", () => {
  const state = run({ screen: "Game settings" }, "down", "right", "prev");
  assert.equal(state.tab, 4);
  assert.equal(state.row, 0);
  assert.equal(value(move(state, "next"), 1), 1);
});
test("pause settings return to the invoking row", () => {
  const state = run("down", "down", "down", "select", "next", "back");
  assert.equal(state.screen, "Pause menu");
  assert.equal(state.row, 3);
});
test("cancel leaves the game selected; confirming quit opens its system", () => {
  const state = run(
    { screen: "Library" },
    "next",
    "select",
    "back",
    "up",
    "select",
  );
  assert.equal(state.dialog, "Quit Game");
  assert.equal(move(state, "back").screen, "Pause menu");
  const library = move(state, "select");
  assert.equal(library.screen, "Library");
  assert.equal(library.tab, 1);
});
test("simulated save slots belong to individual games", () => {
  const saved = run({ row: 1 }, { row: 2 });
  assert.ok(saved.playing);
  assert.equal(
    run({ row: 1 }, { screen: "Library" }, { row: 1 }, "back", { row: 2 })
      .notice,
    "Slot 1 is empty",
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
