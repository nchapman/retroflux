import {
  initial,
  menuRows,
  move,
  type Action,
  type SystemGridLayout,
  type State,
} from "./menu.ts";

export const transitions = [
  "Iris",
  "Reveal",
  "Shutter",
  "Fade",
  "Instant",
] as const;
export type Transition = (typeof transitions)[number];
export type Scene = { state: State; effect?: Transition; pending?: State };
export const firstScene: Scene = { state: initial };
// Direct comparison with the handheld settings screen, using normal navigation.
export function audioScene(): Scene {
  const path: Action[] = [
    { screen: "Game settings" },
    "next",
    "down",
    "select",
    "down",
    "down",
  ];
  return {
    state: path.reduce<State>((state, action) => move(state, action), initial),
  };
}
export function gamesScene(): Scene {
  const path: Action[] = [{ screen: "Library" }, "left", "select"];
  return {
    state: path.reduce<State>((state, action) => move(state, action), initial),
  };
}
export type SceneAction = Action | "try" | "advance";

function demo(state: State): State {
  if (state.playing) return move(state, { screen: "Library" });
  if (state.screen === "Library" && menuRows(state)[state.row]) {
    const games = state.folder === undefined ? move(state, "select") : state;
    return move({ ...games, actions: false }, "select");
  }
  return { ...move(state, { screen: "Pause menu" }), playing: true };
}

// Keep one menu mounted. Only transitions through black need a midpoint swap.
export function step(
  scene: Scene,
  action: SceneAction,
  transition: Transition,
  layout?: SystemGridLayout,
): Scene {
  const { state, pending, effect } = scene;
  if (action === "advance") {
    if (effect === "Reveal") return { state: pending ?? state };
    return pending ? { state: pending, effect } : { state };
  }
  if (effect) return scene;
  const next = action === "try" ? demo(state) : move(state, action, layout);
  const launch = state.screen === "Library" && next.playing;
  const quit = state.dialog === "Quit Game" && action === "select";
  if (action === "try" || launch || quit) {
    // On exit, the destination must already be underneath the shrinking frame.
    if (transition === "Reveal" && !next.playing)
      return { state: next, effect: transition };
    return { state, pending: next, effect: transition };
  }
  return { state: next };
}
