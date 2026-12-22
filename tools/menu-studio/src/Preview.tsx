import { useEffect, useRef, type CSSProperties, type Dispatch } from "react";
import {
  BatteryFull,
  ChevronLeft,
  ChevronRight,
  Gamepad2,
  LogOut,
  Play,
  RotateCcw,
  Save,
  Settings2,
  FolderOpen,
  Pause,
  type LucideIcon,
} from "lucide-react";
import {
  pages,
  surfaceSeed,
  value,
  type State,
  type Action,
  type Input,
} from "./menu.ts";

const icons: LucideIcon[] = [
  Play,
  Save,
  FolderOpen,
  Settings2,
  RotateCcw,
  LogOut,
];
const keys: Record<string, Input> = {
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
  q: "prev",
  e: "next",
  Enter: "select",
  Escape: "back",
  Backspace: "back",
};
const pads: Record<number, Input> = {
  0: "select",
  1: "back",
  4: "prev",
  5: "next",
  12: "up",
  13: "down",
  14: "left",
  15: "right",
};
function useInput(send: Dispatch<Action>, disabled: boolean) {
  useEffect(() => {
    if (disabled) return;
    // Tab opts into browser focus. Pointer clicks must not steal the next
    // Enter press from the virtual controller.
    let tabbing = false;
    function pointer() {
      tabbing = false;
    }
    function keyboard(event: KeyboardEvent) {
      if (
        event.altKey ||
        event.metaKey ||
        event.ctrlKey ||
        event.defaultPrevented
      )
        return;
      const target = event.target as HTMLElement;
      if (event.key === "Tab") {
        tabbing = true;
        return;
      }
      if (target.closest('[role="slider"]') && event.key.startsWith("Arrow"))
        return;
      if (tabbing && event.key === "Enter" && target.closest("button")) return;
      const input =
        keys[event.key.length === 1 ? event.key.toLowerCase() : event.key];
      if (!input) return;
      event.preventDefault();
      tabbing = false;
      if (target.closest('button,[role="slider"]')) target.blur();
      if (!event.repeat || ["up", "down", "left", "right"].includes(input))
        send(input);
    }
    let frame = 0;
    let held = new Set<Input>();
    function poll() {
      const pad = navigator
        .getGamepads?.()
        .find((p) => p?.mapping === "standard");
      const pressed = new Set<Input>();
      if (pad && document.hasFocus()) {
        pad.buttons.forEach((button, i) => {
          if (button.pressed && pads[i]) pressed.add(pads[i]);
        });
        const [x, y] = pad.axes;
        if (Math.max(Math.abs(x), Math.abs(y)) > 0.6)
          pressed.add(
            Math.abs(x) > Math.abs(y)
              ? x > 0
                ? "right"
                : "left"
              : y > 0
                ? "down"
                : "up",
          );
        pressed.forEach((input) => {
          if (!held.has(input)) send(input);
        });
      }
      held = pressed;
      frame = requestAnimationFrame(poll);
    }
    window.addEventListener("pointerdown", pointer);
    window.addEventListener("keydown", keyboard);
    if (typeof navigator.getGamepads === "function")
      frame = requestAnimationFrame(poll);
    return () => {
      window.removeEventListener("pointerdown", pointer);
      window.removeEventListener("keydown", keyboard);
      cancelAnimationFrame(frame);
    };
  }, [send, disabled]);
}

export function Preview({
  state: s,
  send,
  disabled,
}: {
  state: State;
  send: Dispatch<Action>;
  disabled: boolean;
}) {
  useInput(send, disabled);
  const tabs = pages[s.screen];
  const pause = s.screen === "Pause menu";
  const library = s.screen === "Library";
  const rows = tabs[s.tab].rows;
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const box = list.current;
    const active = box?.children[s.row] as HTMLElement | undefined;
    if (!box || !active) return;
    function reveal(box: HTMLDivElement, active: HTMLElement) {
      if (s.row === 0) box.scrollTop = 0;
      else if (active.offsetTop < box.scrollTop)
        box.scrollTop = active.offsetTop;
      else if (
        active.offsetTop + active.offsetHeight >
        box.scrollTop + box.clientHeight
      )
        box.scrollTop =
          active.offsetTop + active.offsetHeight - box.clientHeight;
    }
    reveal(box, active);
    const observer = new ResizeObserver(() => reveal(box, active));
    observer.observe(box);
    observer.observe(active);
    return () => observer.disconnect();
  }, [s.row, s.tab, s.screen, s.playing]);
  useEffect(() => {
    if (!s.notice) return;
    const timer = setTimeout(() => send("dismiss"), 1900);
    return () => clearTimeout(timer);
  }, [s.notice, send]);
  const subtitle = pause
    ? pages.Library[s.system].name
    : s.screen === "Game settings"
      ? s.game
      : "Retroflux";
  const confirm = pause
    ? "Select"
    : library
      ? "Play"
      : rows[s.row].choices
        ? "Change"
        : "Select";
  return (
    <div
      className={"picture " + (pause ? "pause" : "detail")}
      style={{ "--surface-seed": surfaceSeed(s) } as CSSProperties}
      aria-label="Interactive menu preview"
    >
      <div className="game-frame" aria-hidden="true">
        {!s.playing && <div className="shade" />}
      </div>
      {s.playing ? (
        <button className="playback" onClick={() => send("back")}>
          <Pause /> Return to menu
        </button>
      ) : (
        <>
          <div className="console" inert={!!s.dialog}>
            <div className="titlebar">
              <div>
                <div className="eyebrow">
                  <Gamepad2 />
                  {subtitle}
                </div>
                <h1>{pause ? s.game : s.screen}</h1>
              </div>
              <div className="status">
                10:24 <BatteryFull />
              </div>
            </div>
            {!pause && (
              <nav className="categories" aria-label="Categories">
                <button
                  aria-label="Previous category"
                  onClick={() => send("prev")}
                >
                  L
                </button>
                {tabs.map((tab, i) => (
                  <button
                    key={tab.name}
                    aria-pressed={i === s.tab}
                    onClick={() => send({ tab: i })}
                  >
                    {tab.name}
                  </button>
                ))}
                <button aria-label="Next category" onClick={() => send("next")}>
                  R
                </button>
              </nav>
            )}
            <div className="choices" ref={list}>
              {rows.map(({ label, choices }, i) => {
                const Icon = pause ? icons[i] : Gamepad2;
                const step = (delta: number) => send({ row: i, delta });
                return (
                  <div
                    className="choice"
                    data-current={s.row === i}
                    key={label}
                  >
                    <button
                      onClick={() => send({ row: i })}
                      aria-current={s.row === i}
                    >
                      {(pause || library) && <Icon />}
                      {label}
                    </button>
                    {choices ? (
                      <div className="value">
                        <button
                          aria-label={"Previous " + label}
                          onClick={() => step(-1)}
                        >
                          <ChevronLeft />
                        </button>
                        {choices[value(s, i)]}
                        <button
                          aria-label={"Next " + label}
                          onClick={() => step(1)}
                        >
                          <ChevronRight />
                        </button>
                      </div>
                    ) : (
                      <ChevronRight className="pointer-events-none end" />
                    )}
                  </div>
                );
              })}
            </div>
            <div className="legend">
              {library ? (
                <button onClick={() => send({ screen: "App settings" })}>
                  <b>+</b> Settings
                </button>
              ) : (
                <button onClick={() => send("back")}>
                  <b>B</b> Back
                </button>
              )}
              <button onClick={() => send("select")}>
                <b>A</b> {confirm}
              </button>
            </div>
          </div>
          {s.dialog && (
            <div className="confirm">
              <section role="alertdialog" aria-label={s.dialog}>
                <h2>{s.dialog}?</h2>
                <div className="legend">
                  <button onClick={() => send("back")}>
                    <b>B</b> Cancel
                  </button>
                  <button onClick={() => send("select")}>
                    <b>A</b> Confirm
                  </button>
                </div>
              </section>
            </div>
          )}
        </>
      )}
      {s.notice && (
        <div role="status" className="notice">
          {s.notice}
        </div>
      )}
    </div>
  );
}
