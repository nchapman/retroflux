import { useLayoutEffect, useRef, type Dispatch } from "react";
import {
  Check,
  ChevronLeft,
  ChevronRight,
  Disc3,
  Heart,
  Save,
} from "lucide-react";
import {
  colors,
  slotKey,
  value,
  type Action,
  type Row,
  type State,
} from "./menu.ts";
import "./controls.css";

type Props = { state: State; send: Dispatch<Action> };

// Match the 24-unit view box and open, rounded strokes of the system icons.
export function Cartridge() {
  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M4 4h16a2 2 0 0 1 2 2v7l-2 2v5H4v-5l-2-2V6a2 2 0 0 1 2-2Z" />
      <path d="M6 4v7h12V4M8 20v-4m4 4v-4m4 4v-4" />
    </svg>
  );
}
function Swatch({ color }: { color: string }) {
  return (
    <i
      className="tone"
      style={{ background: colors[color as keyof typeof colors] }}
    />
  );
}

export function RowControl({
  row,
  index,
  state,
  send,
  favorite,
}: { row: Row; index: number; favorite?: boolean } & Props) {
  const { choices, kind, label } = row;
  if (!choices)
    return (
      <>
        {favorite && <Heart className="fav" fill="currentColor" />}
        <ChevronRight className="pointer-events-none end" />
      </>
    );
  const selected = value(state, index);
  const current = choices[selected];
  if (kind === "switch")
    return (
      <button
        className="toggle"
        role="switch"
        aria-checked={current === "On"}
        aria-label={label}
        onClick={() => send({ row: index })}
      >
        <span />
      </button>
    );
  return (
    <div className="value">
      <button
        aria-label={"Previous " + label}
        onClick={() => send({ row: index, delta: -1 })}
      >
        <ChevronLeft />
      </button>
      <button
        className="current-value"
        aria-label={label + ": " + current}
        onClick={() => send({ row: index })}
      >
        {kind === "color" && <Swatch color={current} />}
        {kind === "disc" && <Disc3 />}
        {kind === "scale" && (
          <span className="ticks" aria-hidden="true">
            {choices.map((val, i) => (
              <i key={val} data-fill={i <= selected} />
            ))}
          </span>
        )}
        {kind === "binding" && current !== "None"
          ? current.split(" + ").map((v) => <b key={v}>{v}</b>)
          : current}
      </button>
      <button
        aria-label={"Next " + label}
        onClick={() => send({ row: index, delta: 1 })}
      >
        <ChevronRight />
      </button>
    </div>
  );
}

export function Picker({ state: s, row, send }: Props & { row: Row }) {
  const active = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    active.current?.focus({ preventScroll: true });
    active.current?.scrollIntoView({ block: "nearest" });
  }, [s.picker]);
  const selected = value(s, s.row);
  return (
    <div className="confirm picker" onClick={() => send("back")}>
      <section
        role="dialog"
        aria-label={row.label}
        onClick={(e) => e.stopPropagation()}
      >
        <h2>{row.label}</h2>
        <div className="pick-list">
          {row.choices!.map((label, i) => (
            <button
              key={label}
              ref={s.picker === i ? active : null}
              data-current={s.picker === i}
              aria-pressed={selected === i}
              onClick={() => send({ choose: i })}
            >
              {row.kind === "color" && <Swatch color={label} />}
              {label}
              {selected === i && <Check />}
            </button>
          ))}
        </div>
        <div className="legend">
          <button onClick={() => send("back")}>
            <b>B</b>Cancel
          </button>
          <button onClick={() => send("select")}>
            <b>A</b>Apply
          </button>
        </div>
      </section>
    </div>
  );
}

export function Slots({ state: s, send }: Props) {
  const saved = s.slots[slotKey(s)];
  return (
    <div className="slots">
      <div>
        {saved ? (
          <img src="/summit.png" alt="Saved game preview" />
        ) : (
          <>
            <Save />
            Empty slot
          </>
        )}
      </div>
      <div>
        <button aria-label="Previous slot" onClick={() => send("left")}>
          <ChevronLeft />
        </button>
        Slot {s.slot}
        <button aria-label="Next slot" onClick={() => send("right")}>
          <ChevronRight />
        </button>
      </div>
      <div>
        {Array.from({ length: 10 }, (_, slot) => (
          <button
            key={slot}
            aria-label={"Slot " + slot}
            aria-pressed={s.slot === slot}
            onClick={() => send({ slot })}
          >
            <i data-saved={s.slots[slotKey({ ...s, slot })] ?? false} />
          </button>
        ))}
      </div>
    </div>
  );
}
