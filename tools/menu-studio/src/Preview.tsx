import { SystemGrid, SystemPager } from "./SystemGrid";
import { GamePreview } from "./GamePreview";
import { useInput } from "./useInput";
import { LibraryActions, defaultView, titles } from "./LibraryActions";
import { Toast, type ToastSample } from "./toasts";
import { Cartridge, RowControl, Picker, Slots } from "./Controls";
import {
  useEffect,
  useState,
  useCallback,
  useRef,
  type CSSProperties,
  type Dispatch,
} from "react";
import {
  BatteryFull,
  Layers,
  Info,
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
  systems,
  folders,
  gameSystem,
  surfaceSeed,
  menuRows,
  isBinding,
  isDisc,
  type SystemGridLayout,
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
export function Preview({
  state: s,
  layout,
  onLayout,
  send,
  disabled,
  sample,
  dismissSample,
}: {
  state: State;
  layout: SystemGridLayout;
  onLayout: Dispatch<SystemGridLayout>;
  send: Dispatch<Action>;
  disabled: boolean;
  sample: ToastSample | null;
  dismissSample: () => void;
}) {
  const [view, setView] = useState(defaultView);
  const panel = useRef<{ input: (key: Input) => void }>(null);
  const input = useCallback(
    (key: Input) => {
      if (panel.current) panel.current.input(key);
      else send(key);
    },
    [send],
  );
  useInput(input, disabled);
  const tabs = pages[s.screen];
  const pause = s.screen === "Pause menu";
  const library = s.screen === "Library";
  const folder =
    library && s.folder !== undefined ? folders[s.folder] : undefined;
  const root = library && !folder;
  const rows = menuRows(s);
  const current = rows[s.row];
  const help = [
    ...new Set(rows.flatMap((row) => (row.help ? [row.help] : []))),
  ];
  const slots = current?.kind === "action" && current.slots;
  const group = s.group === undefined ? undefined : tabs[s.tab].rows[s.group];
  const gameSettings = s.screen === "Game settings";
  const Identity = pause ? Gamepad2 : gameSettings ? Cartridge : Layers;
  const overlay = !!s.dialog || s.picker !== undefined || s.actions;
  const filtered = library && s.games !== undefined;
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
  }, [s.row, s.tab, s.screen, s.playing, s.group, s.games, s.folder]);
  useEffect(() => {
    if (!s.notice) return;
    const timer = setTimeout(() => send("dismiss"), 1900);
    return () => clearTimeout(timer);
  }, [s.notice, send]);
  const subtitle = pause
    ? systems[s.system].name
    : s.screen === "Game settings"
      ? s.game
      : "Retroflux";
  const confirm = !current
    ? "Clear"
    : library
      ? root
        ? "Open"
        : "Play"
      : isBinding(current)
        ? "Assign"
        : "choices" in current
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
          <div className="console" inert={overlay}>
            <div className="titlebar">
              <div className="identity">
                <div className="eyebrow">
                  <Identity />
                  {subtitle}
                </div>
                <h1>
                  {pause ? s.game : (folder?.name ?? group?.label ?? s.screen)}
                </h1>
              </div>
              <div className="status">
                10:24 <BatteryFull />
              </div>
            </div>
            {!pause && !library && (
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
            {root ? (
              <SystemGrid
                row={s.row}
                layout={layout}
                onLayout={onLayout}
                send={send}
              />
            ) : (
              <div className="list-space">
                <div className="choices" ref={list}>
                  {rows.map((row, i) => {
                    const { label } = row;
                    const system =
                      library && s.folder === systems.length
                        ? systems[gameSystem(label)]
                        : undefined;
                    const Icon = pause ? icons[i] : Cartridge;
                    return (
                      <div
                        className="choice"
                        data-current={s.row === i}
                        key={label}
                      >
                        <button
                          onClick={() =>
                            send(
                              row.kind === "action" && row.slots && s.row !== i
                                ? { focus: i }
                                : { row: i },
                            )
                          }
                          aria-current={s.row === i}
                        >
                          {(pause || library) && <Icon />}
                          {label}
                          {row.kind === "choice" && row.restart && (
                            <span className="restart-note">
                              <RotateCcw aria-hidden="true" /> Restart required
                            </span>
                          )}
                          {system && (
                            <span className="game-system" title={system.name}>
                              <span>{system.name}</span>
                              <span>{system.shortName}</span>
                            </span>
                          )}
                        </button>
                        <RowControl
                          state={s}
                          send={send}
                          row={row}
                          index={i}
                          favorite={!!folder && view.favorites.includes(label)}
                        />
                      </div>
                    );
                  })}
                </div>
                {folder && current && <GamePreview game={current.label} />}
              </div>
            )}
            {!current && <div className="empty">No matches</div>}
            {slots && <Slots state={s} send={send} />}
            {help.length > 0 && (
              <div className="guidance">
                {current?.help && <Info aria-hidden="true" />}
                {/* Reserve the tallest note so moving focus never shifts the list. */}
                {help.map((note) => (
                  <p
                    className="help-line"
                    key={note}
                    aria-hidden={note !== current?.help}
                  >
                    {note}
                  </p>
                ))}
              </div>
            )}
            <div className="legend">
              {library ? (
                <>
                  {root && (
                    <SystemPager row={s.row} layout={layout} send={send} />
                  )}
                  <button onClick={() => send("start")}>
                    <b>+</b> Settings
                  </button>
                  {folder && (
                    <button onClick={() => send("back")}>
                      <b>B</b> {filtered ? "Clear" : "Back"}
                    </button>
                  )}
                  {folder && current && (
                    <button onClick={() => send("actions")}>
                      <b>Y</b> Actions
                    </button>
                  )}
                </>
              ) : (
                <>
                  {current && "choices" in current && !isDisc(current) && (
                    <button onClick={() => send("clear")}>
                      <b>X</b>
                      {isBinding(current) ? "Clear" : "Default"}
                    </button>
                  )}
                  <button onClick={() => send("back")}>
                    <b>B</b> Back
                  </button>
                </>
              )}
              {(!library || current) && (
                <button onClick={() => send("select")}>
                  <b>A</b> {confirm}
                </button>
              )}
            </div>
          </div>
          {s.picker !== undefined && current?.kind === "choice" && (
            <Picker row={current} state={s} send={send} />
          )}
          {s.actions && folder && current && (
            <LibraryActions
              ref={panel}
              game={current.label}
              system={systems[gameSystem(current.label)].name}
              view={
                filtered ? view : { ...defaultView, favorites: view.favorites }
              }
              onClose={() => send("back")}
              onPlay={() => {
                send("back");
                send("select");
              }}
              onSettings={() => send({ screen: "App settings" })}
              onChange={(next) => {
                setView(next);
                const all = folder.rows.map((row) => row.label);
                send({
                  games:
                    next.sort === defaultView.sort
                      ? undefined
                      : titles(all, next),
                });
              }}
            />
          )}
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
      {!overlay && (
        <Toast sample={sample} notice={s.notice} onDismiss={dismissSample} />
      )}
    </div>
  );
}
