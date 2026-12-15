import { useMachines } from "../../machineSelection";
import {
  useContext,
  memo,
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { WorkspaceDomContext } from "../../WorkspaceDom";
import { useWorkspace } from "../../workspace";
import { Menu } from "@base-ui/react/menu";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { EscapeScope } from "../EscapeScope";
import type { SidebarGrouping, WorkingPlace } from "../../sidebarPrefs";
import { ProjectInfoCard } from "../ProjectInfoCard";
import { MachineIcon, useMachineUiState } from "../RemoteIcon";
import { ProjectIconTile, initialsMark } from "../ProjectIcon";
import { AgentIconTile } from "../AgentIcon";
import { CARD_FADE_MS, SessionHoverCard } from "../SessionHoverCard";
import type { SidebarMachine } from "../../sidebarLayout";
import { mutSetChatReportEnabled } from "../../queries/chat";
import { sessionAcpHarness } from "../../acp";
import { selectionHarness } from "../../modelSelection";
import { useQuery } from "@tanstack/react-query";
import { useRouter } from "@tanstack/react-router";
import { m } from "../../paraglide/messages.js";
import { useLocale } from "../../locale";
import {
  Check,
  Clock,
  FlaskConical,
  MessageCircleQuestion,
  CircleCheck,
  Gauge,
  Hourglass,
  Undo2,
  HelpCircle,
  MoreHorizontal,
  SlidersHorizontal,
  TriangleAlert,
  Server,
  Zap,
} from "lucide-react";
import { chatStatus, chatStatusWorking, type ChatStatus } from "../../chatStatus";
import {
  fmtNumber,
  harnessModelLabel,
  fmtDuration,
  timeAgo,
  type ChatSession,
  type Harness,
  type Project,
} from "../../api";
import { cardSentence, runModel, sessionRunMark } from "../../runMonitor/model";
import { Mark } from "../run/Mark";
import { Sentence } from "../run/Sentence";
import type { ShownRun } from "../../runMonitor/types";
import { harnessLabel, usePopover } from "../ModelPicker";
import { useModelName } from "../pickerAgents";
import { Button, IconButton, MENU_LABEL, MENU_SEPARATOR, MenuItem, Tooltip } from "../ui";
import type { Swarm } from "../../api";
import { SwarmIcon } from "../swarm/SwarmIcon";
import { questionsCountLabel } from "../swarm/SwarmDock";
import { formatRemainingMs } from "../swarm/swarmConfig";
import { cleanToolError } from "./ToolRows";

export type SessionFilter = "active" | "archived" | "all";

const SIDEBAR_GROUPINGS = ["projects", "inbox"] as const;

const WORKING_PLACES = ["above", "below", "bottom"] as const;

const SESSION_FILTERS: { id: SessionFilter; label: () => string; railLabel: () => string }[] = [
  { id: "archived", label: m.chat_panel_archived, railLabel: m.chat_panel_archived },
  { id: "active", label: m.chat_panel_active, railLabel: m.chat_recents },
  { id: "all", label: m.chat_panel_all, railLabel: m.chat_all_sessions },
];

export function SidebarViewMenu({
  value,
  onChange,
  grouping,
  onGroupingChange,
  workingPlace,
  onWorkingPlaceChange,
}: {
  value: SessionFilter;
  onChange: (next: SessionFilter) => void;
  grouping: SidebarGrouping;
  onGroupingChange: (next: SidebarGrouping) => void;
  workingPlace: WorkingPlace;
  onWorkingPlaceChange: (next: WorkingPlace) => void;
}) {
  const { open, setOpen, ref } = usePopover();
  return (
    <div className="rail-filter relative inline-flex" ref={ref}>
      <Tooltip interactive content={m.sidebar_customize_view()}>
        <IconButton size="small"
          className="rail-filter-btn text-subtext"
          active={grouping === "projects" && value !== "active"}
          aria-label={m.sidebar_customize_view()}
          onClick={() => setOpen((v) => !v)}
        >
          <SlidersHorizontal size={16} className="text-subtext" />
        </IconButton>
      </Tooltip>
      {open && (
        <div className="option-menu absolute bottom-[calc(100%_+_8px)] start-0 max-h-95 flex flex-col bg-background border border-border rounded-lg shadow-menu z-50 overflow-hidden min-w-40 p-1 [&.align-right]:start-auto [&.align-right]:end-0 [&.drop-down]:bottom-auto [&.drop-down]:top-[calc(100%_+_4px)] [&.session-menu]:start-auto [&.session-menu]:end-1.5 [&.session-menu]:top-[calc(100%_-_2px)] [&.session-menu]:min-w-35 drop-down align-right">
          <div className={MENU_LABEL}>{m.sidebar_group_by()}</div>
          {SIDEBAR_GROUPINGS.map((mode) => (
            <MenuItem key={mode} onClick={() => { onGroupingChange(mode); setOpen(false); }}>
              <span>{mode === "projects" ? m.projects_home_projects() : m.sidebar_one_list()}</span>
              {grouping === mode && <Check size={14} />}
            </MenuItem>
          ))}
          <div className={MENU_SEPARATOR} />
          {grouping === "inbox" ? <>
            <div className={MENU_LABEL}>{m.sidebar_working_section()}</div>
            {WORKING_PLACES.map((place) => {
              const item = (
                <MenuItem key={place} onClick={() => { onWorkingPlaceChange(place); setOpen(false); }}>
                  <span>{place === "above" ? m.sidebar_working_above() : place === "below" ? m.sidebar_working_below() : m.sidebar_working_bottom()}</span>
                  {workingPlace === place && <Check size={14} />}
                </MenuItem>
              );
              return place === "bottom"
                ? <Tooltip key={place} interactive side="end" content={m.sidebar_working_bottom_hint()} className="flex w-full rounded-sm [&>*]:flex-1">{item}</Tooltip>
                : item;
            })}
          </> : <>
            <div className={MENU_LABEL}>{m.sidebar_filter()}</div>
            {SESSION_FILTERS.map((f) => (
              <MenuItem
                key={f.id}

                onClick={() => {
                  onChange(f.id);
                  setOpen(false);
                }}
              >
                <span>{f.label()}</span>
                {value === f.id && <Check size={14} />}
              </MenuItem>
            ))}
          </>}
        </div>
      )}
      <EscapeScope enabled={open} onEscape={() => setOpen(false)} />
    </div>
  );
}

const CARD_AIM_MS = 150;

type Point = { x: number; y: number };

export interface CardHover {
  warmUntil: number;
  aim: { owner: string; until: number; stop: () => void } | null;
}

function inTriangle(p: Point, a: Point, b: Point, c: Point): boolean {
  const side = (u: Point, v: Point) => (v.x - u.x) * (p.y - u.y) - (v.y - u.y) * (p.x - u.x);
  const signs = [side(a, b), side(b, c), side(c, a)];
  return !(signs.some((sign) => sign < 0) && signs.some((sign) => sign > 0));
}

export function TitleReveal({ title, animate }: { title: string; animate: boolean }) {
  if (!animate) return <>{title}</>;
  return <span className="title-reveal">{title}</span>;
}

function InboxStatus({ status, unread }: { status: ChatStatus; unread: boolean }) {
  const timed = status.kind === "running" || status.kind === "queued" || status.kind === "background" || (status.kind === "working" && status.since !== null);
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), timed ? 1000 : 30_000);
    return () => window.clearInterval(timer);
  }, [timed]);

  const elapsed = "since" in status && status.since !== null ? fmtDuration(now - status.since) : "";
  const [icon, label, tone, tip] = (() => {
    switch (status.kind) {
      case "input":
        return [<HelpCircle key="icon" size={12} />, m.chat_status_input(), "text-accent-purple", null];
      case "swarm": {
        const swarmIcon = <SwarmIcon key="icon" size={13} live={status.running} />;
        if (status.running) {
          const left = status.endsAt !== null ? m.swarm_time_left({ time: formatRemainingMs(status.endsAt - now) }) : null;
          return [
            swarmIcon,
            left ? `${m.swarm_mode_label()} ${left}` : m.swarm_mode_label(),
            "text-accent-teal",
            null,
          ];
        }
        return [
          swarmIcon,
          m.swarm_mode_label(),
          unread ? "text-accent-teal" : "text-muted",
          timeAgo(status.since),
        ];
      }
      case "running":
        return [
          <FlaskConical key="icon" size={12} className="motion-safe:animate-[or-experiment-pulse_3s_ease-in-out_infinite]" />,
          m.chat_status_running({ duration: elapsed }), "text-accent-green",
          status.runs > 1 ? m.chat_status_experiments_running({ count: fmtNumber(status.runs) }) : m.chat_experiment_running(),
        ];
      case "queued":
        return [<Clock key="icon" size={12} />, m.chat_status_queued({ duration: elapsed }), "text-subtext", m.chat_status_waiting_compute()];
      case "working":
        return [<span key="icon" className="busy-dot" />, elapsed ? m.chat_status_working_for({ duration: elapsed }) : m.chat_status_working(), "text-subtext", null];
      case "background":
        return [
          <Hourglass key="icon" size={12} />, m.chat_status_background({ duration: elapsed }), "text-accent-blue",
          status.tasks > 1 ? m.chat_status_background_tasks({ count: fmtNumber(status.tasks) }) : m.chat_status_background_task(),
        ];
      case "limited":
        return [<Gauge key="icon" size={12} />, m.chat_status_limited(), "text-accent-amber", null];
      case "failed":
        return [<TriangleAlert key="icon" size={12} />, m.chat_status_failed(), "text-accent-red", status.error && cleanToolError(status.error)];
      case "done":
        return unread
          ? [<CircleCheck key="icon" size={12} />, m.chat_status_done(), "text-accent-green", timeAgo(status.since)]
          : [null, timeAgo(status.since), "text-muted", null];
    }
  })();
  const body = (
    <span className={`flex shrink-0 items-center gap-1.5 tabular-nums ${tone}`}>
      {icon && <span className="inline-flex size-3 items-center justify-center" aria-hidden="true">{icon}</span>}
      {label}
    </span>
  );
  return tip ? <Tooltip content={tip} className="shrink-0">{body}</Tooltip> : body;
}

function SessionRow({
  session,
  active,
  unread,
  busy,
  waiting,
  runs,
  swarm = null,
  leadRun = null,
  variant,
  revealTitle,
  onOpen,
  onRename,
  onSetArchived,
  onMarkBelowDone,
  onMoveToProject,
  onDelete,
  onProjectSettings,
  onOpenExperiment,
  modelName,
  project,
  projectName,
  machineName,
  harnessLogo,
  cardHover,
}: {
  session: ChatSession;
  project: Project;
  active: boolean;
  unread: boolean;
  busy: boolean;
  waiting: boolean;
  runs: readonly ShownRun[];
  swarm?: Swarm | null;
  leadRun?: ShownRun | null;
  variant: "list" | "inbox" | "done";
  revealTitle: number | undefined;
  onOpen: () => void;
  onRename: (title: string) => void;
  onSetArchived: (archived: boolean) => void;
  onMarkBelowDone?: () => void;
  onMoveToProject?: { label: string; run: () => void };
  onDelete: () => void;
  onProjectSettings: () => void;
  onOpenExperiment: (projectId: string, experimentId: string) => void;
  modelName: string | null;
  projectName?: string;
  machineName?: string;
  harnessLogo?: string;
  cardHover: React.RefObject<CardHover>;
}) {
  const workspace = useWorkspace();
  const router = useRouter();
  const preloadSession = () => {
    if (!machineName) {
      void router.preloadRoute({
        to: "/projects/$projectId/tasks/$sessionId",
        params: { projectId: session.projectId, sessionId: session.id },
      }).catch(() => {});
    } else {
      void workspace.queryClient.prefetchQuery(workspace.queries.getProjectUiStateQuery(session.projectId));
      void workspace.queryClient.prefetchQuery(workspace.queries.getChatMessagesQuery(session.id));
    }
  };
  const ref = useRef<HTMLDivElement>(null);
  const inbox = variant === "inbox";
  const plain = variant === "list";
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const open = menuAt !== null;
  const report = useQuery({ ...workspace.queries.getChatReportQuery(session.id), enabled: open, subscribed: open });
  const uiState = useMachineUiState(workspace);
  const runWatching = uiState?.runWatching;
  const statusOff = (report.data === null || report.data && !report.data.enabled)
    && runWatching !== false && !session.delegate && !session.sideParentSessionId;
  const runMark = sessionRunMark(runs, session.id);
  const runFlag = runMark === "waiting" || runMark === "flagged";
  const lead = inbox && leadRun && runModel({ item: leadRun, monitor: null, shown: false, agent: m.chat_the_agent(), now: Date.now(), nextRetryMs: null });
  const swarmDetailQuery = useQuery({
    ...workspace.queries.getSessionSwarmQuery(session.id),
    enabled: Boolean(inbox && swarm && swarm.status === "running"),
  });
  const openSwarmQuestionsCount = swarm?.status === "running" ? swarm.openOperatorQuestions ?? 0 : 0;
  const openSwarmQuestionsTip = openSwarmQuestionsCount > 0 ? questionsCountLabel(openSwarmQuestionsCount) : null;
  const openSwarmQuestionsBadge = openSwarmQuestionsTip ? (
    <span
      className="inline-flex shrink-0 items-center gap-0.5 font-medium tabular-nums text-ink-amber"
      title={openSwarmQuestionsTip}
    >
      <MessageCircleQuestion size={11} className="shrink-0 text-mark-amber" aria-hidden="true" />
      <span aria-hidden="true">{openSwarmQuestionsCount}</span>
      <span className="sr-only">{openSwarmQuestionsTip}</span>
    </span>
  ) : null;
  const swarmMiddle = useMemo(() => {
    if (!inbox || !swarm || swarm.status !== "running") return null;
    const detail = swarmDetailQuery.data;
    const backendRaw = swarm.config.computeBackend;
    const backendLabel = backendRaw === "k8s_job" || backendRaw === "k8s"
      ? "K8s"
      : backendRaw && backendRaw !== "local" && backendRaw !== "local_job"
        ? backendRaw.replace(/_job$/, "")
        : null;
    if (detail) {
      let activeRunCount = 0;
      let latestActiveSlug: string | null = null;
      for (const item of detail.shownRuns) {
        if (["done", "failed", "cancelled", "lost"].includes(item.run.status)) continue;
        activeRunCount += 1;
        latestActiveSlug ??= item.experimentSlug || item.experimentName || null;
      }
      let working = 0;
      let experimenting = 0;
      for (const member of detail.members) {
        if (member.busy) working += 1;
        else if (member.activeRuns > 0) experimenting += 1;
      }
      let headline: string | null = null;
      for (let i = detail.posts.length - 1; i >= 0; i -= 1) {
        const post = detail.posts[i];
        if (post.authorKind === "director" || post.meta?.kind === "steer") {
          headline = post.meta?.summary?.trim() || post.body.split("\n")[0]?.trim() || null;
          break;
        }
      }
      if (!headline) headline = latestActiveSlug;
      const expText = swarm.config.maxConcurrentRuns
        ? `${activeRunCount}/${swarm.config.maxConcurrentRuns}`
        : `${activeRunCount || experimenting}`;
      const expTip = [
        experimenting > 0 ? m.swarm_experimenting_count({ count: experimenting }) : null,
        backendLabel && swarm.config.maxConcurrentRuns
          ? `${activeRunCount}/${swarm.config.maxConcurrentRuns} ${backendLabel}`
          : null,
      ].filter(Boolean).join(" · ") || m.swarm_experimenting_count({ count: activeRunCount });
      return {
        working,
        workingTip: m.swarm_working_count({ count: working }),
        expText,
        expTip,
        headline,
      };
    }
    const totalAgents = (swarm.config.agents ?? []).reduce((sum, entry) => sum + entry.count, 0);
    return {
      working: totalAgents,
      workingTip: m.swarm_header_active({ count: totalAgents }),
      expText: swarm.config.maxConcurrentRuns ? `0/${swarm.config.maxConcurrentRuns}` : null,
      expTip: backendLabel ?? m.swarm_mode_label(),
      headline: null,
    };
  }, [inbox, swarm, swarmDetailQuery.data]);
  const title = session.title?.trim() || m.chat_untitled();
  const attention = runMark === "waiting" ? m.chat_run_needs_attention() : runMark === "flagged" ? m.chat_run_flagged() : waiting ? m.chat_panel_waiting_for_your_input() : null;
  const sessionDescription = `${title} · ${harnessLabel(session.harness, session.harnessName)}${modelName ? ` · ${modelName}` : ""}${machineName ? ` · ${machineName}` : ""}${attention ? ` · ${attention}` : ""}`;
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  const titleRef = useRef<HTMLSpanElement>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const cardId = useId();
  const [anchor, setAnchor] = useState<DOMRect | null>(null);
  const [cardMotion, setCardMotion] = useState<"enter" | "warm" | "leave">("enter");
  const cardShown = anchor !== null && cardMotion !== "leave";
  const openTimer = useRef<number | undefined>(undefined);
  const closeTimer = useRef<number | undefined>(undefined);
  const pointerInside = useRef(false);
  const dismissed = useRef(false);

  useLayoutEffect(() => {
    const element = titleRef.current;
    if (!element) return;

    const measure = () => element.toggleAttribute("data-overflow", element.scrollWidth > element.clientWidth);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    if (element.firstElementChild) observer.observe(element.firstElementChild);
    return () => observer.disconnect();
  }, [title, editing, variant]);

  function closeCard() {
    window.clearTimeout(openTimer.current);
    window.clearTimeout(closeTimer.current);
    setAnchor(null);
  }
  function showCard(motion: "enter" | "warm" = "enter") {
    if (editing || open || dismissed.current) return;
    window.clearTimeout(closeTimer.current);
    setCardMotion(motion);
    setAnchor(ref.current?.getBoundingClientRect() ?? null);
  }
  function fadeCard() {
    window.clearTimeout(openTimer.current);
    window.clearTimeout(closeTimer.current);
    setCardMotion("leave");
    closeTimer.current = window.setTimeout(() => setAnchor(null), CARD_FADE_MS);
  }
  function keyboardHeld() {
    const focused = document.activeElement;
    return Boolean(focused?.matches(":focus-visible") && (focused === ref.current || cardRef.current?.contains(focused)));
  }
  function scheduleClose(grace = 150) {
    window.clearTimeout(openTimer.current);
    window.clearTimeout(closeTimer.current);
    closeTimer.current = window.setTimeout(() => {
      if (!pointerInside.current && !keyboardHeld()) fadeCard();
    }, grace);
  }
  function aimAt(from: Point, card: DOMRect) {
    const edge: [Point, Point] = from.x <= card.left ? [{ x: card.left, y: card.top }, { x: card.left, y: card.bottom }]
      : from.x >= card.right ? [{ x: card.right, y: card.top }, { x: card.right, y: card.bottom }]
      : from.y <= card.top ? [{ x: card.left, y: card.top }, { x: card.right, y: card.top }]
      : [{ x: card.left, y: card.bottom }, { x: card.right, y: card.bottom }];
    const aim = {
      owner: session.id,
      until: 0,
      stop: () => {
        document.removeEventListener("mousemove", move);
        if (cardHover.current.aim === aim) cardHover.current.aim = null;
      },
    };
    const hold = () => {
      aim.until = Date.now() + CARD_AIM_MS;
      scheduleClose(CARD_AIM_MS);
    };
    const move = (event: MouseEvent) => {
      if (inTriangle({ x: event.clientX, y: event.clientY }, from, ...edge)) { hold(); return; }
      aim.stop();
      if (keyboardHeld()) return;
      if (event.target instanceof Element && event.target.closest(".session-row")) closeCard();
      else fadeCard();
    };
    cardHover.current.aim?.stop();
    cardHover.current.aim = aim;
    document.addEventListener("mousemove", move);
    hold();
  }
  const stopAim = useCallback(() => {
    if (cardHover.current.aim?.owner === session.id) cardHover.current.aim.stop();
  }, [cardHover, session.id]);
  useEffect(() => () => {
    window.clearTimeout(openTimer.current);
    window.clearTimeout(closeTimer.current);
    stopAim();
  }, [stopAim]);
  useEffect(() => {
    if (!anchor) return;
    const update = (event: Event) => {
      if (event.target instanceof Node && cardRef.current?.contains(event.target)) return;
      const row = ref.current;
      const bounds = row?.getBoundingClientRect();
      const scrollContainer = row?.closest(".rail-body")?.getBoundingClientRect();
      if (!bounds || (scrollContainer && (bounds.bottom <= scrollContainer.top || bounds.top >= scrollContainer.bottom))) {
        if (cardRef.current?.contains(document.activeElement)) row?.focus();
        setAnchor(null);
      } else setAnchor(bounds);
    };
    window.addEventListener("resize", update);
    document.addEventListener("scroll", update, true);
    return () => {
      window.removeEventListener("resize", update);
      document.removeEventListener("scroll", update, true);
    };
  }, [anchor, ref]);

  function startEditing() {
    closeCard();
    setDraft(session.title?.trim() || "");
    setEditing(true);
  }
  function commit() {
    const next = draft.trim();
    setEditing(false);
    if (next && next !== (session.title?.trim() || "")) onRename(next);
  }

  useEffect(() => {
    if (editing) {
      inputRef.current?.focus();
      inputRef.current?.select();
    }
  }, [editing]);

  const flagMark = runFlag && !editing && (
    <Tooltip content={runMark === "waiting" ? m.chat_run_needs_attention() : m.chat_run_flagged()} className="shrink-0 text-ink-amber">
      <TriangleAlert size={14} aria-hidden="true" />
    </Tooltip>
  );

  const titleInput = (
    <input
      ref={inputRef}
      className={!plain
        ? "-my-1 -ms-1.5 h-6 min-w-0 flex-1 rounded-sm border border-focus-border bg-background ps-1.5 text-text outline-none [font:inherit]"
        : "session-title-input"}
      aria-label={m.chat_panel_session_title()}
      value={draft}
      onChange={(e) => setDraft(e.target.value)}
      onClick={(e) => e.stopPropagation()}
      onBlur={commit}
      onKeyDown={(e) => {
        e.stopPropagation();
        if (e.key === "Enter") {
          e.preventDefault();
          commit();
        } else if (e.key === "Escape") {
          e.stopPropagation();
          e.preventDefault();
          setEditing(false);
        }
      }}
    />
  );

  return (
    <div
      ref={ref}
      role="button"
      tabIndex={0}
      data-sidebar-keyboard-row
      aria-label={sessionDescription}
      aria-describedby={cardShown ? cardId : undefined}
      onMouseEnter={() => {
        stopAim();
        pointerInside.current = true;
        dismissed.current = false;
        window.clearTimeout(closeTimer.current);
        if (!editing && !open) {
          preloadSession();
          const { queryClient, queries } = workspace;
          void queryClient.prefetchQuery(queries.getSessionExperimentsQuery(session.id));
          for (const { run } of runs) if (run.monitor) void queryClient.prefetchQuery(queries.getRunMonitorQuery(run.id));
          void queryClient.prefetchQuery(queries.getChatReportQuery(session.id));
          const settle = () => {
            const wait = (cardHover.current.aim?.until ?? 0) - Date.now();
            if (wait > 0) openTimer.current = window.setTimeout(settle, wait);
            else showCard("warm");
          };
          if (cardHover.current.aim) settle();
          else if (Date.now() < cardHover.current.warmUntil) showCard("warm");
          else openTimer.current = window.setTimeout(showCard, 350);
        }
      }}
      onMouseLeave={(event) => {
        const card = cardShown && cardRef.current?.getBoundingClientRect();
        if (cardShown) cardHover.current.warmUntil = Date.now() + 500;
        pointerInside.current = false;
        dismissed.current = false;
        if (card) aimAt({ x: event.clientX, y: event.clientY }, card);
        else scheduleClose();
      }}
      onFocus={(event) => {
        preloadSession();
        void workspace.queryClient.prefetchQuery(workspace.queries.getChatReportQuery(session.id));
        if (event.target === event.currentTarget && event.currentTarget.matches(":focus-visible")) showCard();
      }}
      onBlur={(event) => {
        if (!ref.current?.contains(event.relatedTarget) && !cardRef.current?.contains(event.relatedTarget)) dismissed.current = false;
        scheduleClose();
      }}
      className={`session-row relative flex items-center gap-2 w-full ${inbox ? `inbox ${lead || swarmMiddle ? "h-17.5" : "h-12.5"}` : variant === "done" ? "h-8" : "h-8.5"} text-start px-2.25 rounded-md text-sm text-text cursor-pointer select-none [&:hover:not(.active)]:bg-surface [&.active]:bg-panel [&.active]:font-medium [&_.session-dot:empty]:hidden [&_.session-dot]:w-4 [&_.session-dot]:inline-flex [&_.session-dot]:items-center [&_.session-dot]:justify-center [&_.session-dot]:shrink-0 [&_.session-title]:flex-1 [&_.session-title]:min-w-0 [&_.session-title]:overflow-hidden [&_.session-title[data-overflow]]:[mask-image:linear-gradient(to_right,black_calc(100%_-_16px),transparent)] [&_.session-title]:whitespace-nowrap [&_.session-menu-btn]:hidden [&_.session-menu-btn]:items-center [&_.session-menu-btn]:justify-center [&_.session-menu-btn]:size-6 [&_.session-menu-btn]:-mx-1 [&_.session-menu-btn]:rounded-sm [&_.session-menu-btn]:text-muted [&_.session-menu-btn]:shrink-0 [&_.session-menu-btn:hover]:text-text [&_.session-menu-btn:hover]:bg-panel [&:hover_.session-menu-btn]:inline-flex [&:focus-visible_.session-menu-btn]:inline-flex [&_.session-menu-btn:focus-within]:inline-flex [&.menu-open_.session-menu-btn]:inline-flex [&.card-open_.session-menu-btn]:inline-flex [&:hover_.session-dot]:hidden [&:focus-visible_.session-dot]:hidden [&:has(.session-menu-btn:focus-within)_.session-dot]:hidden [&.menu-open_.session-dot]:hidden [&_.busy-dot]:w-[7px] [&_.busy-dot]:h-[7px] [&_.busy-dot]:rounded-full [&_.busy-dot]:bg-accent-teal [&_.busy-dot]:animate-[or-pulse_1.2s_infinite] [&_.busy-dot]:shrink-0 [&_.unread-dot]:w-[7px] [&_.unread-dot]:h-[7px] [&_.unread-dot]:rounded-full [&_.unread-dot]:bg-accent-blue [&_.unread-dot]:shrink-0 [&_.busy-dot.waiting]:animate-none [&_.session-title-input]:absolute [&_.session-title-input]:inset-0 [&_.session-title-input]:size-full [&_.session-title-input]:py-0 [&_.session-title-input]:ps-0 [&_.session-title-input]:pe-[9px] [&_.session-title-input]:indent-[9px] [&_.session-title-input]:[font:inherit] [&_.session-title-input]:text-text [&_.session-title-input]:bg-background [&_.session-title-input]:border [&_.session-title-input]:border-focus-border [&_.session-title-input]:rounded-md [&_.session-title-input]:outline-none [&.editing]:bg-surface [&.editing]:cursor-default [&.editing_.session-menu-btn]:hidden [&.editing_.session-dot]:hidden [&_.session-done-btn]:hidden [&:hover_.session-done-btn]:inline-flex [&:focus-visible_.session-done-btn]:inline-flex [&_.session-done-btn:focus-visible]:inline-flex [&_.session-done-btn:focus-within]:inline-flex [&:has(.session-done-btn:focus-within)_.session-logo]:hidden [&.card-open_.session-done-btn]:inline-flex [&:has(.session-done-btn):hover_.session-logo]:hidden [&:has(.session-done-btn):focus-visible_.session-logo]:hidden [&:has(.session-done-btn:focus-visible)_.session-logo]:hidden [&.card-open:has(.session-done-btn)_.session-logo]:hidden [&.editing_.session-done-btn]:hidden ${active ? "active" : ""}  ${unread ? "unread" : ""}  ${open ? "menu-open" : ""} ${cardShown ? "card-open" : ""}  ${
        editing ? "editing" : ""
        }`}
      onContextMenu={(e) => {
        if (editing) return;
        e.preventDefault();
        closeCard();
        setMenuAt({ x: e.clientX, y: e.clientY });
      }}
      onClick={() => {
        if (editing) return;
        if (open) setMenuAt(null);
        else { closeCard(); onOpen(); }
      }}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget) return;
        if (e.key === "Tab" && !e.shiftKey && cardShown && cardRef.current) {
          e.preventDefault();
          cardRef.current.focus();
        } else if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          closeCard();
          if (open) setMenuAt(null);
          else onOpen();
        }
      }}
    >
      {variant === "done" ? <>
        <ProjectIconTile project={project} size="sm" />
        {editing ? titleInput : (
          <span ref={titleRef} className={`session-title ${runFlag ? "text-ink-amber" : unread ? "text-title-unread" : "text-title-read"}`} onDoubleClick={startEditing}>
            <span className="inline-block align-top"><TitleReveal key={revealTitle ?? "static"} title={title} animate={revealTitle !== undefined} /></span>
          </span>
        )}
        {flagMark}
        {!editing && <span className="session-logo shrink-0 text-xs tabular-nums text-muted">{timeAgo(session.updatedAt)}</span>}
        {!editing && (
          <Tooltip interactive content={m.chat_inbox_restore()} className="session-done-btn -my-1 -me-1 shrink-0">
            <button
              className="inline-flex size-6 items-center justify-center rounded-sm text-subtext hover:bg-panel hover:text-text"
              aria-label={m.chat_inbox_restore()}
              onClick={(e) => {
                e.stopPropagation();
                closeCard();
                onSetArchived(false);
              }}
            >
              <Undo2 size={14} aria-hidden="true" />
            </button>
          </Tooltip>
        )}
      </> : editing && plain ? titleInput : inbox ? (
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <div className="flex items-center gap-2">
            {editing ? titleInput : (
              <span ref={titleRef} className={`session-title ${runFlag ? "text-ink-amber" : unread || waiting ? "text-title-unread" : "text-title-read"}`} onDoubleClick={startEditing}>
                <span className="inline-block align-top"><TitleReveal key={revealTitle ?? "static"} title={title} animate={revealTitle !== undefined} /></span>
              </span>
            )}
            {flagMark}
            {!session.archived && !editing && (
              <button
                className="session-done-btn -my-1 -me-1 h-6 shrink-0 items-center gap-1 rounded-sm px-1.5 text-xs text-subtext hover:bg-panel hover:text-text"
                aria-label={m.chat_inbox_mark_done()}
                onClick={(e) => {
                  e.stopPropagation();
                  closeCard();
                  onSetArchived(true);
                }}
              >
                <Check size={12} aria-hidden="true" />
                {m.chat_inbox_done_action()}
              </button>
            )}
          </div>
          {lead ? (
            <div className={`flex h-4 min-w-0 items-center gap-1.5 text-xs ${lead.tone === "flag" ? "text-ink-amber" : "text-ink-subtext"}`}>
              {lead.tone !== "flag" && <span className="flex w-4 shrink-0 justify-center"><Mark tone={lead.tone} live={lead.live} label={lead.status} /></span>}
              <span dir="auto" className="min-w-0 flex-1 truncate"><Sentence text={cardSentence(lead)} tone={lead.tone} /></span>
              {openSwarmQuestionsBadge}
            </div>
          ) : swarmMiddle ? (
            <div className="flex h-4 min-w-0 items-center gap-2 text-xs tabular-nums text-ink-subtext">
              <span
                className="inline-flex shrink-0 items-center gap-0.5 text-subtext"
                title={swarmMiddle.workingTip}
              >
                <Zap size={11} className="shrink-0 text-accent-green" aria-hidden="true" />
                <span>{swarmMiddle.working}</span>
              </span>
              {swarmMiddle.expText && (
                <span
                  className="inline-flex shrink-0 items-center gap-0.5 text-subtext"
                  title={swarmMiddle.expTip}
                >
                  <FlaskConical size={11} className="shrink-0 text-accent-teal" aria-hidden="true" />
                  <span>{swarmMiddle.expText}</span>
                </span>
              )}
              {openSwarmQuestionsBadge}
              {swarmMiddle.headline && (
                <span className="min-w-0 truncate text-muted" title={swarmMiddle.headline}>
                  {swarmMiddle.headline}
                </span>
              )}
            </div>
          ) : null}
          <div className={`${lead || swarmMiddle ? "mt-0.5" : ""} flex items-center gap-2 text-xs text-subtext`}>
            <span className="flex min-w-0 flex-1 items-center gap-1.5">
              {machineName && (uiState?.machineIcon
                ? <Tooltip content={machineName} className="inline-flex shrink-0"><AgentIconTile icon={uiState.machineIcon} brand={initialsMark(machineName)} size="sm" fill /></Tooltip>
                : <span className="flex min-w-0 shrink items-center gap-1 text-muted">
                  <Server size={12} className="shrink-0" aria-hidden="true" />
                  <span dir="auto" className="truncate">{machineName}</span>
                </span>)}
              <ProjectIconTile project={project} size="sm" />
              {!project.unnamed && <span className="truncate">{projectName}</span>}
            </span>
            <InboxStatus status={chatStatus(session, busy, waiting, runs, swarm)} unread={unread} />
          </div>
        </div>
      ) : <>
        {project.unnamed && <ProjectIconTile project={project} size="sm" />}
        <span ref={titleRef} className={`session-title ${attention ? "text-ink-amber" : ""}`} onDoubleClick={startEditing}>
          <span className="inline-block align-top">
            <TitleReveal
              key={revealTitle ?? "static"}
              title={title}
              animate={revealTitle !== undefined}
            />
          </span>
        </span>
      </>}
      {plain && swarm && !editing && openSwarmQuestionsTip && (
        <Tooltip
          content={openSwarmQuestionsTip}
          className="inline-flex shrink-0 items-center gap-0.5 text-xs font-medium tabular-nums text-ink-amber"
        >
          <MessageCircleQuestion size={12} className="shrink-0 text-mark-amber" aria-hidden="true" />
          <span aria-hidden="true">{openSwarmQuestionsCount}</span>
          <span className="sr-only">{openSwarmQuestionsTip}</span>
        </Tooltip>
      )}
      {plain && swarm && !editing && (
        <Tooltip
          content={
            swarm.status === "running" && swarm.endsAt
              ? `${m.swarm_mode_label()} · ${m.swarm_time_left({ time: formatRemainingMs(swarm.endsAt - Date.now()) })}`
              : m.swarm_mode_label()
          }
          className={swarm.status === "running" ? "shrink-0 text-accent-teal" : "shrink-0 text-muted"}
        >
          <SwarmIcon size={13} live={swarm.status === "running"} />
        </Tooltip>
      )}
      {plain && !swarm && runMark === "running" && !editing && (
        <Tooltip content={m.chat_experiment_running()} className="shrink-0 text-accent-green">
          <FlaskConical size={14} className="motion-safe:animate-[or-experiment-pulse_3s_ease-in-out_infinite]" aria-label={m.chat_experiment_running()} />
        </Tooltip>
      )}
      {plain && flagMark}
      {plain && waiting && !editing && (
        <Tooltip content={m.chat_panel_waiting_for_your_input()} className="shrink-0 text-ink-amber">
          <HelpCircle size={14} aria-hidden="true" />
        </Tooltip>
      )}
      {plain && <span className="session-dot">
        {busy && !waiting ? (
          <span className="busy-dot" />
        ) : (
          unread && !waiting && <span className="unread-dot" />
        )}
      </span>}
      {plain && <Tooltip interactive content={m.chat_panel_session_options()} className="session-menu-btn">
        <button
          className="flex w-full h-full items-center justify-center"
          aria-label={m.chat_panel_session_options()}
          onClick={(e) => {
            e.stopPropagation();
            closeCard();
            const button = e.currentTarget.getBoundingClientRect();
            setMenuAt(open ? null : { x: button.left, y: button.bottom + 4 });
          }}
        >
          <MoreHorizontal size={14} />
        </button>
      </Tooltip>}
      {anchor && !open && !editing && (
        <SessionHoverCard
          session={session}
          runs={runs}
          motion={cardMotion}
          modelName={modelName}
          harnessLogo={harnessLogo}
          anchor={anchor}
          cardId={cardId}
          cardRef={cardRef}
          container={ref.current?.closest(".mobile-rail-dialog") ?? document.body}
          onOpenExperiment={(projectId, experimentId) => { closeCard(); onOpenExperiment(projectId, experimentId); }}
          onReturnToRow={() => ref.current?.focus()}
          onContinue={() => {
            closeCard();
            const next = ref.current?.querySelector<HTMLButtonElement>(".session-menu-btn button, .session-done-btn");
            if (next) next.focus();
            else ref.current?.focus();
          }}
        />
      )}
      {menuAt && (
        <SessionMenu
          at={menuAt}
          label={title}
          archiveLabel={!plain
            ? session.archived ? m.chat_inbox_restore() : m.chat_inbox_mark_done()
            : session.archived ? m.chat_unarchive() : m.chat_archive()}
          onClose={() => setMenuAt(null)}
          onRename={startEditing}
          onSetArchived={() => onSetArchived(!session.archived)}
          onMarkBelowDone={onMarkBelowDone}
          onMoveToProject={onMoveToProject}
          onProjectSettings={project.unnamed ? undefined : onProjectSettings}
          onTurnOnStatus={statusOff ? () => mutSetChatReportEnabled.run(workspace, session.id, true) : undefined}
          onDelete={onDelete}
        />
      )}
      <EscapeScope enabled={cardShown && !editing && !open} exclusive={false} onEscape={() => { dismissed.current = true; if (cardRef.current?.contains(document.activeElement)) ref.current?.focus(); fadeCard(); }} />
    </div>
  );
}

function SessionMenu({ at, label, archiveLabel, onClose, onRename, onSetArchived, onMarkBelowDone, onMoveToProject, onProjectSettings, onTurnOnStatus, onDelete }: {
  at: { x: number; y: number };
  label: string;
  archiveLabel: string;
  onClose: () => void;
  onRename: () => void;
  onSetArchived: () => void;
  onMarkBelowDone?: () => void;
  onMoveToProject?: { label: string; run: () => void };
  onProjectSettings?: () => void;
  onTurnOnStatus?: () => void;
  onDelete: () => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const item = <MenuItem size="compact" className="data-highlighted:bg-surface" />;
  return (
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Menu.Root open modal={false} onOpenChange={(open) => { if (!open) onClose(); }}>
        <Menu.Portal container={portalContainer}>
          <Menu.Positioner
            positionMethod="fixed"
            anchor={{ getBoundingClientRect: () => new DOMRect(at.x, at.y, 0, 0) }}
            side="bottom"
            align="start"
            collisionPadding={8}
            className="z-100"
          >
            <Menu.Popup
              aria-label={label}
              className="option-menu min-w-44 max-h-(--available-height) overflow-y-auto rounded-md border border-border bg-background p-1 shadow-menu outline-none"
              onClick={(event) => event.stopPropagation()}
              onContextMenu={(event) => event.preventDefault()}
            >
              <Menu.Item nativeButton render={item} onClick={onRename}>{m.chat_panel_rename()}</Menu.Item>
              {onMarkBelowDone && <Menu.Item nativeButton render={item} onClick={onMarkBelowDone}>{m.chat_inbox_mark_below_done()}</Menu.Item>}
              {onMoveToProject && <Menu.Item nativeButton render={item} onClick={onMoveToProject.run}>{onMoveToProject.label}</Menu.Item>}
              {onProjectSettings && <Menu.Item nativeButton render={item} onClick={onProjectSettings}>{m.sidebar_project_settings()}</Menu.Item>}
              {onTurnOnStatus && <Menu.Item nativeButton render={item} onClick={onTurnOnStatus}>{m.status_report_turn_on()}</Menu.Item>}
              <Menu.Separator className="my-1 border-t border-border" />
              <Menu.Item nativeButton render={<MenuItem size="compact" danger className="data-highlighted:bg-surface" />} onClick={onDelete}>{m.chat_delete_forever()}</Menu.Item>
              <Menu.Item nativeButton render={item} onClick={onSetArchived}>{archiveLabel}</Menu.Item>
            </Menu.Popup>
          </Menu.Positioner>
        </Menu.Portal>
      </Menu.Root>
    </DirectionProvider>
  );
}

export interface SidebarActions {
  toggleProjectCollapsed: (project: Project, machine: string | null) => void;
  pinProject: (project: Project, machine: string | null) => void;
  projectRemoved: (project: Project, machine: string | null) => void;
  newProjectChat: (project: Project, machine: string | null) => void;
  openProjectSettings: (project: Project, machine: string | null) => void;
  openSession: (session: ChatSession, project: Project, machine: string | null) => void;
  openExperiment: (session: ChatSession, projectId: string, experimentId: string, machine: string | null) => void;
  openChatProjectSettings: (project: Project, machine: string | null) => void;
  rename: (session: ChatSession, title: string, machine: string | null) => void;
  setArchived: (session: ChatSession, archived: boolean, working: boolean, machine: string | null) => void;
  markBelowDone: (session: ChatSession, machine: string | null) => void;
  markIdleDone: () => Promise<void>;
  moveToProject: (session: ChatSession, project: Project, machine: string | null) => void;
  remove: (session: ChatSession, machine: string | null) => void;
}

export const SidebarProjectCard = memo(({
  actions,
  project,
  machine = null,
  ...card
}: Omit<React.ComponentProps<typeof ProjectInfoCard>, "onToggleCollapsed" | "onPin" | "onRemoved" | "onNewChat" | "onOpenSettings"> & {
  actions: React.RefObject<SidebarActions>;
  machine?: string | null;
}) => {
  useLocale();
  return (
    <ProjectInfoCard
      {...card}
      project={project}
      onToggleCollapsed={() => actions.current.toggleProjectCollapsed(project, machine)}
      onPin={() => actions.current.pinProject(project, machine)}
      onRemoved={() => actions.current.projectRemoved(project, machine)}
      onNewChat={() => actions.current.newProjectChat(project, machine)}
      onOpenSettings={() => actions.current.openProjectSettings(project, machine)}
    />
  );
});

export function MachineStatusRow({ index, machine, error }: { index: number; machine: SidebarMachine; error: string }) {
  const name = useMachines().machineName(machine.host ?? "local");
  return (
    <div data-index={index} className="flex h-8.5 items-center gap-2 rounded-md px-2.25 text-sm text-subtext">
      <MachineIcon workspace={machine.workspace} host={name} size="xs" fallback={<Server size={14} className="shrink-0" aria-hidden="true" />} />
      <span dir="auto" className="min-w-0 truncate text-text">{name}</span>
      <Tooltip content={error} className="min-w-0 truncate text-xs">{m.sidebar_machine_chats_unavailable()}</Tooltip>
      <span className="flex-1" />
      <Button size="small" className="shrink-0" onClick={machine.retry}>{m.app_retry()}</Button>
    </div>
  );
}

export const SidebarSessionRow = memo(({
  actions,
  project,
  markBelowDone,
  machine,
  ...row
}: Omit<React.ComponentProps<typeof SessionRow>, "onOpen" | "onOpenExperiment" | "onRename" | "onSetArchived" | "onMarkBelowDone" | "onMoveToProject" | "onDelete" | "onProjectSettings" | "unread" | "modelName" | "harnessLogo"> & {
  actions: React.RefObject<SidebarActions>;
  project: Project;
  markBelowDone: boolean;
  machine: string | null;
}) => {
  useLocale();
  const { session } = row;
  const { unread, queries } = useWorkspace();
  const subscribeUnread = useCallback((listener: () => void) => unread.subscribe(listener), [unread]);
  const unreadIds = useSyncExternalStore(subscribeUnread, unread.get, unread.get);
  const { data: harnesses = EMPTY_HARNESSES } = useQuery(queries.getHarnessesQuery());
  const modelName = useModelName();
  const harness = sessionAcpHarness(session, selectionHarness(harnesses, session));
  const model = harness?.models.find((entry) => entry.id === session.model);
  const working = row.variant !== "list" && chatStatusWorking(chatStatus(session, row.busy, row.waiting, row.runs, row.swarm));
  return (
    <SessionRow
      {...row}
      project={project}
      unread={unreadIds.has(session.id)}
      harnessLogo={harness?.logo}
      modelName={modelName(session) ?? (model ? harnessModelLabel(model) : session.model)}
      onOpen={() => actions.current.openSession(session, project, machine)}
      onOpenExperiment={(projectId, experimentId) => actions.current.openExperiment(session, projectId, experimentId, machine)}
      onRename={(title) => actions.current.rename(session, title, machine)}
      onSetArchived={(archived) => actions.current.setArchived(session, archived, working, machine)}
      onMarkBelowDone={markBelowDone ? () => actions.current.markBelowDone(session, machine) : undefined}
      onMoveToProject={session.pendingProject ? undefined : {
        label: project.scratch ? m.create_project_menu() : m.create_project_move_menu(),
        run: () => actions.current.moveToProject(session, project, machine),
      }}
      onDelete={() => actions.current.remove(session, machine)}
      onProjectSettings={() => actions.current.openChatProjectSettings(project, machine)}
    />
  );
});

export const EMPTY_HARNESSES: Harness[] = [];
