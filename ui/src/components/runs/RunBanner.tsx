import { useQuery } from "@tanstack/react-query";
import { RefreshCw } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import type { Run, SwarmMember } from "@/api/api";
import type { RunBannerLevel } from "@/api/api.gen";
import { hostForRun } from "@/queries/engineHosts";
import { m } from "@/paraglide/messages.js";
import { mutUpdateUiState } from "@/mutations/settings";
import { runActive } from "@/utils/runs/runDisplay";
import { plainSentence } from "@/utils/runs/monitor/format";
import { runModel, statedFlag, type RunModel } from "@/utils/runs/monitor/model";
import { shortLabels, summarize } from "@/utils/runs/monitor/summary";
import type { ShownRun } from "@/api/runMonitorTypes";
import type { TabOpenIntent } from "@/utils/tabPreview";
import type { LogSeek } from "@/api/logWindow";
import { useWorkspace } from "@/hooks/useWorkspace";
import { Button } from "@/components/ui";
import type { RunLabel } from "./RunLine";
import { RunStrip } from "./RunStrip";
import { RunSummary } from "./RunSummary";
import { useRunMonitors } from "@/hooks/useRunMonitor";

type OpenRun = (runId: string, intent: TabOpenIntent, seek?: LogSeek) => void;

const ANNOUNCED_MS = 2_000;

type Announced = { tone: string; words: string; stale: string | null; waiting: string | null };

function useAnnouncement(models: RunModel[], names: string[] | null): string {
  const seen = useRef<Map<string, Announced> | null>(null);
  const [announcement, setAnnouncement] = useState("");
  useEffect(() => {
    const first = seen.current === null;
    const previous = seen.current ?? new Map<string, Announced>();
    const news: string[] = [];
    for (const [index, model] of models.entries()) {
      const before = previous.get(model.run.id);
      const prefix = names ? `${names[index]}: ` : "";
      const stale = model.stale?.state ?? null;
      const change = model.sentence.key === "end:done" ? "" : `${model.status}. `;
      const text = plainSentence([model.sentence.text, !model.live && model.sentence.watcher ? model.eta : ""].filter(Boolean).join(" · "));
      if (first) continue;
      if (!before || before.tone !== model.tone) news.push(`${prefix}${change}${text}`);
      else if (before.words !== model.sentence.key || (before.stale && !stale)) news.push(prefix + text);
      if (model.stale && before?.stale !== stale) {
        const punctuation = /[.。۔।][\u2066-\u2069]*$/u.test(model.stale.why) ? "" : ".";
        const age = model.stale.age ? ` ${model.stale.age}.` : "";
        news.push(`${prefix}${model.stale.why}${punctuation}${age}`);
      }
      if (model.needsChoice && before?.waiting !== model.flag?.id) news.push(`${prefix}${m.chat_run_needs_attention()}.`);
    }
    seen.current = new Map(models.map((model) => [model.run.id, {
      tone: model.tone,
      words: model.sentence.key,
      stale: model.stale?.state ?? null,
      waiting: model.needsChoice ? model.flag?.id ?? null : null,
    }]));
    const left = [...previous.keys()].some((id) => !seen.current?.has(id));
    if (news.length > 0) setAnnouncement(news.join(" "));
    else if (left) setAnnouncement("");
  }, [models, names]);
  useEffect(() => {
    if (!announcement) return undefined;
    const timer = window.setTimeout(() => setAnnouncement(""), ANNOUNCED_MS);
    return () => window.clearTimeout(timer);
  }, [announcement]);
  return announcement;
}

export function RunBanner({ sessionId, agent, members = [], onOpenRun, onOpenRunPage }: {
  sessionId: string;
  agent: string;
  members?: readonly SwarmMember[];
  onOpenRun?: OpenRun;
  onOpenRunPage?: (run: Run, intent: TabOpenIntent) => void;
}) {
  const workspace = useWorkspace();
  const { getUiStateQuery, getRunMonitorQuery, listChatShownRunsQuery, useEngineHosts } = workspace.queries;
  const list = useQuery(listChatShownRunsQuery());
  const memberNames = new Map(members.map((member) => [member.sessionId, member.name]));
  const listFailed = list.isError || list.data?.failedSessions?.some((id) => id === sessionId || memberNames.has(id));
  const preference = useQuery(getUiStateQuery());
  const remembered = preference.data?.runBanner ?? "strip";
  const hosts = useEngineHosts();
  const section = useRef<HTMLElement>(null);
  const refocus = useRef<string | null>(null);
  const [level, setLevel] = useState<RunBannerLevel | null>(null);
  const collapseKey = `run-cards:${workspace.storageScope}:${sessionId}`;
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => {
    try {
      const stored: unknown = JSON.parse(sessionStorage.getItem(collapseKey) ?? "[]");
      if (Array.isArray(stored)) return new Set(stored.filter((id: unknown): id is string => typeof id === "string"));
    } catch {}
    return new Set();
  });
  const [listed, setListed] = useState<boolean | null>(null);
  const [now, setNow] = useState(Date.now);
  const [visible, setVisible] = useState<ReadonlySet<string>>(() => new Set());

  const byRun = new Map<string, ShownRun>();
  for (const item of list.data?.runs ?? []) {
    if (item.sessionId === sessionId) byRun.set(item.run.id, item);
  }
  for (const item of list.data?.runs ?? []) {
    const launchedHere = item.sessionId === item.run.chatSessionId;
    if (launchedHere && memberNames.has(item.sessionId) && runActive(item.run.status) && !byRun.has(item.run.id)) byRun.set(item.run.id, item);
  }
  const runs = [...byRun.values()].sort((a, b) => a.run.createdAt - b.run.createdAt);
  const owners = runs.map(({ run }) => run.chatSessionId ? memberNames.get(run.chatSessionId) ?? null : null);
  const withOwner = (index: number, text: string) => owners[index] ? `@${owners[index]} ${text}` : text;
  const shown = list.data?.source === "shown";
  const single = runs.length === 1 && owners[0] === null;
  const live = runs.some((item) => runActive(item.run.status));
  const waiting = runs.filter((item) => {
    const cached = shown && item.run.monitor ? workspace.queryClient.getQueryData(getRunMonitorQuery(item.run.id).queryKey) ?? null : null;
    const flag = statedFlag(item.run, cached);
    return flag?.state === "waiting";
  }).map((item) => item.run.id);
  const singleLevel = level ?? (waiting.length > 0 ? "strip" : remembered);
  const rows = listed ?? (waiting.length > 0 || remembered === "strip");
  const isOpen = (id: string) => !collapsed.has(id) && (!single || singleLevel === "strip");

  const retryAt = (item: ShownRun) => {
    const host = hostForRun(hosts, item.run);
    return host?.status === "backoff" ? host.nextRetryMs : null;
  };
  const observed = single || rows ? runs.map(({ run }) => run.id).join(" ") : "";
  useLayoutEffect(() => {
    const banner = section.current;
    const inView = new Set<string>();
    if (!banner || !observed) {
      setVisible(inView);
      return undefined;
    }
    const observer = new IntersectionObserver((entries) => {
      for (const { target, isIntersecting } of entries) {
        const id = target.getAttribute("data-run");
        if (!id) continue;
        if (isIntersecting) inView.add(id);
        else inView.delete(id);
      }
      setVisible(new Set(inView));
    });
    if (single) observer.observe(banner);
    else banner.querySelectorAll("[data-run]").forEach((row) => observer.observe(row));
    return () => observer.disconnect();
  }, [observed, single]);

  const monitors = useRunMonitors(runs.map((item) => item.run), (run) =>
    shown && !preference.isPending && (single || rows) && isOpen(run.id) && visible.has(run.id));
  const models = runs.map((item, index) => {
    const read = shown && isOpen(item.run.id) && (single || rows) ? monitors[index] : null;
    return runModel({
      item,
      monitor: read && read.status !== "loading" ? read.data : null,
      monitorFailed: read?.status === "error",
      shown,
      agent: owners[index] ?? (item.run.chatSessionId === sessionId ? agent : m.chat_the_agent()),
      now,
      nextRetryMs: retryAt(item),
    });
  });
  const titles = runs.map((item) => item.experimentName ?? item.experimentSlug ?? item.run.experimentId);
  const named = shortLabels(titles);
  const labels = named.labels.map((label, index) => withOwner(index, label));
  const announcement = useAnnouncement(models, single ? null : titles.map((title, index) => withOwner(index, title)));

  useEffect(() => {
    if (!live) return undefined;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [live]);

  const waitingKey = waiting.join(" ");
  const waitingRef = useRef(waiting);
  waitingRef.current = waiting;
  useEffect(() => {
    if (!waitingKey) return;
    const waiting = waitingRef.current;
    setLevel(null);
    setListed(null);
    setCollapsed((ids) => waiting.some((id) => ids.has(id)) ? new Set([...ids].filter((id) => !waiting.includes(id))) : ids);
  }, [waitingKey]);

  useEffect(() => {
    try {
      if (collapsed.size) sessionStorage.setItem(collapseKey, JSON.stringify([...collapsed]));
      else sessionStorage.removeItem(collapseKey);
    } catch {}
  }, [collapseKey, collapsed]);

  useLayoutEffect(() => {
    const id = refocus.current;
    if (!id) return;
    refocus.current = null;
    section.current?.querySelector<HTMLElement>(`[data-run-toggle="${CSS.escape(id)}"]`)?.focus();
  });

  if (runs.length === 0 && !listFailed) return null;

  function toggle(id: string) {
    refocus.current = id;
    const open = isOpen(id);
    setCollapsed((ids) => {
      const next = new Set(ids);
      if (open) next.add(id);
      else next.delete(id);
      return next;
    });
    if (!single) return;
    const next = open ? "line" : "strip";
    setLevel(next);
    mutUpdateUiState.run(workspace, { runBanner: next });
  }

  function toggleRows() {
    refocus.current = "*";
    setListed(!rows);
    mutUpdateUiState.run(workspace, { runBanner: rows ? "line" : "strip" });
  }

  function onKeyDown(event: KeyboardEvent) {
    if (event.key !== "Escape" || event.defaultPrevented || runs.length === 0) return;
    const row = single ? section.current : event.target instanceof Element ? event.target.closest("[data-run]") : null;
    const id = row?.querySelector<HTMLElement>('[data-run-toggle][aria-expanded="true"]')?.dataset.runToggle;
    const step = id ? () => toggle(id) : !single && rows ? toggleRows : null;
    if (!step) return;
    event.preventDefault();
    event.stopPropagation();
    step();
  }

  const watch = runs.find((item) => item.sessionId === sessionId)?.watch;

  const strip = (model: RunModel, index: number, label?: RunLabel) => {
    const monitor = shown ? monitors[index] : null;
    return (
      <RunStrip
        model={model}
        open={isOpen(model.run.id)}
        monitor={monitor}
        agent={owners[index] ?? (model.run.chatSessionId === sessionId ? agent : null)}
        label={label}
        onToggle={() => toggle(model.run.id)}
        onOpenRun={onOpenRun}
        onOpenRunPage={onOpenRunPage}
      />
    );
  };

  return (
    <section ref={section} data-run={single ? runs[0].run.id : undefined} aria-label={m.run_banner_label()} onKeyDown={onKeyDown}>
      <div role="status" className="sr-only">{announcement}</div>
      {listFailed && (
        <div className="mb-2.5 flex min-h-9 items-center gap-2 rounded-lg border border-border bg-surface py-1 ps-3 pe-1.5 text-sm text-ink-subtext">
          <span role="status" className="min-w-0 flex-1">{m.run_banner_load_failed()}</span>
          <Button size="small" variant="ghost" onClick={() => void list.refetch()}><RefreshCw size={13} />{m.app_retry()}</Button>
        </div>
      )}
      {runs.length === 0 ? null : single ? (
        strip(models[0], 0)
      ) : (
        <div data-run-frame="" className="@container relative mb-2.5 overflow-hidden rounded-lg border border-border bg-surface text-sm text-text">
          <RunSummary models={models} context={named.context} {...summarize(models, { labels, groups: named.groups }, watch, now, rows)} open={rows} onToggle={toggleRows} />
          {rows && (
            <ul role="list" className="m-0 max-h-[35vh] list-none overflow-y-auto overscroll-y-contain p-0">
              {models.map((model, index) => {
                const label = { text: labels[index], title: withOwner(index, titles[index]) };
                return (
                  <li key={model.run.id} data-run={model.run.id} className="border-t border-border-variant">
                    {strip(model, index, label)}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      )}
    </section>
  );
}
