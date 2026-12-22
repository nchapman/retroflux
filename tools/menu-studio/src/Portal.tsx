import { useLayoutEffect, useRef, type ReactNode, type Dispatch } from "react";
import type { SceneAction, Transition } from "./scene.ts";

// Circle percentages use the normalized diagonal: 71% reaches every corner
// regardless of the viewport. Shutter and fade share the same two phases.
const frames = {
  Iris: [
    { clipPath: "circle(71% at center)" },
    { clipPath: "circle(0% at center)" },
  ],
  Shutter: [{ clipPath: "inset(0% 0%)" }, { clipPath: "inset(50% 0%)" }],
  Fade: [{ opacity: 1 }, { opacity: 0 }],
};

export function Portal({
  effect,
  closing,
  send,
  children,
}: {
  effect?: Transition;
  closing: boolean;
  send: Dispatch<SceneAction>;
  children: ReactNode;
}) {
  const surface = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!effect) return;
    if (
      effect === "Instant" ||
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    ) {
      send("advance");
      return;
    }
    let animation: Animation;
    try {
      animation = surface.current!.animate(frames[effect], {
        duration: closing ? 245 : 335,
        delay: closing ? 0 : 45,
        direction: closing ? "normal" : "reverse",
        easing: "cubic-bezier(.42,0,.58,1)",
        fill: "both",
      });
    } catch {
      // Unsupported animation APIs must not prevent launch or quit.
      send("advance");
      return;
    }
    let active = true;
    function advance() {
      if (!active) return;
      active = false;
      send("advance");
    }
    // A suspended animation must not leave the entire Studio inert.
    const fallback = window.setTimeout(advance, 1000);
    animation.finished.then(advance, advance);
    return () => {
      active = false;
      window.clearTimeout(fallback);
      animation.cancel();
    };
  }, [effect, closing, send]);
  return (
    <div className="portal" inert={!!effect} ref={surface}>
      {children}
    </div>
  );
}
