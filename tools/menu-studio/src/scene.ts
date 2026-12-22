import { initial, menuRows, move, type Action, type State } from "./menu.ts";

export const transitions = ["Iris", "Shutter", "Fade", "Instant"] as const;
export type Transition = (typeof transitions)[number];
export type Scene = { state: State; effect?: Transition; pending?: State };
export const firstScene: Scene = { state: initial };
export type SceneAction = Action | "try" | "advance";

function demo(state: State): State {
  if (state.playing) return move(state, { screen: "Library" });
  if (state.screen === "Library" && menuRows(state)[state.row])
    return move({ ...state, actions: false }, "select");
  return { ...move(state, { screen: "Pause menu" }), playing: true };
}

// Keep one scene mounted. Commit the destination only when the aperture is shut.
export function step(
  scene: Scene,
  action: SceneAction,
  transition: Transition,
): Scene {
  const { state, pending, effect } = scene;
  if (action === "advance")
    return pending ? { state: pending, effect } : { state };
  if (effect) return scene;
  const next = action === "try" ? demo(state) : move(state, action);
  const launch = state.screen === "Library" && next.playing;
  const quit = state.dialog === "Quit Game" && action === "select";
  if (action === "try" || launch || quit)
    return { state, pending: next, effect: transition };
  return { state: next };
}
