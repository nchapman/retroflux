import {
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  type Ref,
} from "react";
import {
  Check,
  ChevronRight,
  Delete,
  Gamepad2,
  Heart,
  Info,
  RotateCcw,
  Search,
  Settings,
  SlidersHorizontal,
  Star,
} from "lucide-react";
import type { Input } from "./menu";
import "./libraryActions.css";

export type LibraryView = { favorites: string[]; sort: string; query: string };
const modes = [
  "Default order",
  "Search titles",
  "Favorites first",
  "Last played",
  "Most played",
  "Play time",
  "Highest rated",
  "Unplayed only",
  "Completed only",
];
export const defaultView: LibraryView = {
  favorites: [],
  sort: modes[0],
  query: "",
};

// Key by title, not position, so details stay consistent across filtered lists.
function record(
  genre: string,
  rating: number,
  plays: number,
  minutes: number,
  days: number,
  completed = false,
) {
  return { genre, rating, plays, minutes, days, completed };
}
const catalog = new Map([
  ["Summit Trail", record("Adventure", 4.7, 12, 228, 0)],
  ["Star Circuit", record("Racing", 4.2, 26, 152, 3, true)],
  ["Moon Garden", record("Puzzle", 4.9, 0, 0, 0)],
  ["Harbor Lights", record("Adventure", 4.4, 8, 315, 1, true)],
  ["Wind Valley", record("Platformer", 4.1, 0, 0, 0)],
  ["Cloud Castle", record("Platformer", 4.6, 19, 204, 6)],
  ["Tiny Peak", record("Platformer", 4.3, 9, 113, 4, true)],
  ["Pocket Race", record("Racing", 4.5, 0, 0, 0)],
  ["Mint Quest", record("RPG", 4.8, 5, 221, 1)],
  ["Ember Coast", record("RPG", 4.6, 0, 0, 0)],
  ["Night Rally", record("Racing", 4.2, 23, 143, 5)],
  ["Paper Wings", record("Arcade", 4.8, 10, 182, 0, true)],
  ["Skybound", record("Adventure", 4.8, 14, 402, 2, true)],
  ["Ocean Circuit", record("Racing", 4.3, 0, 0, 0)],
  ["Orbit Dash", record("Arcade", 4.1, 37, 98, 3)],
  ["Lemon Loop", record("Puzzle", 4.7, 0, 0, 0)],
  ["Wild Skies", record("Action", 4.5, 18, 136, 1, true)],
]);
function stats(game: string) {
  return catalog.get(game) ?? record("Arcade", 4, 0, 0, 0);
}
export function titles(games: string[], view: LibraryView): string[] {
  const query = view.query.toUpperCase();
  const result = games.filter((game) => {
    if (!game.toUpperCase().includes(query)) return false;
    if (view.sort === "Unplayed only") return !stats(game).plays;
    if (view.sort === "Completed only") return stats(game).completed;
    return true;
  });
  function rank(game: string) {
    const data = stats(game);
    switch (view.sort) {
      case "Favorites first":
        return Number(view.favorites.includes(game));
      case "Last played":
        return data.plays ? -data.days : -Infinity;
      case "Most played":
        return data.plays;
      case "Play time":
        return data.minutes;
      case "Highest rated":
        return data.rating;
      default:
        return 0;
    }
  }
  return result.sort((a, b) => rank(b) - rank(a));
}

function Details({ game }: { game: string }) {
  const { genre, plays, rating, days, minutes, completed } = stats(game);
  return (
    <div className="la-details">
      <p>
        <Star fill="currentColor" />
        {rating.toFixed(1)} / 5 · {genre}
      </p>
      <dl>
        <dt>Status</dt>
        <dd>{completed ? "Completed" : plays ? "In progress" : "Unplayed"}</dd>
        <dt>Last played</dt>
        <dd>
          {!plays
            ? "Never"
            : days === 0
              ? "Today"
              : days === 1
                ? "Yesterday"
                : `${days} days ago`}
        </dd>
        <dt>Times played</dt>
        <dd>{plays}</dd>
        <dt>Play time</dt>
        <dd>
          {Math.floor(minutes / 60)}h {minutes % 60}m
        </dd>
      </dl>
    </div>
  );
}

const keys = [
  ..."ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
  "Space",
  "Delete",
  "Search",
];
type Page = "actions" | "details" | "sort" | "search";
type Props = {
  game: string;
  system: string;
  view: LibraryView;
  onChange: (view: LibraryView) => void;
  onClose: () => void;
  onSettings: () => void;
  onPlay: () => void;
  ref?: Ref<{ input: (button: Input) => void }>;
};

export function LibraryActions({
  game,
  system,
  view,
  onChange,
  onClose,
  onSettings,
  onPlay,
  ref,
}: Props) {
  const [page, setPage] = useState<Page>("actions");
  const [cursor, setCursor] = useState(0);
  const [query, setQuery] = useState(view.query);
  const panel = useRef<HTMLDivElement>(null);
  const favorite = view.favorites.includes(game);
  const actions = [
    ["Details", Info],
    [favorite ? "Unfavorite" : "Favorite", Heart],
    ["Start Fresh", RotateCcw],
    ["Sort & filter", SlidersHorizontal],
    ["Settings", Settings],
  ] as const;
  const searching = page === "search";
  const sorting = page === "sort";
  const details = page === "details";
  const rows = searching
    ? keys
    : sorting
      ? modes
      : actions.map(([label]) => label);

  useLayoutEffect(() => {
    panel.current?.focus({ preventScroll: true });
  }, [page, cursor]);
  function open(next: Page, index = 0) {
    setPage(next);
    setCursor(index);
  }
  function back() {
    if (searching) open("sort", 1);
    else if (sorting || details) open("actions", sorting ? 3 : 0);
    else onClose();
  }
  function apply(sort: string, query = "") {
    onChange({ ...view, sort, query });
  }
  function submit() {
    apply(query ? modes[1] : modes[0], query);
  }
  function choose(index: number) {
    if (details) return onPlay();
    if (searching) {
      setCursor(index);
      const key = keys[index];
      if (key === "Search") return submit();
      if (key === "Delete") setQuery((q) => q.slice(0, -1));
      else setQuery((q) => (q + (key === "Space" ? " " : key)).slice(0, 64));
      return;
    }
    if (sorting) {
      if (index === 1) return open("search");
      return apply(modes[index]);
    }
    switch (index) {
      case 0:
        return open("details");
      case 1:
        onChange({
          ...view,
          favorites: favorite
            ? view.favorites.filter((name) => name !== game)
            : [...view.favorites, game],
        });
        return;
      case 2:
        return onPlay();
      case 3:
        return open("sort", Math.max(0, modes.indexOf(view.sort)));
      case 4:
        return onSettings();
    }
  }
  function input(button: Input) {
    if (button === "back") return back();
    if (button === "actions") return onClose();
    if (button === "select") return choose(cursor);
    if (button === "start") return searching ? submit() : onPlay();
    if (button === "clear") {
      if (searching) setQuery((q) => q.slice(0, -1));
      else if (sorting) apply(modes[0]);
      return;
    }
    if (details) return;
    const delta =
      button === "up" || button === "left" || button === "prev" ? -1 : 1;
    if (searching) {
      // Four rows of nine letters, followed by three triple-width keys.
      const row = Math.floor(cursor / 9);
      const width = row === 4 ? 3 : 9;
      const col = cursor % 9;
      if (button === "left" || button === "right")
        setCursor(row * 9 + ((col + delta + width) % width));
      else {
        const next = (row + delta + 5) % 5;
        const x = row === 4 ? col * 3 + 1 : col;
        setCursor(next * 9 + (next === 4 ? Math.floor(x / 3) : x));
      }
    } else {
      const step =
        button === "prev" || button === "next" ? Math.ceil(rows.length / 2) : 1;
      setCursor((cursor + delta * step + rows.length) % rows.length);
    }
  }
  useImperativeHandle(ref, () => ({ input }));
  const title = searching ? "Search titles" : sorting ? "Sort & filter" : game;
  return (
    <div
      className="la-overlay"
      onClick={(event) => {
        if (event.target === event.currentTarget) back();
      }}
    >
      <div
        ref={panel}
        className="la-panel"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        tabIndex={-1}
      >
        <div className="eyebrow">
          <Gamepad2 />
          {system} ·{" "}
          {details
            ? "Details"
            : sorting || searching
              ? "Library"
              : "Game Actions"}
        </div>
        <h2 title={title}>{title}</h2>
        {searching && (
          <div className="la-query">
            <Search />
            <span dir="auto">{query}</span>
          </div>
        )}
        {details ? (
          <Details game={game} />
        ) : (
          <div
            className={
              searching ? "la-keys" : sorting ? "la-list la-sort" : "la-list"
            }
          >
            {rows.map((label, i) => {
              const Icon = page === "actions" ? actions[i][1] : null;
              return (
                <button
                  key={label}
                  data-current={cursor === i}
                  aria-current={cursor === i}
                  aria-pressed={sorting ? label === view.sort : undefined}
                  onClick={() => choose(i)}
                >
                  {Icon && (
                    <Icon
                      fill={i === 1 && favorite ? "currentColor" : "none"}
                    />
                  )}
                  {searching && label === "Delete" ? (
                    <Delete aria-label="Delete" />
                  ) : (
                    label
                  )}
                  {sorting && label === view.sort ? (
                    <Check />
                  ) : (
                    ((sorting && i === 1) ||
                      (page === "actions" && [0, 3, 4].includes(i))) && (
                      <ChevronRight />
                    )
                  )}
                </button>
              );
            })}
          </div>
        )}
        <div className="legend">
          {searching && (
            <button onClick={submit}>
              <b>
                <Search />
              </b>
              Results
            </button>
          )}
          <button onClick={back}>
            <b>B</b>Back
          </button>
          <button onClick={() => choose(cursor)}>
            <b>A</b>
            {details ? "Play" : "Select"}
          </button>
        </div>
      </div>
    </div>
  );
}
