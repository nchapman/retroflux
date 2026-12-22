import { useEffect, useEffectEvent, useRef, useState } from "react";
import {
  Activity,
  Bell,
  CircleCheck,
  CircleX,
  Download,
  Info,
  LoaderCircle,
  Sparkles,
  TriangleAlert,
  X,
} from "lucide-react";
import { DropdownMenu } from "radix-ui";
import { Button } from "./ui/button";

// Visual samples of SET_MESSAGE_EXT, not RetroArch's queue (69a4f0e, runloop.c:1748).
const examples = {
  info: ["Info", Info, "Controller connected"],
  warning: ["Warning", TriangleAlert, "Low battery\nConnect a charger soon."],
  error: ["Error", CircleX, "Could not load state"],
  alt: ["Alt notification", Sparkles, "New personal best!"],
  status: ["Persistent status", Activity, "60.0 FPS"],
  progress: ["Progress", Download, "Syncing saves"],
  indeterminate: ["Indeterminate", LoaderCircle, "Checking for updates…"],
} as const;
type Kind = keyof typeof examples;
export type ToastSample = { kind: Kind; id: number };

export function ToastMenu({
  onChange,
  onSelect,
}: {
  onChange: (open: boolean) => void;
  onSelect: (sample: ToastSample) => void;
}) {
  const sequence = useRef(0);
  const selected = useRef(false);
  return (
    <DropdownMenu.Root onOpenChange={onChange}>
      <DropdownMenu.Trigger asChild>
        <Button variant="ghost" className="controls" aria-label="Toast">
          <Bell /> Toast
        </Button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          align="end"
          sideOffset={6}
          collisionPadding={10}
          className="toast-menu"
          onCloseAutoFocus={(event) => {
            // After a selection, ArrowDown and Enter should drive the preview, not reopen the menu.
            if (selected.current) event.preventDefault();
            selected.current = false;
          }}
        >
          {(Object.keys(examples) as Kind[]).map((kind) => {
            const [label, Icon] = examples[kind];
            return (
              <DropdownMenu.Item
                key={kind}
                onSelect={() => {
                  selected.current = true;
                  onSelect({ kind, id: ++sequence.current });
                }}
              >
                <Icon />
                {label}
              </DropdownMenu.Item>
            );
          })}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

export function Toast({
  sample,
  notice,
  onDismiss,
}: {
  sample: ToastSample | null;
  notice?: string;
  onDismiss: () => void;
}) {
  const dismiss = useEffectEvent(onDismiss);
  useEffect(() => {
    if (!sample) return;
    if (notice) return dismiss();
    if (sample.kind === "status") return;
    const timer = setTimeout(dismiss, 5000);
    return () => clearTimeout(timer);
  }, [sample, notice]);

  // Retain only the outgoing content for the fade. A new message replaces it immediately.
  const current = notice || sample;
  const [last, setLast] = useState(current);
  useEffect(() => {
    if (current) setLast(current);
    else {
      const timer = setTimeout(() => setLast(null), 180);
      return () => clearTimeout(timer);
    }
  }, [current]);
  const message = current || last;
  if (!message) return null;
  const native = typeof message === "string";
  const kind = native ? "info" : message.kind;
  const [, SampleIcon, text] = examples[kind];
  const Icon =
    native &&
    /^(State (saved|loaded)|Saved|Defaults restored|Game reset)/.test(message)
      ? CircleCheck
      : SampleIcon;
  return (
    <div
      key={native ? message : message.id}
      className="game-toast"
      data-kind={kind}
      role={kind === "error" ? "alert" : "status"}
      inert={!current}
    >
      <Icon />
      <span>
        {native ? message : text}
        {kind === "progress" && <span className="toast-progress" />}
      </span>
      {kind === "status" && (
        <button aria-label="Dismiss status" onClick={onDismiss}>
          <X />
        </button>
      )}
    </div>
  );
}
