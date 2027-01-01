import { useCallback, useId, type CSSProperties, type Dispatch } from "react";
import {
  folders,
  systemGrid,
  systemPage,
  type Action,
  type SystemGridLayout,
} from "./menu.ts";
import "./systemGrid.css";

type GridProps = {
  row: number;
  layout: SystemGridLayout;
  send: Dispatch<Action>;
};

// The shell inherits fill. Buttons and D-pads use currentColor.
function SystemIcon({ icon }: { icon: string }) {
  const shell = useId();
  return (
    <svg
      viewBox="0 0 64 64"
      className="system-icon"
      data-icon={icon}
      aria-hidden="true"
    >
      <linearGradient id={shell} x1="15%" x2="42%" y2="100%">
        <stop offset="0" />
        <stop offset="1" />
      </linearGradient>
      <use href={`/${icon}.svg#pad`} fill={`url(#${shell})`} />
    </svg>
  );
}

export function SystemGrid({
  row,
  layout,
  onLayout,
  send,
}: GridProps & { onLayout: Dispatch<SystemGridLayout> }) {
  const measure = useCallback(
    (space: HTMLDivElement) => {
      function fit() {
        onLayout(systemGrid(space.clientWidth, space.clientHeight));
      }
      fit();
      const observer = new ResizeObserver(fit);
      observer.observe(space);
      return () => observer.disconnect();
    },
    [onLayout],
  );
  const { start, size } = systemPage(row, layout);
  return (
    <div className="systems-space" ref={measure}>
      <div
        className="systems-grid"
        style={
          {
            "--columns": layout.columns,
            "--rows": layout.rows,
          } as CSSProperties
        }
      >
        {folders.slice(start, start + size).map((folder, i) => {
          const count = folder.rows.length;
          const index = start + i;
          return (
            <button
              key={folder.name}
              aria-current={row === index}
              className="system-tile"
              title={folder.name}
              onClick={() => send({ row: index })}
            >
              <SystemIcon icon={folder.icon} />
              <span>
                {folder.shortName}
                <small>
                  {count} {count === 1 ? "game" : "games"}
                </small>
              </span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

export function SystemPager({ row, layout, send }: GridProps) {
  const { page, count } = systemPage(row, layout);
  if (count < 2) return null;
  return (
    <nav className="system-pages" aria-label="System pages">
      <button aria-label="Previous page" onClick={() => send("prev")}>
        <b>L</b>
      </button>
      <span aria-live="polite">
        {page + 1} / {count}
      </span>
      <button aria-label="Next page" onClick={() => send("next")}>
        <b>R</b>
      </button>
    </nav>
  );
}
