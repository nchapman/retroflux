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
  RotateCcw,
  Settings,
  SlidersHorizontal,
  X,
} from "lucide-react";
import { Dialog } from "radix-ui";
import { Button } from "./ui/button";
import { Slider } from "./ui/slider";
import { initial, move, screens } from "./menu.ts";
import { Preview } from "./Preview";
import "@fontsource-variable/geist";
import "@fontsource-variable/inter";
import "@fontsource-variable/outfit";
import "@fontsource-variable/nunito";
import "@fontsource/jersey-10";
import "./studio.css";
import "./preview.css";

const tabs = [Pause, Gamepad2, Settings, LibraryBig];
const designs = [
  ["Clean", "Minimal, translucent"],
  ["Retro", "Pixel type, hard edges"],
  ["Friendly", "Soft shapes, bold type"],
];
const colors = {
  Mint: "#69eed1",
  Sky: "#7dc9ff",
  Lilac: "#c0a3ff",
  Pink: "#ff98c5",
  Coral: "#ff967e",
  Gold: "#ffd568",
};
const ratios = ["4:3", "16:9", "1:1"];
const defaults = {
  design: 0,
  color: "Mint" as keyof typeof colors,
  ratio: "4:3",
  scale: 100,
};
const controls = [
  ["Navigate", "↑ ↓", "D-pad"],
  ["Adjust value", "← →", "D-pad"],
  ["Switch category", "Q / E", "L / R"],
  ["Select", "Enter", "A"],
  ["Back", "Esc", "B"],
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
                  {rest.map((v) => (
                    <td key={v}>{v}</td>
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
  const [state, send] = useReducer(move, initial);
  const [prefs, set] = useState(defaults);
  const [help, setHelp] = useState(false);
  const [expanded, expand] = useState(false);
  const { design, color, ratio, scale } = prefs;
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
  const factor = ratio === "16:9" ? 16 / 9 : ratio === "1:1" ? 1 : 4 / 3;
  const style = {
    "--accent-color": colors[color],
    "--ratio": factor,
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
          <nav className="screen-tabs" aria-label="Preview screen">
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
            <div
              className={"display " + designs[design][0].toLowerCase()}
              data-ratio={ratio}
            >
              <Preview state={state} send={send} disabled={help} />
            </div>
          </div>
          <div className="hints">
            <span>
              <kbd>
                <ArrowUpDown />
              </kbd>{" "}
              Navigate
            </span>
            <span>
              <kbd>
                <ArrowLeftRight />
              </kbd>{" "}
              Adjust
            </span>
            <span>
              <kbd>Q</kbd>
              <kbd>E</kbd> Tabs
            </span>
            <span>
              <kbd>Enter</kbd> Select
            </span>
            <span>
              <kbd>Esc</kbd> Back
            </span>
          </div>
        </section>
        <aside>
          <div className="panel-title">
            <SlidersHorizontal /> Customize{" "}
            <Button
              variant="ghost"
              size="sm"
              title="Reset design"
              onClick={() => set(defaults)}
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
                  onClick={() => update({ color: c })}
                >
                  {color === c && <Check />}
                </button>
              ))}
            </div>
          </fieldset>
          <fieldset>
            <legend>Aspect ratio</legend>
            <div className="ratios">
              {ratios.map((r) => (
                <button
                  key={r}
                  aria-pressed={ratio === r}
                  onClick={() => update({ ratio: r })}
                >
                  <i style={{ aspectRatio: r.replace(":", "/") }} />
                  {r}
                </button>
              ))}
            </div>
          </fieldset>
          <div className="scale-control">
            <div className="flex justify-between mb-4">
              Menu scale <output>{scale}%</output>
            </div>
            <Slider
              min={85}
              max={120}
              step={5}
              value={[scale]}
              onValueChange={([scale]) => update({ scale })}
            />
          </div>
        </aside>
      </main>
    </div>
  );
}
createRoot(document.getElementById("root")!).render(<App />);
