import { useEffect, useReducer, useState, type CSSProperties } from "react";
import { createRoot } from "react-dom/client";
import {
  ArrowLeftRight,
  ArrowUpDown,
  Check,
  Gamepad2,
  Keyboard,
  LibraryBig,
  Maximize,
  Minimize,
  Pause,
  Play,
  RotateCcw,
  Settings,
  SlidersHorizontal,
  X,
} from "lucide-react";
import { Dialog } from "radix-ui";
import { Button } from "./ui/button";
import { Slider } from "./ui/slider";
import { menuScale, accent, colors, screens, defaultGrid } from "./menu.ts";
import { Portal } from "./Portal";
import {
  firstScene,
  audioScene,
  gamesScene,
  step,
  transitions,
  type Scene,
  type SceneAction,
  type Transition,
} from "./scene.ts";
import { Preview } from "./Preview";
import { ToastMenu, type ToastSample } from "./toasts";
import "@fontsource-variable/geist";
import "@fontsource-variable/inter";
import "@fontsource-variable/outfit";
import "@fontsource-variable/nunito";
import "@fontsource/jersey-10";
import "./studio.css";
import "./preview.css";
import "./toasts.css";

const tabs = [Pause, Gamepad2, Settings, LibraryBig];
const designs = [
  ["Clean", "Minimal, translucent"],
  ["Retro", "Pixel type, hard edges"],
  ["Friendly", "Soft shapes, bold type"],
];
const ratios = { "4:3": 4 / 3, "16:9": 16 / 9, "1:1": 1 };
const preview = new URLSearchParams(location.search).get("preview");
const opening =
  preview === "library"
    ? step(firstScene, { screen: "Library" }, "Instant")
    : preview === "games"
      ? gamesScene()
      : preview === "audio"
        ? audioScene()
        : firstScene;
const defaults = {
  design: 0,
  transition: "Reveal" as Transition,
  ratio:
    preview === "games" || preview === "audio" ? ratios["16:9"] : ratios["4:3"],
};
const controls = [
  ["Navigate", "↑ ↓ ← →", "D-pad"],
  ["Adjust value", "← →", "D-pad"],
  ["Switch category / page", "Q / E", "L / R"],
  ["Select", "Enter", "A"],
  ["Back", "Esc", "B"],
  ["Reset / clear / start fresh", "X", "X"],
  ["Game actions", "Y", "Y"],
  ["Library settings", "S", "Start"],
];
function Help({ onChange }: { onChange: (open: boolean) => void }) {
  return (
    <Dialog.Root onOpenChange={onChange}>
      <Dialog.Trigger asChild>
        <Button variant="ghost" className="controls">
          <Keyboard /> Controls
        </Button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-20 bg-slate-950/40" />
        <Dialog.Content className="help">
          <Dialog.Title className="text-xl font-bold">
            Preview controls
          </Dialog.Title>
          <Dialog.Close asChild>
            <Button
              variant="ghost"
              size="icon"
              aria-label="Close"
              className="absolute right-4 top-4"
            >
              <X />
            </Button>
          </Dialog.Close>
          <Dialog.Description className="my-4 text-sm text-slate-600">
            Click any menu item, use the keyboard, or press a button on a
            standard gamepad to connect it.
          </Dialog.Description>
          <table className="w-full text-sm">
            <thead>
              <tr>
                <th>Action</th>
                <th>Keyboard</th>
                <th>Gamepad</th>
              </tr>
            </thead>
            <tbody>
              {controls.map(([action, ...rest]) => (
                <tr key={action}>
                  <td>{action}</td>
                  {rest.map((v, i) => (
                    <td key={i}>{v}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
          <p className="mt-5 text-sm text-slate-600">
            This is a visual prototype. Games, saves and settings are simulated.
            Reload to reset the session.
          </p>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
function App() {
  const [prefs, set] = useState(defaults);
  const [layout, setLayout] = useState(defaultGrid);
  const [{ state, pending, effect }, send] = useReducer(
    (scene: Scene, action: SceneAction) =>
      step(scene, action, prefs.transition, layout),
    opening,
  );
  const [help, setHelp] = useState(false);
  const [toastOpen, setToastOpen] = useState(false);
  const [sample, setSample] = useState<ToastSample | null>(null);
  const [expanded, expand] = useState(false);
  const { design, ratio } = prefs;
  const grid = state.screen === "Library" && state.folder === undefined;
  const scale = menuScale(state);
  const color = accent(state);
  const update = (changes: Partial<typeof prefs>) =>
    set((old) => ({ ...old, ...changes }));
  useEffect(() => {
    if (!expanded) return;
    function exit(e: KeyboardEvent) {
      if (e.key === "Escape") {
        e.preventDefault();
        expand(false);
      }
    }
    window.addEventListener("keydown", exit, true);
    return () => window.removeEventListener("keydown", exit, true);
  }, [expanded]);
  const style = {
    "--accent-color": colors[color],
    "--ratio": ratio,
    "--scale": scale / 100,
  } as CSSProperties;
  return (
    <div className={expanded ? "expanded" : ""} style={style}>
      <header>
        <div className="wrap flex items-center justify-between">
          <div className="flex items-center">
            <img
              className="brand"
              width="34"
              height="32"
              src="/mark.svg"
              alt=""
            />
            <strong>Retroflux</strong>
            <span className="studio">Menu Studio</span>
          </div>
          <div className="flex gap-2 items-center">
            <ToastMenu
              onChange={setToastOpen}
              onSelect={(next) => {
                send("dismiss");
                setSample(next);
              }}
            />
            <Help onChange={setHelp} />
            <Button
              variant="outline"
              className="expand"
              aria-label="Expand"
              onClick={() => expand(true)}
            >
              <Maximize />
              <span>Expand</span>
            </Button>
          </div>
        </div>
      </header>
      <main className="wrap">
        <section className="stage">
          <nav
            inert={!!effect}
            className="screen-tabs"
            aria-label="Preview screen"
          >
            {screens.map((screen, i) => {
              const Icon = tabs[i];
              return (
                <button
                  key={screen}
                  aria-pressed={state.screen === screen}
                  onClick={() => send({ screen })}
                >
                  <Icon />
                  {screen}
                </button>
              );
            })}
          </nav>
          <div className="canvas">
            {expanded && (
              <Button
                variant="ghost"
                size="icon"
                className="exit"
                aria-label="Exit expanded view"
                onClick={() => expand(false)}
              >
                <Minimize />
              </Button>
            )}
            <div className={"display " + designs[design][0].toLowerCase()}>
              <Portal effect={effect} pending={!!pending} send={send}>
                <Preview
                  layout={layout}
                  onLayout={setLayout}
                  state={state}
                  send={send}
                  disabled={help || toastOpen}
                  sample={sample}
                  dismissSample={() => setSample(null)}
                />
              </Portal>
            </div>
          </div>
          <div className="hints">
            <span>
              <kbd>
                <ArrowUpDown />
              </kbd>
              {grid && (
                <kbd>
                  <ArrowLeftRight />
                </kbd>
              )}
              Navigate
            </span>
            {!grid && (
              <span>
                <kbd>
                  <ArrowLeftRight />
                </kbd>{" "}
                Adjust
              </span>
            )}
            <span>
              <kbd>Q</kbd>
              <kbd>E</kbd> {grid ? "Pages" : "Tabs"}
            </span>
            <span>
              <kbd>Enter</kbd> Select
            </span>
            <span>
              <kbd>Esc</kbd> Back
            </span>
          </div>
        </section>
        <aside inert={!!effect}>
          <div className="panel-title">
            <SlidersHorizontal /> Customize{" "}
            <Button
              variant="ghost"
              size="sm"
              title="Reset design"
              onClick={() => {
                set(defaults);
                send({ accent: 0 });
                send({ scale: 100 });
              }}
            >
              <RotateCcw />
              Reset
            </Button>
          </div>
          <fieldset>
            <legend>Menu style</legend>
            {designs.map(([name, desc], i) => (
              <button
                className="design"
                key={name}
                aria-pressed={i === design}
                onClick={() => update({ design: i })}
              >
                <div
                  className={"sample " + name.toLowerCase()}
                  aria-hidden="true"
                >
                  <i />
                  <i />
                  <i />
                </div>
                <span>
                  {name}
                  <small>{desc}</small>
                </span>
                <i className="radio" />
              </button>
            ))}
          </fieldset>
          <fieldset>
            <legend>Accent color</legend>
            <div className="swatches">
              {(Object.keys(colors) as (keyof typeof colors)[]).map((c) => (
                <button
                  style={{ background: colors[c] }}
                  title={c}
                  aria-label={c}
                  aria-pressed={color === c}
                  key={c}
                  onClick={() =>
                    send({ accent: Object.keys(colors).indexOf(c) })
                  }
                >
                  {color === c && <Check />}
                </button>
              ))}
            </div>
          </fieldset>
          <fieldset className="transition-control">
            <legend>
              Game transition{" "}
              <button className="try" onClick={() => send("try")}>
                <Play />
                {state.playing ? "Try quit" : "Try launch"}
              </button>
            </legend>
            <div className="segments">
              {transitions.map((transition) => (
                <button
                  key={transition}
                  aria-pressed={prefs.transition === transition}
                  onClick={() => update({ transition })}
                >
                  {transition}
                </button>
              ))}
            </div>
          </fieldset>
          <fieldset>
            <legend>
              Aspect ratio <output>{ratio.toFixed(2)}:1</output>
            </legend>
            <div className="segments ratios">
              {Object.entries(ratios).map(([label, r]) => (
                <button
                  key={r}
                  aria-pressed={ratio === r}
                  onClick={() => update({ ratio: r })}
                >
                  <i style={{ aspectRatio: r }} />
                  {label}
                </button>
              ))}
            </div>
            <Slider
              label="Preview aspect ratio"
              min={0.5}
              max={3}
              step={0.01}
              value={[ratio]}
              onValueChange={([ratio]) => update({ ratio })}
            />
          </fieldset>
          <div className="scale-control">
            <div className="flex justify-between mb-4">
              Menu scale <output>{scale}%</output>
            </div>
            <Slider
              label="Menu scale"
              min={85}
              max={120}
              step={5}
              value={[scale]}
              onValueChange={([scale]) => send({ scale })}
            />
          </div>
        </aside>
      </main>
    </div>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
