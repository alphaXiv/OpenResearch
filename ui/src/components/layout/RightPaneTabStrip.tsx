import { useSyncExternalStore, type ComponentProps } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChartLine, ChartSpline, FileCode, FlaskConical, FolderOpen, MessagesSquare, Package, ScrollText, Terminal, Users } from "lucide-react";
import type { ChatSession } from "@/api/api";
import type { LocalExperiment } from "@/api/api.gen";
import { spawnRowTitle } from "@/components/chat/SubagentTranscript";
import { AgentShapeMark } from "@/components/swarm/AgentShapeMark";
import { SwarmIcon } from "@/components/swarm/SwarmIcon";
import type { SwarmTab } from "@/hooks/useSwarmTabs";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { findPartById } from "@/utils/chat/findPartById";
import { type FileBufferSession, isDirtyFileBuffer } from "@/utils/files/fileSync";
import { tabJumpHotkeys } from "@/utils/hotkeys";
import { asAgentShape, memberToneClasses } from "@/utils/swarmConfig";
import { rightTabKey, type ContentTab, type FileViewDef, type RightTab, type SubagentViewDef } from "@/utils/workspaceTabs";
import { ClosableTab } from "./ClosableTab";
import { TabStrip } from "./TabStrip";

export function RightPaneTabStrip({ activeTabKey, shownSwarmTabs, onSelectSwarmTab, onCloseSwarmTab, visibleRightTabs, previewTab, sessions, experiments, getFileBufferSession, onSelect, onPromote, onClose }: {
  activeTabKey: string;
  shownSwarmTabs: SwarmTab[];
  onSelectSwarmTab: (key: string) => void;
  onCloseSwarmTab: (swarmId: string, key: string) => void;
  visibleRightTabs: RightTab[];
  previewTab: RightTab | null;
  sessions: ChatSession[] | undefined;
  experiments: LocalExperiment[];
  getFileBufferSession: (tab: FileViewDef) => FileBufferSession;
  onSelect: (tab: RightTab) => void;
  onPromote: (tab: RightTab) => void;
  onClose: (tab: RightTab) => void;
}) {
  const homeTabs = {
    files: { label: m.app_files(), icon: FolderOpen },
    terminal: { label: m.workspace_terminal(), icon: Terminal },
    artifacts: { label: m.app_artifacts(), icon: Package },
    experiments: { label: m.app_progress(), icon: FlaskConical },
  };
  const isActiveTab = (tab: RightTab) => activeTabKey === rightTabKey(tab);
  const isPreviewTab = (tab: RightTab) =>
    previewTab !== null && rightTabKey(previewTab) === rightTabKey(tab);
  const tabShortcut = (tab: RightTab) => {
    const index = visibleRightTabs.findIndex((item) => rightTabKey(item) === rightTabKey(tab));
    return tabJumpHotkeys[index]?.hotkey;
  };
  const renderContentTab = (tab: ContentTab) => {
    if ("path" in tab) {
      return (
        <FileClosableTab
          shortcut={tabShortcut(tab)}
          key={rightTabKey(tab)}
          bufferSession={getFileBufferSession(tab)}
          active={isActiveTab(tab)}
          label={tab.path.split("/").pop() || tab.path}
          icon={<FileCode size={12} className="shrink-0" />}
          preview={isPreviewTab(tab)}
          onSelect={() => onSelect(tab)}
          onPromote={() => onPromote(tab)}
          onClose={() => onClose(tab)}
        />
      );
    }
    if ("id" in tab) {
      const experiment = experiments.find((item) => item.id === tab.id);
      return (
        <ClosableTab
          shortcut={tabShortcut(tab)}
          key={rightTabKey(tab)}
          active={isActiveTab(tab)}
          label={experiment ? experiment.title || experiment.slug : "…"}
          icon={
            tab.view === "overview" ? (
              <ChartSpline size={12} className="shrink-0" />
            ) : tab.view === "trackio" ? (
              <ChartLine size={12} className="shrink-0" />
            ) : (
              <Terminal size={12} className="shrink-0" />
            )
          }
          preview={isPreviewTab(tab)}
          onSelect={() => onSelect(tab)}
          onPromote={() => onPromote(tab)}
          onClose={() => onClose(tab)}
        />
      );
    }
    if ("kind" in tab && tab.kind === "plan") {
      return (
        <ClosableTab
          shortcut={tabShortcut(tab)}
          key={rightTabKey(tab)}
          active={isActiveTab(tab)}
          label={m.chat_plan()}
          icon={<ScrollText size={12} className="shrink-0" />}
          preview={isPreviewTab(tab)}
          onSelect={() => onSelect(tab)}
          onPromote={() => onPromote(tab)}
          onClose={() => onClose(tab)}
        />
      );
    }
    if ("kind" in tab && tab.kind === "side") {
      const session = sessions?.find((item) => item.id === tab.sessionId);
      return (
        <ClosableTab
          shortcut={tabShortcut(tab)}
          key={rightTabKey(tab)}
          active={isActiveTab(tab)}
          label={session?.title?.trim() || m.side_chat_open()}
          shimmer={session?.busy ?? false}
          icon={<MessagesSquare size={12} className="shrink-0" />}
          preview={isPreviewTab(tab)}
          onSelect={() => onSelect(tab)}
          onPromote={() => onPromote(tab)}
          onClose={() => onClose(tab)}
        />
      );
    }
    if ("kind" in tab) {
      return (
        <SubagentClosableTab
          tab={tab}
          shortcut={tabShortcut(tab)}
          key={rightTabKey(tab)}
          active={isActiveTab(tab)}
          icon={<Users size={12} className="shrink-0" />}
          preview={isPreviewTab(tab)}
          onSelect={() => onSelect(tab)}
          onPromote={() => onPromote(tab)}
          onClose={() => onClose(tab)}
        />
      );
    }
    const experiment = experiments.find((item) => item.id === tab.experimentId);
    return (
      <ClosableTab
        shortcut={tabShortcut(tab)}
        key={rightTabKey(tab)}
        active={isActiveTab(tab)}
        label={experiment?.slug ?? tab.branch}
        icon={<FolderOpen size={12} className="shrink-0" />}
        preview={isPreviewTab(tab)}
        onSelect={() => onSelect(tab)}
        onPromote={() => onPromote(tab)}
        onClose={() => onClose(tab)}
      />
    );
  };

  return (
    <TabStrip activeKey={activeTabKey}>
      {shownSwarmTabs.map(({ key, swarmId, member }) => {
        const session = member ? sessions?.find((item) => item.id === member.sessionId) : undefined;
        return (
          <ClosableTab
            key={key}
            active={activeTabKey === key}
            label={member ? member.name : m.swarm_board_tab()}
            shimmer={member ? (session?.busy ?? member.busy) : false}
            icon={member
              ? <AgentShapeMark shape={asAgentShape(member.shape)} size={12} className={memberToneClasses(member.tone).toneClass} />
              : <SwarmIcon size={12} className="shrink-0 text-accent-teal" />}
            onSelect={() => onSelectSwarmTab(key)}
            onClose={() => onCloseSwarmTab(swarmId, key)}
          />
        );
      })}
      {visibleRightTabs.map((tab) => {
        if (typeof tab !== "string") return renderContentTab(tab);
        const home = homeTabs[tab];
        const Icon = home.icon;
        return <ClosableTab key={tab} shortcut={tabShortcut(tab)} active={isActiveTab(tab)} label={home.label}
          icon={<Icon size={12} className="shrink-0" />}
          onSelect={() => onSelect(tab)} onClose={() => onClose(tab)} />;
      })}
    </TabStrip>
  );
}

function FileClosableTab({
  bufferSession,
  ...props
}: Omit<ComponentProps<typeof ClosableTab>, "dirty"> & {
  bufferSession: FileBufferSession;
}) {
  useSyncExternalStore(bufferSession.subscribe, bufferSession.getRevision);
  const snapshot = bufferSession.getSnapshot();
  const dirty = snapshot !== null && isDirtyFileBuffer(snapshot);
  return <ClosableTab {...props} dirty={dirty} />;
}

function SubagentClosableTab({ tab, ...props }: Omit<ComponentProps<typeof ClosableTab>, "label" | "shimmer"> & { tab: SubagentViewDef }) {
  const { getChatMessagesQuery } = useWorkspace().queries;
  const { data: spawn } = useQuery({
    ...getChatMessagesQuery(tab.sessionId),
    select: ({ messages }) => {
      const part = findPartById(messages.flatMap((message) => message.parts), tab.spawnPartId);
      return part && { label: spawnRowTitle(part), running: part.state?.status === "running" };
    },
  });
  return <ClosableTab {...props} label={spawn?.label ?? tab.label ?? m.app_subagent()} shimmer={spawn?.running} />;
}
