import type { ReactNode, RefObject } from "react";
import { useQuery } from "@tanstack/react-query";
import { Bell, BookOpen, Goal, LibraryBig, Lightbulb, SquareTerminal, X, type LucideIcon } from "lucide-react";
import { reasoningFor } from "@/api/api";
import { SwarmIcon } from "@/components/swarm/SwarmIcon";
import { Button, Tooltip } from "@/components/ui";
import { TooltipIconButton } from "@/components/ui/TooltipIconButton";
import type { AgentChoice } from "@/hooks/useAgentSelection";
import type { Chat } from "@/hooks/useChat";
import type { Composer } from "@/hooks/useComposer";
import type { ComposerCommands } from "@/hooks/useComposerCommands";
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

function SkillToggle({ skill, label, tooltip, icon, active, inDraft, replacesDraft, draft, composerRef }: {
  skill: "swarm" | "lit-review";
  label: string;
  tooltip: string;
  icon: ReactNode;
  active: boolean;
  inDraft: boolean;
  replacesDraft: boolean;
  draft: string;
  composerRef: RefObject<ComposerEditorHandle | null>;
}) {
  return (
    <Tooltip interactive content={tooltip}>
      <Button
        type="button"
        size="small"
        variant="ghost"
        active={active}
        aria-pressed={active}
        className="[&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted"
        onClick={() => {
          const next = inDraft
            ? draft.replace(new RegExp(`(^|\\s)/${skill}(?=\\s|$)\\s*`, "i"), "$1").trimStart()
            : `/${skill} ${replacesDraft ? "" : draft.trimStart()}`;
          composerRef.current?.setText(next, next.length);
          composerRef.current?.focus();
        }}
      >
        {icon}
        <span className="@max-2xl:sr-only">{label}</span>
      </Button>
    </Tooltip>
  );
}

function ModeChip({ icon: Icon, label, tooltip, ariaLabel = tooltip, variant, className, onClear }: {
  icon: LucideIcon;
  label: string;
  tooltip: string;
  ariaLabel?: string;
  variant: "purple" | "amber" | "ghost";
  className?: string;
  onClear: () => void;
}) {
  return (
    <Tooltip interactive content={tooltip}>
      <Button type="button" size="small" variant={variant} active className={`group ${className ?? ""}`} aria-label={ariaLabel} onClick={onClear}>
        <span className="relative size-4" aria-hidden="true">
          <Icon className="absolute inset-0 transition-opacity group-hover:opacity-0 group-focus-visible:opacity-0" size={16} strokeWidth={1.5} />
          <X className="absolute inset-0 opacity-0 transition-opacity group-hover:opacity-100 group-focus-visible:opacity-100" size={16} strokeWidth={1.5} />
        </span>
        <span className="truncate">{label}</span>
      </Button>
    </Tooltip>
  );
}

export function ComposerBar({
  chat: { activeId, embedded, openSession, messages, busy }, composer: { draft, goal: goalArmed, edit, composerRef, bashMode, bareLitReview },
  agent: { composerSelection, activeHarness, nativeSession, acpOptions, selectedModel, switchingAgent, selectModel, setPermissionMode, modelPickerRequest },
  plan: { planActive, exitPlanMode }, commands: { setGoal, compactSession }, dataSources, litSources, leading,
  swarmProposed, researching, remote, hidePermissions, lockAgentSettings, contentInert, onOpenAgentSettings,
}: {
  chat: Chat;
  composer: Composer;
  agent: AgentChoice;
  plan: PlanMode;
  commands: ComposerCommands;
  dataSources: ReturnType<typeof usePopover>;
  litSources: ReturnType<typeof useChatLitSources>;
  leading: ReactNode;
  swarmProposed: boolean;
  researching: boolean;
  remote: boolean;
  hidePermissions: boolean;
  lockAgentSettings: boolean;
  contentInert: boolean;
  onOpenAgentSettings: () => void;
}) {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  const options = activeHarness?.options;
  const sourcesLabel = litSources.sources?.differs ? m.lit_sources_changed_label() : m.chat_panel_data_sources();
  const reasoning = reasoningFor(activeHarness, composerSelection?.model);
  const billedPerToken = activeHarness?.authMethod === "apiKey" || activeHarness?.authMethod === "thirdParty"
    || (!activeHarness?.authMethod && selectedModel?.free === false);
  const sessionGoal = openSession?.goal?.trim() || "";
  const hasSwarmSkill = /(^|\s)\/swarm(?=\s|$)/i.test(draft);
  const hasLitReviewSkill = /(^|\s)\/lit-review(?=\s|$)/i.test(draft);
  const steeringDelegate = Boolean(openSession?.delegate?.notifies) && (draft.trim() !== ""
    || messages.some((message) => message.parts.some((part) =>
      (part.type === "steer" || (message.role === "user" && part.type === "text")) && Boolean(part.text) && !part.orx)));

  return (
    <div className="@container flex max-md:flex-wrap min-w-0 items-center gap-1 px-1.5 py-1">
      {leading && (
        <div className="inline-flex shrink-0 items-center pe-1 me-0.5 border-e border-border-variant">
          {leading}
        </div>
      )}
      <div className="option-picker relative inline-flex shrink-0" ref={dataSources.ref}>
        <TooltipIconButton label={sourcesLabel} type="button" size="small" className="composer-bare [&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted" aria-haspopup="dialog" aria-expanded={dataSources.open} onClick={() => dataSources.setOpen((open) => !open)}>
          <span className="relative inline-flex">
            <LibraryBig size={16} />
            {litSources.sources?.differs && <span aria-hidden="true" className="absolute -end-1 -top-1 size-1.5 rounded-full bg-accent-blue" />}
          </span>
        </TooltipIconButton>
        {dataSources.open && (
          <div className="composer-sources-menu absolute bottom-[calc(100%_+_8px)] start-0 z-50 flex min-w-55 flex-col gap-1 rounded-lg border border-border bg-background p-2 shadow-dropdown">
            <ChatLitSources {...litSources} />
          </div>
        )}
      </div>
      <LibraryPicker
        className="composer-bare [&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted"
        onAdd={(papers) => window.requestAnimationFrame(() => {
          composerRef.current?.focus();
          composerRef.current?.insertToken(papers.map(paperToken).join(" "));
        })}
      />
      {!embedded && !activeId && (
        <>
          <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-variant" />
          <SkillToggle
            skill="swarm"
            label={m.swarm_mode_label()}
            tooltip={m.swarm_composer_button_tooltip()}
            icon={<SwarmIcon size={15} />}
            active={hasSwarmSkill || swarmProposed}
            inDraft={hasSwarmSkill}
            replacesDraft={bareLitReview}
            draft={draft}
            composerRef={composerRef}
          />
          <SkillToggle
            skill="lit-review"
            label={m.lit_review_mode_label()}
            tooltip={m.lit_review_composer_button_tooltip()}
            icon={<BookOpen size={15} strokeWidth={1.75} aria-hidden="true" />}
            active={hasLitReviewSkill}
            inDraft={hasLitReviewSkill}
            replacesDraft={/^\s*\/swarm\s*$/i.test(draft)}
            draft={draft}
            composerRef={composerRef}
          />
        </>
      )}
      {steeringDelegate && openSession && (
        <TooltipIconButton label={m.chat_notify_parent()} type="button" size="small" className="[&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted" aria-pressed active onClick={() => mutPatchChatSession.run(workspace, openSession, { notifyParent: false })}>
          <Bell size={16} />
        </TooltipIconButton>
      )}
      {researching && billedPerToken && (
        <PerTokenWarning />
      )}
      {(sessionGoal || goalArmed) && (
        <ModeChip
          icon={Goal}
          label={m.chat_panel_goal()}
          tooltip={goalArmed ? m.goal_command_description() : m.chat_panel_clear_goal({ goal: autoDir(sessionGoal) })}
          ariaLabel={goalArmed ? m.chat_panel_goal() : undefined}
          variant="purple"
          className="max-w-60"
          onClear={() => {
            edit({ goal: false });
            if (sessionGoal) void setGoal("clear");
          }}
        />
      )}
      {planActive && <ModeChip icon={Lightbulb} label={m.chat_panel_plan()} tooltip={m.chat_panel_exit_plan_mode()} variant="amber" onClear={() => void exitPlanMode()} />}
      {bashMode && (
        <ModeChip
          icon={SquareTerminal}
          label={m.chat_panel_bash()}
          tooltip={m.chat_panel_exit_bash_mode()}
          variant="ghost"
          className="[&:hover:not(:disabled)]:bg-hover-muted [&.active]:bg-hover-muted"
          onClear={() => {
            const next = withoutBashPrefix(draft);
            composerRef.current?.setText(next, next.length);
          }}
        />
      )}
      <div className="min-w-0 flex-1" />
      <div className="flex min-w-0 items-center gap-0.5">
        <ModelPicker
          sessionHarness={nativeSession?.harness.startsWith("acp:") ? activeHarness : undefined}
          value={composerSelection}
          onSelect={selectModel}
          onOpenSettings={onOpenAgentSettings}
          permissionChoices={hidePermissions ? [] : (activeHarness?.agentReady ? withAutoReviewer(options?.permissionModes ?? [], activeHarness, uiState?.opencodeReviewModel, composerSelection?.model) : [])}
          defaultPermissionId={options?.defaultPermissionMode ?? null}
          onSelectPermission={setPermissionMode}
          reasoningChoices={activeHarness?.agentReady ? reasoning.choices : []}
          defaultReasoningId={reasoning.defaultId}
          onSelectReasoning={(id) => selectModel({ reasoningLevel: id })}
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
