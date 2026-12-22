import { useEffect, type Dispatch } from "react";
import type { Input } from "./menu.ts";

const keys: Record<string, Input> = {
  ArrowUp: "up",
  ArrowDown: "down",
  ArrowLeft: "left",
  ArrowRight: "right",
  x: "clear",
  y: "actions",
  s: "start",
  q: "prev",
  e: "next",
  Enter: "select",
  Escape: "back",
  Backspace: "back",
};
const pads: Record<number, Input> = {
  0: "select",
  1: "back",
  2: "clear",
  3: "actions",
  9: "start",
  4: "prev",
  5: "next",
  12: "up",
  13: "down",
  14: "left",
  15: "right",
};
export function useInput(send: Dispatch<Input>, disabled: boolean) {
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
    let frame: number | undefined;
    let held = new Set<Input>();
    let pressed = new Set<Input>();
    function poll() {
      frame = undefined;
      if (!document.hasFocus()) return;
      const pad = navigator
        .getGamepads?.()
        .find((p) => p?.mapping === "standard");
      if (!pad) {
        held.clear();
        return;
      }
      pressed.clear();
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
      const previous = held;
      held = pressed;
      pressed = previous;
      frame = requestAnimationFrame(poll);
    }
    window.addEventListener("pointerdown", pointer);
    window.addEventListener("keydown", keyboard);
    // No continuous frame callbacks without a focused, connected controller.
    function wake() {
      if (frame === undefined) frame = requestAnimationFrame(poll);
    }
    window.addEventListener("gamepadconnected", wake);
    window.addEventListener("focus", wake);
    wake();
    return () => {
      window.removeEventListener("pointerdown", pointer);
      window.removeEventListener("keydown", keyboard);
      window.removeEventListener("gamepadconnected", wake);
      window.removeEventListener("focus", wake);
      if (frame !== undefined) cancelAnimationFrame(frame);
    };
  }, [send, disabled]);
}
