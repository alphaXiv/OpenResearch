import { useCallback, useContext, useImperativeHandle, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import { flushSync } from "react-dom";
import { defaultRangeExtractor, useVirtualizer } from "@tanstack/react-virtual";
import { useQueries } from "@tanstack/react-query";
import { Menu } from "@base-ui/react/menu";
import { ChevronRight, Users } from "lucide-react";

import type { ChatMessage, ChatPart, ChatSession } from "../api";
import { agentStatuses, agentThreadIds, ownTranscript } from "../chatRendering";
import { delegateModelLabel, delegateStatus, mainChatId, type DelegateStatus } from "../delegates";
import { autoDir, fmtNumber } from "../i18n";
import { m } from "../paraglide/messages.js";
import { useWorkspace } from "../workspace";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { spawnRowTitle } from "./chat/SubagentTranscript";
import { isSpawnPart } from "./chat/ToolRows";
import { delegateStatusColor, delegateStatusLabel } from "./DelegateCard";
import { HarnessLogo } from "./HarnessLogo";
import { useModelName } from "./pickerAgents";
import { MENU_POPUP, MenuItem, Spinner, Tooltip } from "./ui";
import { cn } from "./ui/cn";

const VIRTUAL_THRESHOLD = 24;
const STATUS_ORDER: Record<DelegateStatus, number> = { asking: 0, approval: 0, running: 1, failed: 2, stopped: 2, finished: 3 };

type NativeSubagent = { partId: string; label: string; state: string | undefined; startedAt: number; transcript: ReturnType<typeof ownTranscript> };

function nativeSubagents(messages: ChatMessage[]): NativeSubagent[] {
  const threads = new Set<string>();
  const found: NativeSubagent[] = [];
  const visit = (part: ChatPart, startedAt: number) => {
    if (isSpawnPart(part)) {
      const tool = part.state?.input?.tool;
      const ids = agentThreadIds(part);
      const known = ids.length ? ids.every((id) => threads.has(id)) : typeof tool === "string" && tool !== "spawnAgent";
      for (const id of ids) threads.add(id);
      if (!known) {
        found.push({ partId: part.id, label: spawnRowTitle(part), state: part.state?.status, startedAt, transcript: ownTranscript(part) });
      }
    }
    for (const child of part.children ?? []) visit(child, startedAt);
  };
  for (const message of messages) for (const part of message.parts) visit(part, message.createdAt);
  if (found.length) {
    const status = agentStatuses(messages, found.map((row) => row.partId));
    for (const row of found) row.state = status(row.partId);
  }
  return found;
}

const selectNativeSubagents = (data: { messages: ChatMessage[] }) => nativeSubagents(data.messages);

export function SubagentMenu({ sessionId, sessions, onOpenChat, onOpenSubagent }: {
  sessionId: string;
  sessions: ChatSession[];
  onOpenChat: (sessionId: string) => void;
  onOpenSubagent: (sessionId: string, spawnPartId: string, label: string) => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const trigger = useRef<HTMLButtonElement>(null);
  const navigate = useRef<((event: KeyboardEvent) => void) | null>(null);
  const { getChatMessagesQuery, getSubagentTranscriptQuery } = useWorkspace().queries;
  const modelName = useModelName();

  const chats = sessions.filter((session) => mainChatId(sessions, session.id) === sessionId);
  const transcripts = useQueries({
    queries: chats.map((chat) => ({ ...getChatMessagesQuery(chat.id), refetchOnMount: true, select: selectNativeSubagents })),
  });
  const native = chats.flatMap((chat, index) => (transcripts[index]?.data ?? []).map((agent) => ({ chat, agent })));
  const snapshots = useQueries({
    queries: native.map(({ chat, agent }) => ({
      ...getSubagentTranscriptQuery(chat.id, agent.partId, agent.transcript),
      enabled: agent.state !== "error" && Boolean(agent.transcript.native || agent.transcript.opencode),
    })),
  });

  const rows = [
    ...chats.filter((chat) => chat.delegate).map((chat) => {
      const status: DelegateStatus | null = delegateStatus(chat, sessions);
      return {
        key: chat.id, chat, status, unknown: false, startedAt: chat.createdAt,
        title: chat.title?.trim() || delegateModelLabel(chat, modelName),
        select: () => onOpenChat(chat.id),
      };
    }),
    ...native.map(({ chat, agent }, index) => {
      const { data, isError, isLoading } = snapshots[index];
      const state = data?.state?.status ?? agent.state;
      const status: DelegateStatus | null = isLoading || isError ? null
        : state === "error" ? "failed"
          : state === "completed" ? "finished"
            : data || chat.busy ? "running" : "stopped";
      return {
        key: `${chat.id}:${agent.partId}`, chat, status, unknown: isError, startedAt: agent.startedAt, title: agent.label,
        select: () => onOpenSubagent(chat.id, agent.partId, agent.label),
      };
    }),
  ].sort((a, b) => (a.status ? STATUS_ORDER[a.status] : 1) - (b.status ? STATUS_ORDER[b.status] : 1) || b.startedAt - a.startedAt);
  const error = [...transcripts, ...snapshots].find((query) => query.error)?.error;
  if (rows.length === 0 && !error) return null;

  const label = m.workspace_subagents();
  const item = <MenuItem className="data-highlighted:bg-surface data-popup-open:bg-surface" />;
  return (
    <Menu.SubmenuRoot highlightItemOnHover={rows.length <= VIRTUAL_THRESHOLD}>
      <Menu.SubmenuTrigger ref={trigger} onKeyDownCapture={(event) => navigate.current?.(event)} nativeButton delay={0} label={label} render={item}>
        <span className="flex min-w-0 items-center gap-3"><Users size={16} className="shrink-0" aria-hidden="true" /><span className="truncate">{label}</span></span>
        <span className="flex shrink-0 items-center gap-1 text-xs tabular-nums text-subtext">
          {fmtNumber(rows.length)}
          <ChevronRight size={14} aria-hidden="true" className="rtl:rotate-180" />
        </span>
      </Menu.SubmenuTrigger>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-70" alignOffset={-6} collisionPadding={8} positionMethod="fixed">
          <SubagentPopup rows={rows} trigger={trigger} navigate={navigate}>
            {error && <div role="alert" className="px-2 py-1.5 text-sm text-accent-red">{m.workspace_subagents_failed({ error: error.message })}</div>}
          </SubagentPopup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.SubmenuRoot>
  );
}

type AgentRow = {
  key: string;
  chat: ChatSession;
  status: DelegateStatus | null;
  unknown: boolean;
  title: string;
  select: () => void;
};

function SubagentPopup({ rows, trigger, navigate, children }: {
  rows: AgentRow[];
  trigger: RefObject<HTMLButtonElement | null>;
  navigate: RefObject<((event: KeyboardEvent) => void) | null>;
  children: ReactNode;
}) {
  const popup = useRef<HTMLDivElement>(null);
  const [focused, setFocused] = useState<string | null>(null);
  const selected = rows.findIndex((row) => row.key === focused);
  const pointer = useRef<{ x: number; y: number } | null>(null);
  const search = useRef({ text: "", start: 0, at: 0 });
  const virtual = rows.length > VIRTUAL_THRESHOLD;
  const list = useVirtualizer({
    count: rows.length,
    getScrollElement: () => popup.current,
    getItemKey: useCallback((index: number) => rows[index].key, [rows]),
    estimateSize: () => 32,
    initialRect: { width: 320, height: 384 },
    initialOffset: () => popup.current?.scrollTop ?? 0,
    overscan: 6,
    rangeExtractor: (range) => {
      if (!virtual) return rows.map((_, index) => index);
      const indices = defaultRangeExtractor(range);
      if (indices[0] !== 0) indices.unshift(0);
      if (selected >= 0 && !indices.includes(selected)) indices.push(selected);
      return indices.sort((a, b) => a - b);
    },
  });
  const move = (event: KeyboardEvent) => {
    if (!virtual || event.nativeEvent.isComposing || !popup.current) return;
    const source = event.target instanceof HTMLElement ? event.target.closest("[aria-posinset]") : null;
    const index = source ? Number(source.getAttribute("aria-posinset")) - 1 : -1;
    const { key } = event;
    const lookup = search.current;
    const now = performance.now();
    if (now - lookup.at > 500) lookup.text = "";
    const typing = key.length === 1 && !event.metaKey && !event.altKey && !event.ctrlKey;
    if (event.currentTarget === trigger.current && !typing) return;
    let next = -1;
    if (key === "Home") next = 0;
    else if (key === "End") next = rows.length - 1;
    else if (key === "ArrowDown") next = (index + 1) % rows.length;
    else if (key === "ArrowUp") next = index <= 0 ? rows.length - 1 : index - 1;
    else if (typing && (key !== " " || lookup.text)) {
      const letter = key.toLowerCase();
      const cycle = lookup.text.toLowerCase() === letter && !rows.some((row) => row.title.toLowerCase().startsWith(letter + letter));
      if (!lookup.text || cycle) {
        lookup.start = index + 1;
        lookup.text = "";
      }
      lookup.text += key;
      const prefix = lookup.text.toLowerCase();
      lookup.at = now;
      for (let offset = 0; offset < rows.length; offset++) {
        const candidate = (lookup.start + offset) % rows.length;
        if (rows[candidate].title.toLowerCase().startsWith(prefix)) {
          next = candidate;
          break;
        }
      }
      if (next < 0) lookup.text = "";
    } else return;
    event.preventDefault();
    event.stopPropagation();
    if (!typing) lookup.text = "";
    if (next < 0) return;
    flushSync(() => setFocused(rows[next].key));
    const target = popup.current.querySelector<HTMLElement>(`[aria-posinset="${next + 1}"]`);
    target?.focus({ preventScroll: true });
    target?.scrollIntoView({ block: "nearest" });
  };
  useImperativeHandle(navigate, () => move);
  const renderRow = (index: number) => {
    const { key, chat, status, unknown, title, select } = rows[index];
    return (
      <Tooltip key={key} interactive content={autoDir(title)} side="top" className="flex w-full cursor-default">
        <Menu.Item
          nativeButton label={title} onClick={select}
          render={<MenuItem className="data-highlighted:bg-surface" data-highlighted={focused === key ? "" : undefined} tabIndex={focused === key ? 0 : -1} />}
          aria-posinset={index + 1} aria-setsize={rows.length}
          onFocus={() => setFocused(key)}
          onBlur={() => setFocused((current) => current === key ? null : current)}
        >
          <span className="flex min-w-0 items-center gap-2">
            <span className="shrink-0"><HarnessLogo harness={chat.harness} size={14} /></span>
            <span className="truncate">{title}</span>
          </span>
          <span className={cn("flex shrink-0 items-center gap-1.5 text-xs", status ? delegateStatusColor(status) : "text-subtext")}>
            {(status === "running" || !status && !unknown) && <Spinner />}
            {status ? delegateStatusLabel(status) : unknown && m.settings_page_unknown()}
          </span>
        </Menu.Item>
      </Tooltip>
    );
  };
  return (
    <Menu.Popup
      ref={popup}
      finalFocus={(type) => type === "keyboard" ? trigger.current : false}
      aria-label={m.workspace_subagents()}
      className={cn(MENU_POPUP, "w-80 max-w-(--available-width) max-h-[min(384px,var(--available-height))] p-1.5")}
      onKeyDownCapture={move}
      onMouseMove={({ target, currentTarget, clientX, clientY }) => {
        if (!virtual || !(target instanceof Element)) return;
        if (pointer.current?.x === clientX && pointer.current.y === clientY) return;
        pointer.current = { x: clientX, y: clientY };
        const row = target.closest<HTMLElement>("[aria-posinset]");
        (row ?? currentTarget).focus({ preventScroll: true });
      }}
    >
      <div className="relative" style={{ height: list.getTotalSize() }}>
        {list.getVirtualItems().map(({ index, start }) => (
          <div key={rows[index].key} ref={list.measureElement} data-index={index} className="absolute start-0 w-full" style={{ top: start }}>
            {renderRow(index)}
          </div>
        ))}
      </div>
      {children}
    </Menu.Popup>
  );
}
