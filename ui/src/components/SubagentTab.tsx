import { useWorkspace } from "../workspace";
import { useQuery } from "@tanstack/react-query";

import { m } from "../paraglide/messages.js";
import { useEffect, useLayoutEffect, useMemo, useRef } from "react";

import { agentTranscript } from "../chatRendering";

import { findPartById } from "./chat/ToolRows";
import { SubagentTranscript } from "./chat/SubagentTranscript";
import type { TabOpenIntent } from "../tabPreview";
import { ChatImageScope } from "./Md";
import { TabBody } from "./layout/TabBody";

const PANE_CONTENT_CLASS_NAME = [
  "pane-content flex-1 min-h-0 relative subagent-tab-content overflow-y-auto [overflow-anchor:none]",
  "bg-background py-8 px-4",
].join(" ");

export function SubagentTab({
  projectId,
  sessionId,
  spawnPartId,
  expansionState,
  searchQuery,
  searchNonce,
  searchPartId,
  onOpenFile,
  onOpenRun,
  runExperimentName,
  onOpenExperiment,
  experimentName,
  onOpenSubagent,
}: {
  projectId: string;
  sessionId: string;
  spawnPartId: string;
  expansionState: Map<string, boolean>;
  searchQuery?: string;
  searchNonce?: number;
  searchPartId?: string;
  onOpenFile?: (
    path: string,
    line: number | undefined,
    exp: string | undefined,
    ref: string | undefined,
    intent: TabOpenIntent,
  ) => void;
  onOpenRun?: (runId: string, intent: TabOpenIntent) => void;
  runExperimentName?: (runId: string) => string;
  onOpenExperiment?: (experimentId: string, intent: TabOpenIntent) => void;
  experimentName?: (experimentId: string) => string;
  onOpenSubagent?: (
    spawnPartId: string,
    label: string | undefined,
    intent: TabOpenIntent,
  ) => void;
}) {
  const { getChatMessagesQuery } = useWorkspace().queries;
  const { workspaceKey } = useWorkspace();
  const { getSubagentTranscript } = useWorkspace().api;

  const query = useQuery(getChatMessagesQuery(sessionId));
  const messages = useMemo(() => query.data?.messages ?? (query.isError ? [] : null), [query.data?.messages, query.isError]);
  const selectedSpawn = useMemo(() => agentTranscript(messages ?? [], spawnPartId), [messages, spawnPartId]);
  const messageId = useMemo(() => messages?.find((message) => findPartById(message.parts, spawnPartId))?.id, [messages, spawnPartId]);
  const native = selectedSpawn?.state?.input?.nativeTranscript ?? null;
  const opencode = selectedSpawn?.state?.output?.match(/\(sessionID: (ses_\w+)\)/)?.[1] ?? null;
  const nativeTranscript = useQuery({
    queryKey: workspaceKey("getSubagentTranscript", sessionId, spawnPartId, native, opencode, messageId),
    queryFn: ({ signal }) => getSubagentTranscript(sessionId, spawnPartId, messageId, signal),
    enabled: messages !== null && (!selectedSpawn || Boolean(native || opencode)),
    refetchInterval: (query) => query.state.data?.state?.status === "running" ? 1500 : false,
    refetchIntervalInBackground: true,
    refetchOnMount: "always",
  });
  const loading = messages === null || nativeTranscript.isLoading;
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const innerRef = useRef<HTMLDivElement | null>(null);
  const stickToBottom = useRef(true);

  useLayoutEffect(() => {
    stickToBottom.current = true;
    const el = scrollRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [sessionId, spawnPartId]);

  useLayoutEffect(() => { if (searchQuery) stickToBottom.current = false; }, [searchQuery, searchNonce]);

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (el && stickToBottom.current) el.scrollTop = el.scrollHeight;
  }, [messages, nativeTranscript.data]);

  useEffect(() => {
    const el = scrollRef.current;
    const inner = innerRef.current;
    if (!el || !inner) return;
    const ro = new ResizeObserver(() => {
      if (stickToBottom.current) el.scrollTop = el.scrollHeight;
    });
    ro.observe(inner);
    ro.observe(el);
    return () => ro.disconnect();
  }, [loading]);

  if (loading) {
    return (
      <TabBody>
        <div className={PANE_CONTENT_CLASS_NAME}>
          <div className="subagent-empty p-1 text-sm text-muted">{m.subagent_tab_loading()}</div>
        </div>
      </TabBody>
    );
  }

  const spawn = nativeTranscript.data ?? selectedSpawn;

  return (
    <TabBody>
      <div
        className={PANE_CONTENT_CLASS_NAME}
        ref={scrollRef}
        onScroll={(e) => {
          const el = e.currentTarget;
          stickToBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
        }}
      >
        <div ref={innerRef}>
          {spawn ? (
            <ChatImageScope projectId={projectId} sessionId={sessionId}>
              <SubagentTranscript
                spawn={spawn}
                expansionState={expansionState}
                searchQuery={searchQuery}
                searchNonce={searchNonce}
                searchPartId={searchPartId}
                onOpenFile={onOpenFile}
                onOpenRun={onOpenRun}
                runExperimentName={runExperimentName}
                onOpenExperiment={onOpenExperiment}
                experimentName={experimentName}
                onOpenSubagent={onOpenSubagent}
              />
            </ChatImageScope>
          ) : (
            <div className="subagent-empty p-1 text-sm text-muted">{m.subagent_tab_this_sub_agent_is_no_longer_available()}</div>
          )}
        </div>
      </div>
    </TabBody>
  );
}
