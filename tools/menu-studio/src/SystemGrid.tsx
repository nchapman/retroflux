import type { CSSProperties, Dispatch } from "react";
import { Layers } from "lucide-react";
import {
  folders,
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

export function SystemGrid({ row, layout, send }: GridProps) {
  const { start, size } = systemPage(row, layout);
  return (
    <div className="systems-space">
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
              {folder.icon ? (
                <span
                  className="system-icon"
                  data-icon={folder.icon}
                  aria-hidden="true"
                  style={{ maskImage: `url(/${folder.icon}.svg)` }}
                />
              ) : (
                <Layers aria-hidden="true" />
              )}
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
