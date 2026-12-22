import assert from "node:assert/strict";
import { test } from "node:test";
import { firstScene, step, type SceneAction } from "./scene.ts";

function run(...actions: SceneAction[]) {
  return actions.reduce(
    (scene, action) => step(scene, action, "Iris"),
    firstScene,
  );
}

test("launch keeps the library until closed and ignores input until fully open", () => {
  const library = run({ screen: "Library" }, "down");
  const closing = step(library, "select", "Iris");
  assert.equal(closing.state, library.state);
  assert.equal(closing.effect, "Iris");
  assert.equal(step(closing, "back", "Iris"), closing);
  const opening = step(closing, "advance", "Iris");
  assert.equal(opening.state.game, "Star Circuit");
  assert.equal(opening.state.playing, true);
  assert.equal(step(opening, "select", "Iris"), opening);
  const ready = step(opening, "advance", "Iris");
  assert.equal(ready.effect, undefined);
  assert.equal(step(ready, "back", "Iris").state.playing, false);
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
