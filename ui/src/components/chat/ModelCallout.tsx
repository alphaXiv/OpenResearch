import { useContext, type CSSProperties, type MouseEventHandler, type ReactNode, type RefObject } from "react";
import { Popover } from "@base-ui/react/popover";
import type { UiState } from "@/api/api";
import type { ModelNudge } from "@/api/api.gen";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { dayPassed, localDay } from "@/utils/chat/modelLines";
import { ModelGlyph, ModelMark } from "@/components/settings/HarnessLogo";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { feedLine, lineLab, lineName, lineSection, sectionName, type PickerLine } from "./ModelList";

export interface Callout {
  kind: "release" | "free";
  id: string;
  line: PickerLine;
  text: string;
  colors: { from: string; to: string };
  mark: ReactNode;
}

const FRONTIER_LABS = ["claude", "openai", "gemini"] as const;

function releaseColors(line: PickerLine) {
  const lab = lineLab(line);
  const words = line.family.split(" ");
  const pair = (from: string, to: string) => ({ from: `var(--accent-${from})`, to: `var(--accent-${to})` });
  if (lab === "claude") return pair("orange", "amber");
  if (lab === "gemini") return pair("blue", "purple");
  if (words.includes("sol")) return pair("amber", "orange");
  if (words.includes("luna")) return pair("indigo", "blue");
  if (words.includes("terra")) return pair("green", "teal");
  if (words.includes("astra")) return pair("purple", "indigo");
  return { from: "var(--muted)", to: "var(--border)" };
}

function fitBalanced(text: HTMLElement | null) {
  if (!text) return;
  text.style.width = "";
  const range = document.createRange();
  range.selectNodeContents(text);
  const lines = [...range.getClientRects()];
  if (lines.length > 1) text.style.width = `${Math.ceil(Math.max(...lines.map((line) => line.width)))}px`;
}

const shortDay = (day: Date) => new Intl.DateTimeFormat(getLocale(), { month: "short", day: "numeric" }).format(day);

function nudgeMessage({ kind: known, until, message }: ModelNudge) {
  const kind: string = known;
  if (kind !== "new" && kind !== "trial") return undefined;
  if (until && dayPassed(until)) return undefined;
  const last = until ? localDay(until) : undefined;
  if (message) return message;
  if (kind === "new") return m.model_picker_nudge_new();
  if (!last) return m.model_picker_nudge_trial();
  return m.model_picker_nudge_trial_until({ date: shortDay(last) });
}

function releaseText(line: PickerLine, day: string) {
  const lab = sectionName(lineSection(line));
  const today = new Date();
  const days = Math.round((new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime() - localDay(day).getTime()) / 86_400_000);
  if (days === 0) return m.model_picker_released_today({ lab });
  if (days === 1) return m.model_picker_released_yesterday({ lab });
  return m.model_picker_released_this_week({ lab });
}

export function modelCallouts({ nudge, releases, lines, released, uiState }: {
  nudge?: ModelNudge | null;
  releases: Record<string, string>;
  lines: PickerLine[];
  released: PickerLine[];
  uiState?: UiState;
}) {
  const nudgeLine = nudge && uiState?.opencodeFreeModels ? feedLine(lines, nudge.model) : undefined;
  const nudgeText = nudge && nudgeLine && nudgeMessage(nudge);
  const installed = uiState?.createdAt ? new Date(uiState.createdAt) : undefined;
  const installedDayBefore = installed && new Date(installed.getFullYear(), installed.getMonth(), installed.getDate() - 1).getTime();
  const release = released.find(
    (line) =>
      !line.offers[0].model.free &&
      FRONTIER_LABS.some((lab) => lab === lineLab(line)) &&
      !(installedDayBefore && localDay(releases[line.key]).getTime() < installedDayBefore),
  );
  const callouts: Callout[] = [
    ...(release ? [{
      kind: "release" as const,
      id: `release:${release.key}`.slice(0, 64),
      line: release,
      text: releaseText(release, releases[release.key]),
      colors: releaseColors(release),
      mark: <ModelMark model={release.offers[0].model} harness={release.offers[0].tile.harness.id} size={24} />,
    }] : []),
    ...(nudge && nudgeLine && nudgeText ? [{
      kind: "free" as const,
      id: nudge.id,
      line: nudgeLine,
      text: nudgeText,
      colors: nudge.colors,
      mark: <span className="contents" style={{ color: nudge.colors.icon ?? undefined }}><ModelGlyph model={nudgeLine.offers[0].model} size={24} /></span>,
    }] : []),
  ];
  return callouts;
}

export function ModelCallout({ callout, open, anchor, hover, onDismiss, onOpen }: {
  callout?: Callout;
  open: boolean;
  anchor: RefObject<HTMLElement | null>;
  hover: { onMouseEnter: MouseEventHandler; onMouseLeave: MouseEventHandler };
  onDismiss: () => void;
  onOpen: () => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const calloutStyle: (CSSProperties & Record<`--${string}`, string>) | undefined = callout && { "--nudge-from": callout.colors.from, "--nudge-to": callout.colors.to };

  return (
    <Popover.Root
      open={open}
      onOpenChange={(open, { reason }) => {
        if (!open && reason === "escape-key") onDismiss();
      }}
    >
      <Popover.Portal container={portalContainer}>
        <Popover.Positioner
          className="z-70"
          anchor={anchor}
          side="top"
          sideOffset={10}
          collisionPadding={8}
          collisionAvoidance={{ side: "none" }}
          positionMethod="fixed"
        >
          <Popover.Popup
            initialFocus={false}
            finalFocus={false}
            {...hover}
            className="outline-none motion-safe:transition-opacity motion-safe:duration-150 motion-safe:ease-standard data-ending-style:opacity-0 data-starting-style:opacity-0"
            style={calloutStyle}
          >
            <button
              type="button"
              onClick={onOpen}
              className="flex w-max max-w-72 items-center gap-2.5 rounded-lg border border-nudge-edge bg-linear-165 from-nudge-start via-nudge-middle via-50% to-background to-88% py-2 ps-3 pe-3.5 text-start shadow-nudge outline-none focus-visible:outline-2 focus-visible:outline-focus"
            >
              {callout?.mark}
              <span className="min-w-0">
                <span className="block text-sm leading-5 font-semibold">{callout && lineName(callout.line)}</span>
                <span key={callout?.id} ref={fitBalanced} className="block text-xs leading-4 text-balance text-subtext">{callout?.text}</span>
              </span>
            </button>
            <Popover.Arrow className="-bottom-[5px] size-2 rotate-45 border-r border-b border-nudge-edge bg-background" />
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}
