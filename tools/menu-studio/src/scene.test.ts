import assert from "node:assert/strict";
import { test } from "node:test";
import { gameSystem, menuRows, move, systemGrid, value } from "./menu.ts";
import { stats } from "./catalog.ts";
import {
  audioScene,
  gamesScene,
  firstScene,
  step,
  type SceneAction,
} from "./scene.ts";

function run(...actions: SceneAction[]) {
  return actions.reduce(
    (scene, action) => step(scene, action, "Iris"),
    firstScene,
  );
}

test("Audio preview opens on the long help and keeps channel adjustments independent", () => {
  const { state } = audioScene();
  const rows = menuRows(state);
  assert.equal(rows[state.row].label, "Owl Resampler Quality");
  assert.ok(rows[state.row].help?.includes("44100 Hz"));
  const channel = move(state, "down");
  const changed = move(channel, "left");
  assert.equal(value(changed, channel.row), value(channel, channel.row) - 1);
  assert.equal(
    value(changed, channel.row + 1),
    value(channel, channel.row + 1),
  );
  const parent = move(changed, "back");
  assert.equal(menuRows(parent)[parent.row].label, "Audio");
});

test("Widescreen paging launches the selected system and returns to its tile", () => {
  const wide = systemGrid(784, 359);
  const root = run({ screen: "Library" });
  const second = step(root, "next", "Reveal", wide);
  assert.equal(menuRows(second.state)[second.state.row].label, "Sega Genesis");
  const games = step(second, "select", "Reveal", wide);
  const launch = step(games, "select", "Reveal", wide);
  assert.equal(launch.pending?.game, "Crater Run");
  assert.ok(launch.pending?.playing);
  const quit = (
    ["advance", "back", "up", "select", "select", "advance", "back"] as const
  ).reduce((scene, key) => step(scene, key, "Reveal", wide), launch);
  assert.equal(quit.state.screen, "Library");
  assert.equal(quit.state.folder, undefined);
  assert.equal(quit.state.row, second.state.row);
});

test("All Games includes titles without metadata, with and without artwork", () => {
  const { state } = gamesScene();
  const parent = move(state, "back");
  assert.equal(menuRows(parent)[parent.row].label, "All Games");
  const rows = menuRows(state);
  const bare = rows.filter(({ label }) => !stats(label).metadata);
  assert.deepEqual(
    bare.map(({ label }) => [
      label,
      stats(label).tile !== undefined,
      stats(label).plays > 0,
    ]),
    [
      ["Copper Knight", false, false],
      ["Coral Reef", false, true],
      ["Crater Run", false, true],
      ["Jet Bay", false, true],
      ["Moon Garden", true, false],
      ["Ocean Circuit", false, false],
      ["Pixel Patrol", false, false],
      ["Prism Arena", false, true],
      ["Skybound", false, true],
      ["Snow Rush", false, true],
      ["Solar Drift", false, true],
      ["Space Orchard", false, false],
      ["Turnip Cup", false, true],
      ["Volt Runner", false, false],
    ],
  );
});

test("Reordering the preview keeps the game and its metadata, even without art", () => {
  const { state } = gamesScene();
  const selected = move(state, {
    focus: menuRows(state).findIndex((row) => row.label === "Lemon Loop"),
  });
  const filtered = move(selected, { games: ["Lemon Loop", "Harbor Lights"] });
  const title = menuRows(filtered)[filtered.row].label;
  assert.equal(title, "Lemon Loop");
  assert.equal(stats(title).metadata?.genre, "Puzzle");
  assert.equal(stats(title).tile, undefined);
  const next = move(filtered, "down");
  assert.notEqual(stats(menuRows(next)[next.row].label).tile, undefined);
});

test("Opening a system skips the launch effect; Try launch still demos a game", () => {
  const root = run({ screen: "Library" });
  assert.equal(step(root, "select", "Iris").effect, undefined);
  assert.ok(step(root, "try", "Iris").pending?.playing);
});

test("launch keeps the library until closed and ignores input until fully open", () => {
  const library = run(
    { screen: "Library" },
    { row: gameSystem("Harbor Lights") },
    "down",
  );
  const closing = step(library, "select", "Iris");
  assert.equal(closing.state, library.state);
  assert.equal(closing.effect, "Iris");
  assert.equal(step(closing, "back", "Iris"), closing);
  const opening = step(closing, "advance", "Iris");
  assert.equal(opening.state.game, "Harbor Lights");
  assert.equal(opening.state.playing, true);
  assert.equal(step(opening, "select", "Iris"), opening);
  const ready = step(opening, "advance", "Iris");
  assert.equal(ready.effect, undefined);
  assert.equal(step(ready, "back", "Iris").state.playing, false);
});

test("Reveal opens over the library and finishes in a single pass", () => {
  const library = run(
    { screen: "Library" },
    { row: gameSystem("Harbor Lights") },
    "down",
  );
  const launch = step(library, "select", "Reveal");
  assert.equal(launch.state, library.state);
  assert.equal(launch.pending?.playing, true);
  assert.equal(step(launch, "back", "Reveal"), launch);
  const ready = step(launch, "advance", "Reveal");
  assert.equal(ready.state.game, "Harbor Lights");
  assert.equal(ready.state.playing, true);
  assert.equal(ready.effect, undefined);
});

test("Reveal uncovers the destination library while the game contracts", () => {
  const quit = step(run("up", "select"), "select", "Reveal");
  assert.equal(quit.state.screen, "Library");
  assert.equal(quit.pending, undefined);
  assert.equal(quit.effect, "Reveal");
  const ready = step(quit, "advance", "Reveal");
  assert.equal(ready.effect, undefined);
  assert.equal(ready.state, quit.state);
});

test("only confirmed quit transitions back to the library", () => {
  const confirm = run("up", "select");
  assert.equal(confirm.effect, undefined);
  assert.equal(step(confirm, "back", "Fade").effect, undefined);
  const quit = step(confirm, "select", "Shutter");
  assert.equal(quit.effect, "Shutter");
  assert.equal(quit.pending?.screen, "Library");
});

test("pause, resume, reset, load and studio screen shortcuts bypass the portal", () => {
  for (const actions of [
    ["select"],
    ["select", "back"],
    ["up", "up", "select", "select"],
    ["down", "select", "down", "select"],
    [{ screen: "Library" }, { screen: "Pause menu" }],
  ] satisfies SceneAction[][]) {
    assert.equal(run(...actions).effect, undefined);
  }
});

test("Try launch and Try quit can be repeated without a gamepad", () => {
  const demo = run("try", "advance", "advance");
  assert.equal(demo.state.playing, true);
  const exiting = step(demo, "try", "Fade");
  assert.equal(exiting.effect, "Fade");
  assert.equal(exiting.pending?.screen, "Library");
});
