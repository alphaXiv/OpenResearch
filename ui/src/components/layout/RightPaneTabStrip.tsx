import { useSyncExternalStore, type ComponentProps } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChartLine, ChartSpline, FileCode, FlaskConical, FolderOpen, MessagesSquare, Package, ScrollText, Terminal, Users } from "lucide-react";
import { spawnRowTitle } from "@/components/chat/SubagentTranscript";
import { findPartById } from "@/components/chat/ToolRows";
import { AgentShapeMark } from "@/components/swarm/AgentShapeMark";
import { SwarmIcon } from "@/components/swarm/SwarmIcon";
import type { RightPaneTabs } from "@/hooks/useRightPaneTabs";
import type { TaskRoute } from "@/hooks/useTaskRoute";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { isDirtyFileBuffer, type FileBufferSession } from "@/utils/files/fileSync";
import { tabJumpHotkeys } from "@/utils/hotkeys";
import { asAgentShape, memberToneClasses } from "@/utils/swarmConfig";
import { rightTabKey, type RightTab, type SubagentViewDef } from "@/utils/workspaceTabs";
import { ClosableTab } from "./ClosableTab";
import { TabStrip } from "./TabStrip";

const EXPERIMENT_VIEW_ICONS = { overview: ChartSpline, trackio: ChartLine, terminal: Terminal };

export function RightPaneTabStrip({ route: { projectId, sessionsQuery }, tabs }: { route: TaskRoute; tabs: RightPaneTabs }) {
  const { data: experiments } = useQuery(useWorkspace().queries.listExperimentsQuery(projectId));
  const renderTab = (tab: RightTab, index: number) => {
    const key = rightTabKey(tab);
    const common = {
      shortcut: tabJumpHotkeys[index]?.hotkey,
      active: tabs.activeTabKey === key,
      preview: tabs.previewTab !== null && rightTabKey(tabs.previewTab) === key,
      onSelect: () => tabs.selectTab(tab),
      onPromote: () => tabs.promoteTab(tab),
      onClose: () => void tabs.closeTab(tab),
    };
    const icon = (Icon: typeof Terminal) => <Icon size={12} className="shrink-0" />;
    if (tab === "files") return <ClosableTab key={key} {...common} label={m.app_files()} icon={icon(FolderOpen)} />;
    if (tab === "terminal") return <ClosableTab key={key} {...common} label={m.workspace_terminal()} icon={icon(Terminal)} />;
    if (tab === "artifacts") return <ClosableTab key={key} {...common} label={m.app_artifacts()} icon={icon(Package)} />;
    if (tab === "experiments") return <ClosableTab key={key} {...common} label={m.app_progress()} icon={icon(FlaskConical)} />;
    if ("path" in tab) {
      return <FileClosableTab key={key} {...common} bufferSession={tabs.files.bufferOf(tab)} label={tab.path.split("/").pop() || tab.path} icon={icon(FileCode)} />;
    }
    if ("id" in tab) {
      const experiment = experiments?.find((item) => item.id === tab.id);
      return <ClosableTab key={key} {...common} label={experiment ? experiment.title || experiment.slug : "…"} icon={icon(EXPERIMENT_VIEW_ICONS[tab.view])} />;
    }
    if ("code" in tab) {
      const experiment = experiments?.find((item) => item.id === tab.experimentId);
      return <ClosableTab key={key} {...common} label={experiment?.slug ?? tab.branch} icon={icon(FolderOpen)} />;
    }
    if (tab.kind === "plan") return <ClosableTab key={key} {...common} label={m.chat_plan()} icon={icon(ScrollText)} />;
    if (tab.kind === "subagent") return <SubagentClosableTab key={key} {...common} tab={tab} icon={icon(Users)} />;
    const session = sessionsQuery.data?.find((item) => item.id === tab.sessionId);
    return <ClosableTab key={key} {...common} label={session?.title?.trim() || m.side_chat_open()} shimmer={session?.busy ?? false} icon={icon(MessagesSquare)} />;
  };

  return (
    <TabStrip activeKey={tabs.activeTabKey}>
      {tabs.shownSwarmTabs.map(({ key, swarmId, member }) => (
        <ClosableTab
          key={key}
          active={tabs.activeTabKey === key}
          label={member ? member.name : m.swarm_board_tab()}
          shimmer={member ? (sessionsQuery.data?.find((item) => item.id === member.sessionId)?.busy ?? member.busy) : false}
          icon={member
            ? <AgentShapeMark shape={asAgentShape(member.shape)} size={12} className={memberToneClasses(member.tone).toneClass} />
            : <SwarmIcon size={12} className="shrink-0 text-accent-teal" />}
          onSelect={() => tabs.setActiveSwarmTabKey(key)}
          onClose={() => tabs.closeSwarmTab(swarmId, key)}
        />
      ))}
      {tabs.visibleTabs.map(renderTab)}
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
