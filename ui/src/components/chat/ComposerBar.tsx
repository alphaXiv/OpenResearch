import type { ReactNode, RefObject } from "react";
import { useQuery } from "@tanstack/react-query";
import { Bell, BookOpen, Goal, LibraryBig, Lightbulb, SquareTerminal, X } from "lucide-react";
import { reasoningFor } from "@/api/api";
import { SwarmIcon } from "@/components/swarm/SwarmIcon";
import { Button, IconButton, Tooltip } from "@/components/ui";
import type { ActiveChat } from "@/hooks/useActiveChat";
import type { AgentSelectionState } from "@/hooks/useAgentSelection";
import type { ComposerCommands } from "@/hooks/useComposerCommands";
import type { ComposerDraft } from "@/hooks/useComposerDraft";
import type { PlanMode } from "@/hooks/usePlanMode";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { mutSetChatConfiguration, mutPatchChatSession } from "@/mutations/chat";
import { withoutBashPrefix } from "@/utils/chat/bashCommand";
import { paperToken } from "@/utils/chat/fileMentions";
import { withAutoReviewer } from "@/utils/chat/modelSelection";
import { autoDir } from "@/utils/i18n";
import type { ComposerEditorHandle } from "./ComposerEditor";
import { LibraryPicker } from "./LibraryPicker";
import { ChatLitSources, type useChatLitSources } from "./LitSourcesPicker";
import { ModelPicker, type usePopover } from "./ModelPicker";
import { PerTokenWarning } from "./PerTokenWarning";
import { UsageMenu } from "./UsageMenu";

const BAR_BUTTON = "[&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted";

export function ComposerBar({
  embedded, chat, composer, composerRef, agent, plan, commandActions, dataSources, litSources, composerLeading,
  bashMode, bareLitReview, swarmProposed, researching, remote, hidePermissions, lockAgentSettings, contentInert, modelPickerRequest, onOpenAgentSettings,
}: {
  embedded: boolean;
  chat: ActiveChat;
  composer: ComposerDraft;
  composerRef: RefObject<ComposerEditorHandle | null>;
  agent: AgentSelectionState;
  plan: PlanMode;
  commandActions: ComposerCommands;
  dataSources: ReturnType<typeof usePopover>;
  litSources: ReturnType<typeof useChatLitSources>;
  composerLeading: ReactNode;
  bashMode: boolean;
  bareLitReview: boolean;
  swarmProposed: boolean;
  researching: boolean;
  remote: boolean;
  hidePermissions: boolean;
  lockAgentSettings: boolean;
  contentInert: boolean;
  modelPickerRequest: number;
  onOpenAgentSettings: () => void;
}) {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  const { activeId, openSession, messages, busy } = chat;
  const { draft, goalArmed, edit } = composer;
  const { composerSelection, activeHarness, opts, nativeSession, acpOptions, selectedModel, switchingAgent, selectModel, setPermissionMode } = agent;
  const { planActive, exitPlanMode } = plan;
  const { setGoal, compactSession } = commandActions;
  const sourcesLabel = litSources.sources?.differs ? m.lit_sources_changed_label() : m.chat_panel_data_sources();
  const reasoning = reasoningFor(activeHarness, composerSelection?.model);
  const billedPerToken = activeHarness?.authMethod === "apiKey" || activeHarness?.authMethod === "thirdParty"
    || (!activeHarness?.authMethod && selectedModel?.free === false);
  const setReasoningLevel = (id: string) => selectModel({ reasoningLevel: id });
  const sessionGoal = openSession?.goal?.trim() || "";
  const hasSwarmSkill = /(^|\s)\/swarm(?=\s|$)/i.test(draft);
  const hasLitReviewSkill = /(^|\s)\/lit-review(?=\s|$)/i.test(draft);
  const activeSession = openSession;
  const steeringDelegate = Boolean(activeSession?.delegate?.notifies) && (draft.trim() !== ""
    || messages.some((message) => message.parts.some((part) =>
      (part.type === "steer" || (message.role === "user" && part.type === "text")) && Boolean(part.text) && !part.orx)));

  function exitBashMode() {
    const next = withoutBashPrefix(draft);
    composerRef.current?.setText(next, next.length);
  }

  return (
    <div className="composer-actions @container flex min-w-0 items-center gap-1 px-1.5 py-1">
      {composerLeading && (
        <div className="inline-flex shrink-0 items-center pe-1 me-0.5 border-e border-border-variant">
          {composerLeading}
        </div>
      )}
      <div className="option-picker relative inline-flex shrink-0" ref={dataSources.ref}>
        <Tooltip interactive content={sourcesLabel}>
          <IconButton
            type="button"
            size="small"
            className={`composer-bare ${BAR_BUTTON}`}
            aria-label={sourcesLabel}
            aria-haspopup="dialog"
            aria-expanded={dataSources.open}
            onClick={() => dataSources.setOpen((open) => !open)}
          >
            <span className="relative inline-flex">
              <LibraryBig size={16} />
              {litSources.sources?.differs && <span aria-hidden="true" className="absolute -end-1 -top-1 size-1.5 rounded-full bg-accent-blue" />}
            </span>
          </IconButton>
        </Tooltip>
        {dataSources.open && (
          <div className="composer-sources-menu absolute bottom-[calc(100%_+_8px)] start-0 z-50 flex min-w-55 flex-col gap-1 rounded-lg border border-border bg-background p-2 shadow-dropdown">
            <ChatLitSources {...litSources} />
          </div>
        )}
      </div>
      <LibraryPicker
        className={`composer-bare ${BAR_BUTTON}`}
        onAdd={(papers) => window.requestAnimationFrame(() => {
          composerRef.current?.focus();
          composerRef.current?.insertToken(papers.map(paperToken).join(" "));
        })}
      />
      {!embedded && !activeId && (
        <>
          <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-variant" />
          <Tooltip interactive content={m.swarm_composer_button_tooltip()}>
            <Button
              type="button"
              size="small"
              variant="ghost"
              active={hasSwarmSkill || swarmProposed}
              aria-pressed={hasSwarmSkill || swarmProposed}
              className={BAR_BUTTON}
              onClick={() => {
                if (hasSwarmSkill) {
                  const next = draft.replace(/(^|\s)\/swarm(?=\s|$)\s*/i, "$1").trimStart();
                  composerRef.current?.setText(next, next.length);
                } else if (bareLitReview) {
                  composerRef.current?.setText("/swarm ", "/swarm ".length);
                } else {
                  const trimmed = draft.trimStart();
                  const next = trimmed ? `/swarm ${trimmed}` : "/swarm ";
                  composerRef.current?.setText(next, trimmed ? next.length : "/swarm ".length);
                }
                composerRef.current?.focus();
              }}
            >
              <SwarmIcon size={15} />
              <span className="@max-2xl:sr-only">{m.swarm_mode_label()}</span>
            </Button>
          </Tooltip>
          <Tooltip interactive content={m.lit_review_composer_button_tooltip()}>
            <Button
              type="button"
              size="small"
              variant="ghost"
              active={hasLitReviewSkill}
              aria-pressed={hasLitReviewSkill}
              className={BAR_BUTTON}
              onClick={() => {
                if (hasLitReviewSkill) {
                  const next = draft.replace(/(^|\s)\/lit-review(?=\s|$)\s*/i, "$1").trimStart();
                  composerRef.current?.setText(next, next.length);
                } else if (/^\s*\/swarm\s*$/i.test(draft)) {
                  composerRef.current?.setText("/lit-review ", "/lit-review ".length);
                } else {
                  const trimmed = draft.trimStart();
                  const next = trimmed ? `/lit-review ${trimmed}` : "/lit-review ";
                  composerRef.current?.setText(next, trimmed ? next.length : "/lit-review ".length);
                }
                composerRef.current?.focus();
              }}
            >
              <BookOpen size={15} strokeWidth={1.75} aria-hidden="true" />
              <span className="@max-2xl:sr-only">{m.lit_review_mode_label()}</span>
            </Button>
          </Tooltip>
        </>
      )}
      {steeringDelegate && activeSession && (
        <Tooltip interactive content={m.chat_notify_parent()}>
          <IconButton
            type="button"
            size="small"
            className={BAR_BUTTON}
            aria-label={m.chat_notify_parent()}
            aria-pressed
            active
            onClick={() => mutPatchChatSession.run(workspace, activeSession, { notifyParent: false })}
          >
            <Bell size={16} />
          </IconButton>
        </Tooltip>
      )}
      {researching && billedPerToken && (
        <PerTokenWarning />
      )}
      {(sessionGoal || goalArmed) && (
        <Tooltip interactive content={goalArmed ? m.goal_command_description() : m.chat_panel_clear_goal({ goal: autoDir(sessionGoal) })}>
          <Button
            type="button"
            size="small"
            variant="purple"
            active
            className="group max-w-60"
            aria-label={goalArmed ? m.chat_panel_goal() : m.chat_panel_clear_goal({ goal: autoDir(sessionGoal) })}
            onClick={() => {
              edit({ goal: false });
              if (sessionGoal) void setGoal("clear");
            }}
          >
            <span className="relative size-4" aria-hidden="true">
              <Goal className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
              <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
            </span>
            <span className="truncate">{m.chat_panel_goal()}</span>
          </Button>
        </Tooltip>
      )}
      {planActive && (
        <Tooltip interactive content={m.chat_panel_exit_plan_mode()}>
          <Button
            type="button"
            size="small"
            variant="amber"
            active
            className="group"
            aria-label={m.chat_panel_exit_plan_mode()}
            onClick={() => void exitPlanMode()}
          >
            <span className="relative size-4" aria-hidden="true">
              <Lightbulb className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
              <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
            </span>
            <span>{m.chat_panel_plan()}</span>
          </Button>
        </Tooltip>
      )}
      {bashMode && (
        <Tooltip interactive content={m.chat_panel_exit_bash_mode()}>
          <Button
            type="button"
            size="small"
            variant="ghost"
            active
            className={`group ${BAR_BUTTON}`}
            aria-label={m.chat_panel_exit_bash_mode()}
            onClick={exitBashMode}
          >
            <span className="relative size-4" aria-hidden="true">
              <SquareTerminal className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
              <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
            </span>
            <span>{m.chat_panel_bash()}</span>
          </Button>
        </Tooltip>
      )}
      <div className="min-w-0 flex-1" />
      <div className="flex min-w-0 items-center gap-0.5">
        <ModelPicker
          sessionHarness={nativeSession?.harness.startsWith("acp:") ? activeHarness : undefined}
          value={composerSelection}
          onSelect={selectModel}
          onOpenSettings={onOpenAgentSettings}
          permissionChoices={hidePermissions ? [] : (activeHarness?.agentReady ? withAutoReviewer(opts?.permissionModes ?? [], activeHarness, uiState?.opencodeReviewModel, composerSelection?.model) : [])}
          defaultPermissionId={opts?.defaultPermissionMode ?? null}
          onSelectPermission={setPermissionMode}
          reasoningChoices={activeHarness?.agentReady ? reasoning.choices : []}
          defaultReasoningId={reasoning.defaultId}
          onSelectReasoning={setReasoningLevel}
          disabled={switchingAgent || lockAgentSettings}
          openRequest={modelPickerRequest}
          canNudge={!embedded && !contentInert && !lockAgentSettings}
          nativeOptions={openSession?.harness.startsWith("acp:") ? acpOptions.filter((option) => option.category !== "model") : []}
          onSelectNativeOption={(optionId, value) => {
            if (!openSession) return;
            mutSetChatConfiguration.run(workspace, openSession, optionId, value);
          }}
        />
        <UsageMenu
          usage={openSession?.contextUsage ?? undefined}
          busy={busy}
          harness={composerSelection?.harness}
          profile={composerSelection?.profile}
          sessionId={openSession?.id ?? null}
          remote={remote}
          onCompact={activeHarness?.supportsCompaction && openSession ? () => void compactSession() : undefined}
        />
      </div>
    </div>
  );
}
