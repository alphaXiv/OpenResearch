import { routePath } from "@/api/apiPath";
import { localMachineSummary } from "@/utils/localMachine";
import { useMachines } from "@/hooks/useMachines";
import { useSignIn } from "@/components/sidebar/AccountChip";
import { confirmOpenResearchSignOut } from "@/utils/confirmOpenResearchSignOut";
import {
  Fragment,
  useContext,
  useCallback,
  useEffect,
  useEffectEvent,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace, WorkspaceContext, type Workspace } from "@/hooks/useWorkspace";
import { cn } from "@/components/ui/cn";
import { createDialogs, type DialogContentProps } from "@/components/ui/dialogs";
import { DialogContent, DialogTitle } from "@/components/ui";
import { SkillsTab } from "./SkillsTab";
import { confirmDeleteProject } from "@/components/projects/ProjectInfoCard";
import { useFileManagerLabel } from "@/hooks/useFileManagerLabel";
import { mutUpdateProject } from "@/queries/projects";
import { ProjectIconButton, ProjectIconTile } from "@/components/projects/ProjectIcon";
import { formatAcpCommand } from "@/utils/chat/acp";
import { TARGET_LABELS } from "@/utils/computeTargets";
import { AcpAuthDialog } from "./AcpAuthDialog";
import { accountErrorMessage, OpenResearchAccount } from "./OpenResearchAccount";
import { OpenResearchSshKey } from "./OpenResearchSshKey";
import { HarnessSetupDialog, useAgentSignIn } from "./HarnessSetupDialog";
import { RefreshAgents, useAgentRefresh } from "./RefreshAgents";
import { AcpHarnessDialog } from "./AcpHarnessDialog";
import { AddAgentDialog, canConfigureHarness, ChoiceGrid, CODEX_KEY, envVarProvider, keyKind, OpenCodeSignInDialog, opencodeVersion, profileTile, providerRank, providerTile, RECOMMENDED_TILES, sortHarnesses, TileMark, type AddedAgent } from "./AddAgentDialog";
import { AgentIconButton, AgentIconTile, BRAND_ICON, type Logo } from "./AgentIcon";
import type { SetupAction } from "@/utils/harnessSetupState";
import { KeyDialog } from "./KeyDialog";

import { skipToken, useMutation, useQuery, useQueries } from "@tanstack/react-query";
import { useMutate } from "@clo/react-mutation";
import {
  mutApplyUpdate,
  mutDeleteEnvVar,
  mutDisableProjectGithub,
  mutEnableProjectGithub,
  mutInitializeProjectGit,
  mutInstallCli,
  mutRemoveAcpHarness,
  mutRemoveLocalModel,
  mutRetryEngineHost,
  mutSaveAcpHarness,
  mutSaveHfToken,
  mutSaveHfNamespace,
  mutSaveK8sSettings,
  mutSaveModalToken,
  mutSaveRaySettings,
  mutSaveSlurmSettings,
  mutSaveTinkerKey,
  mutSaveVercelSetup,
  mutSetAutoUpdate,
  mutSetCompactionSettings,
  mutSetComputeDefault,
  mutUpdateProjectSettings,
  mutSetEnvVar,
  mutSetGithubForNewProjects,
  mutSetReleaseChannel,
  mutSetTelemetry,
  mutSetBugReports,
  mutSignOutOpenResearch,
  mutUpdateUiState,
} from "@/queries/settings";
import { mutDeleteOverleafSession, mutDeleteOverleafToken, mutSaveOverleafSession, mutSaveOverleafToken } from "@/queries/overleaf";

import { worstPerAlias } from "@/queries/engineHosts";
import { navigateKeyboardRow } from "@/utils/keyboardNavigation";
import { runActive, runDisplay } from "@/utils/runs/runDisplay";

import {
  ArrowLeft,
  Bot,
  Check,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Info,
  Link2,
  MessageSquare,
  Monitor,
  Moon,
  Plug,
  Plus,
  RefreshCw,
  RotateCcw,
  Server,
  Settings,
  SquareTerminal,
  Sun,
  Trash2,
  X,
} from "lucide-react";

import {
  type AcpDefinition,
  fmtDuration,
  fmtNumber,
  timeAgo,
  type ComputeSettings,
  type CompactionSettingsPatch,
  type CompactionSettingsView,
  type ComputeDefault,
  type ProjectSettingsEdit,
  type ProjectSettings,
  type ComputeTargetId,
  type ComputeTargetSummary,
  type FoundProvider,
  type Project,
  type ProjectIcon,
  type AgentIcon,
  type AgentProfile,
  modelLabel,
  tidyModelName,
  type Harness,
  type HarnessModel,
  type HarnessSetupCommands,
  type HfSettings,
  type LocalModelConnection,
  type OpenCodeProvider,
  type Run,
  type SlurmSettings,
  type InstallChannel,
  AlphaXivNotConnectedError,
  FieldErrors,
  reasoningFor,
} from "@/api/api";
import type { DataDirSettings, EnvVarView, InstalledCli, TrackioPreflight, DataDirValidation, HostView, K8sSettings, TeamPlan, RayPreflight, RaySettings, SlurmPreflight, SshPreflight } from "@/api/api.gen";
import { selectionHarness } from "@/utils/chat/modelSelection";

import { releaseNotesUrl, useRestartApp, useUpdateStatus } from "@/components/layout/UpdateBanner";
import { bugReportsOffered } from "@/utils/bugReport";
import { RuntimeContext, usable, useRuntime } from "@/components/layout/RemoteRuntime";
import { useColoredMarkdown, useThemePreference, type ThemePreference } from "@/utils/theme";
import { useChatWidth, type ChatWidth } from "@/utils/chat/chatWidth";
import { useSidebarGrouping, useWorkingPlace, type SidebarGrouping, type WorkingPlace } from "@/utils/sidebarPrefs";
import { MachineIcon } from "./RemoteIcon";
import { machineStatus, MachineStatus } from "./MachineStatus";
import { showRemoteHostDialog } from "./RemoteHostDialog";
import { ComputeFleetSection } from "./MachineViews";
import { useAgentMachines } from "@/utils/usage";
import { m } from "@/paraglide/messages.js";
import { autoDir, fmtBytes, fmtClock, ltr } from "@/utils/i18n";
import { setLocale, useLocale } from "@/utils/locale";
import { getLocale, isLocale, type Locale } from "@/paraglide/runtime.js";
import { TokenForm } from "./GitTokenForm";
import { renderNote } from "@/components/chat/agentNote";
import { claudeProviderLabel } from "@/utils/claudeProvider";
import { BackendBadge, BackendLogo } from "./BackendLogos";
import { ProgressBar } from "@/components/ui/ProgressBar";
import { ModelPicker, OptionPicker } from "@/components/chat/ModelPicker";
import { LIT_SOURCES, LitSourcesList, useProjectLitSources } from "@/components/chat/LitSourcesPicker";
import { LIT_SOURCE_NAME } from "@/components/projects/LitSourceLogo";
import { useDebouncedValue } from "@/components/projects/NewProjectForm";
import { Menu } from "@base-ui/react/menu";
import { Popover } from "@base-ui/react/popover";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { endpointMark, foundProviderMark, FREE_MODELS_MARK, harnessMark, listedSignedOut, pickerAgents, providerMark } from "@/components/chat/pickerAgents";
import { BrandMark, logoMark, ModelMark, modelLab } from "./HarnessLogo";
import { agentModelLines, harnessKey, keptInstall, modelsAvailable } from "@/utils/chat/modelSelection";
import { ModelSettings } from "./ModelSettings";
import { StatusBadge } from "@/components/runs/StatusBadge";
import { SettingsCommandTerminal, SshConnectTerminal, SshTerminalTranscript } from "./SshConnectTerminal";
import { SshExecutionSettings, SshDefaultHost } from "./SshExecutionSettings";
import { showSshConfigDialog } from "./SshConfigDialog";
import {
  Badge,
  Button,
  ButtonLink,
  DialogActions,
  DialogActionsSlot,
  IconButton,
  IconButtonLink,
  Input,
  LoadingRow,
  MENU_POPUP,
  MENU_SEPARATOR,
  MenuItem,
  SEGMENTED_CLASS_NAME,
  showAlert,
  Spinner,
  Switch,
  Textarea,
  Tooltip,
  type BadgeVariant,
} from "@/components/ui";

const SETTINGS_CARD_CLASS_NAME = [
  "settings-card [&_>_.error]:text-accent-red [&_>_.error]:text-base",
  "[&_>_.error]:whitespace-pre-wrap bg-background border border-border",
  "rounded-lg py-4 px-4.5 mb-4 [&_h3]:mt-0 [&_h3]:mx-0 [&_h3]:mb-2.5",
  "[&_h3]:text-base [&_h3]:font-semibold [&_h3]:text-text",
  "[&_.settings-sub]:mb-3 [&_.kv]:gap-y-1.5 [&_.kv]:gap-x-4.5",
  "[&_>_.project-default-row:first-child]:pt-0 [&_>_.project-default-row:first-child]:border-t-0",
].join(" ");

const AGENT_ROW_CLASS_NAME = "flex min-h-15.5 items-center gap-3 rounded-lg px-3.75 py-2";
const AGENT_CARD_CLASS_NAME = cn(SETTINGS_CARD_CLASS_NAME, "mb-3 p-0");

const KV_CLASS_NAME = [
  "kv grid grid-cols-[auto_1fr] items-baseline gap-y-1 gap-x-3.5 text-base",
  "[&_.k]:text-sm [&_.k]:text-subtext [&_.v]:text-base [&_.v]:text-text",
  "[&_.v]:wrap-anywhere",
].join(" ");

const COMPUTE_DETAILS_CLASS_NAME = [
  "grid grid-cols-[9rem_minmax(0,1fr)] items-center gap-x-5 gap-y-2.5 font-sans text-base text-text",
  "[&_.k]:font-medium [&_.k]:text-sm [&_.k]:text-text",
  "[&_.v]:min-w-0 [&_.v]:flex [&_.v]:items-center [&_.v]:flex-wrap [&_.v]:gap-2",
  "[&_.v]:font-sans [&_.v]:text-base [&_.v]:text-text [&_.v]:break-words",
].join(" ");

const COMPUTE_DIAGNOSTIC_CLASS_NAME =
  "mt-3 mx-0 mb-0 ps-3 border-s-2 border-s-accent-red font-sans text-base leading-relaxed text-text whitespace-pre-wrap";

const SETTINGS_NOTE_CLASS_NAME = [
  "settings-note mt-2.5 mx-0 mb-0 text-base py-2 px-2.5",
  "border border-accent-amber rounded-md bg-accent-amber-subtle",
  "text-accent-amber font-medium",
].join(" ");

const SECTION_CLASS_NAME = "mt-5 mb-2 text-sm font-medium text-subtext";

const FORM_CLASS_NAME = [
  "form font-sans text-sm text-text [&_.form-seg]:self-start [&_.form-seg]:mb-0.5",
  "[&_.form-seg_button]:py-[5px] [&_.form-seg_button]:px-3",
  "[&_.repo-hint]:font-normal [&_.repo-hint]:text-sm",
  "[&_.repo-hint]:text-muted [&_.repo-hint.ok]:text-accent-teal",
  "[&_.folder-picker-control]:flex [&_.folder-picker-control]:items-center",
  "[&_.folder-picker-control]:gap-2 [&_.folder-picker-control]:w-full",
  "[&_.folder-picker-control]:min-w-0 [&_.folder-picker-control]:py-2 [&_.folder-picker-control]:px-2.5",
  "[&_.folder-picker-control]:overflow-hidden [&_.folder-picker-control]:bg-background",
  "[&_.folder-picker-control]:border [&_.folder-picker-control]:border-border",
  "[&_.folder-picker-control]:rounded-md [&_.folder-picker-control]:cursor-pointer",
  "[&_.folder-picker-control]:text-start",
  "[&_.folder-picker-control]:transition-[border-color,box-shadow] [&_.folder-picker-control]:duration-120 [&_.folder-picker-control]:ease-standard",
  "[&_.folder-picker-control:hover:not(:disabled)]:border-muted",
  "[&_.folder-picker-control:hover:not(:disabled)]:shadow-control-subtle",
  "[&_.folder-picker-control:focus-visible]:outline-2 [&_.folder-picker-control:focus-visible]:outline-solid [&_.folder-picker-control:focus-visible]:outline-focus",
  "[&_.folder-picker-control:focus-visible]:outline-offset-2 [&_.folder-picker-control_span]:flex-1",
  "[&_.folder-picker-control_span]:min-w-0 [&_.folder-picker-control_span]:overflow-hidden",
  "[&_.folder-picker-control_span]:text-ellipsis [&_.folder-picker-control_span]:whitespace-nowrap",
  "[&_.folder-picker-control_.placeholder]:text-muted [&_.folder-picker-icon]:flex-none",
  "[&_.folder-picker-icon]:text-current [&_.folder-picker-chevron]:flex-none",
  "[&_.folder-picker-chevron]:text-muted",
  "[&_.folder-picker-control:hover:not(:disabled)_.folder-picker-chevron]:text-subtext",
  "[&_.folder-picker-hint]:text-subtext [&_.folder-picker-hint]:text-sm",
  "[&_.folder-picker-hint]:font-normal [&_.folder-picker-hint]:leading-snug",
  "[&_.project-location-field]:flex [&_.project-location-field]:flex-col",
  "[&_.project-location-field]:gap-2 [&_.project-location-label]:text-text",
  "[&_.project-location-label]:text-base",
  "[&_.project-location-label]:font-medium [&_.project-field-label]:text-text",
  "[&_.project-field-label]:text-base [&_.project-field-label]:font-medium",
  "[&_.folder-picker-control:disabled]:cursor-default [&_.folder-picker-control:disabled]:opacity-65",
  "[&_.paper-destination]:flex [&_.paper-destination]:items-center",
  "[&_.paper-destination]:gap-2.5 [&_.paper-destination]:pt-2 [&_.paper-destination]:pe-2 [&_.paper-destination]:pb-2 [&_.paper-destination]:ps-3",
  "[&_.paper-destination]:border [&_.paper-destination]:border-border [&_.paper-destination]:rounded-md",
  "[&_.paper-destination]:bg-background [&_.paper-destination_code]:flex-1",
  "[&_.paper-destination_code]:min-w-0 [&_.paper-destination_code]:overflow-hidden",
  "[&_.paper-destination_code]:text-text [&_.paper-destination_code]:text-sm",
  "[&_.paper-destination_code]:font-normal",
  "[&_.paper-destination_code]:text-ellipsis [&_.paper-destination_code]:whitespace-nowrap",
  "[&_.paper-destination_.btn]:flex-none [&_.project-path-notice]:py-2 [&_.project-path-notice]:px-3",
  "[&_.project-path-notice]:border [&_.project-path-notice]:border-border-variant",
  "[&_.project-path-notice]:rounded-sm [&_.project-path-notice]:bg-surface",
  "[&_.project-path-notice]:text-base [&_.project-path-notice]:text-text",
  "[&_.project-path-notice]:leading-snug",
  "[&_.project-path-notice.error]:border-danger-notice-border",
  "[&_.paper-results]:flex [&_.paper-results]:flex-col",
  "[&_.paper-results]:border [&_.paper-results]:border-border [&_.paper-results]:rounded-md",
  "[&_.paper-results]:max-h-60 [&_.paper-results]:overflow-y-auto",
  "[&_.paper-results_button]:flex [&_.paper-results_button]:flex-col",
  "[&_.paper-results_button]:items-start [&_.paper-results_button]:gap-0.5",
  "[&_.paper-results_button]:py-2 [&_.paper-results_button]:px-2.5 [&_.paper-results_button]:bg-none [&_.paper-results_button]:bg-transparent",
  "[&_.paper-results_button]:border-0",
  "[&_.paper-results_button]:border-b [&_.paper-results_button]:border-b-border-variant",
  "[&_.paper-results_button]:text-start [&_.paper-results_button]:[font:inherit]",
  "[&_.paper-results_button]:text-text [&_.paper-results_button]:cursor-pointer",
  "[&_.paper-results_button:last-child]:border-b-0",
  "[&_.paper-results_button:hover]:bg-surface [&_.paper-results_.title]:text-sm",
  "[&_.paper-results_.title]:font-medium",
  "[&_.paper-results_.id]:text-xs [&_.paper-results_.id]:text-muted",
  "[&_.paper-pick_.id]:text-xs",
  "[&_.paper-pick_.id]:text-muted [&_.paper-pick]:flex [&_.paper-pick]:items-center",
  "[&_.paper-pick]:justify-between [&_.paper-pick]:gap-2.5 [&_.paper-pick]:py-2.5 [&_.paper-pick]:px-3",
  "[&_.paper-pick]:border [&_.paper-pick]:border-border [&_.paper-pick]:rounded-md",
  "[&_.paper-pick]:bg-surface [&_.paper-pick_.meta]:min-w-0",
  "[&_.paper-pick_.title]:text-sm [&_.paper-pick_.title]:font-medium",
  "flex flex-col gap-2.5 [&_label]:flex [&_label]:flex-col",
  "[&_label]:gap-1 [&_label]:text-sm [&_label]:text-text",
  "[&_label]:font-medium [&_.row2]:grid [&_.row2]:grid-cols-2",
  "[&_input]:font-sans [&_input]:text-sm [&_input]:font-normal [&_input]:text-text [&_input::placeholder]:text-subtext",
  "[&_select]:font-sans [&_select]:text-sm [&_select]:font-normal [&_select]:text-text",
  "[&_.row2]:gap-2.5 [&_.actions]:flex [&_.actions]:justify-end",
  "[&_.actions]:gap-2.5 [&_.actions]:mt-1.5 [&_.new-project-actions]:justify-start",
  "[&_.new-project-actions]:mt-2.5",
  "[&_.error]:text-accent-red [&_.error]:text-base [&_.error]:whitespace-pre-wrap",
  "settings-form mt-3.5 pt-3.5 border-t border-t-border",
].join(" ");

const PROJECT_DEFAULT_ROW_CLASS_NAME = [
  "project-default-row flex items-center justify-between gap-6 [.project-default-row+&]:mt-3.5",
  "pt-3.5 border-t border-t-border-variant [&_p]:mt-1 [&_p]:mx-0 [&_p]:mb-0",
  "[&_.project-default-title]:text-base [&_p]:text-sm [&_p]:leading-relaxed [&_p]:text-text",
].join(" ");

const SETTINGS_STACK_SECTION_CLASS_NAME = [
  "settings-stack-section [&_+_.settings-stack-section]:mt-6 [&_>_:last-child]:mb-0",
  "[&_>_h2]:mt-0 [&_>_h2]:mx-0 [&_>_h2]:mb-1.5 [&_>_h2]:text-xl",
].join(" ");

export type SettingsTab = import("@/utils/workspaceState").SettingsSection;
type Tab = SettingsTab;

const SETTINGS_COMMANDS = new Set(["gh auth login", "hf auth login", "claude auth status"]);

function settingsCommandPath(command: string) {
  return SETTINGS_COMMANDS.has(command) ? `${routePath("settings.commands.run", null)}?command=${encodeURIComponent(command)}` : undefined;
}

type CommandRun = { command: string; path: string; attempt: number; owner?: string };

function useCommandRun() {
  const [run, setRun] = useState<CommandRun | null>(null);
  const start = (command: string, path: string, owner?: string) =>
    setRun((current) => ({ command, path, owner, attempt: (current?.attempt ?? 0) + 1 }));
  return { run, start, clear: () => setRun(null) };
}

function RunnableNote({ note, className, disabled, resolve = settingsCommandPath, onRun }: {
  note: string | undefined;
  className: string;
  disabled: boolean;
  resolve?: (command: string) => string | undefined;
  onRun: (command: string, path: string) => void;
}) {
  if (!note) return null;
  return (
    <p className={className}>
      {renderNote(note, {
        canRun: (command) => !disabled && resolve(command) !== undefined,
        onRun: (command) => {
          const path = resolve(command);
          if (path) onRun(command, path);
        },
      })}
    </p>
  );
}

function CommandRunTerminal({ run, onComplete, onClose }: {
  run: CommandRun | null;
  onComplete: () => void;
  onClose: () => void;
}) {
  if (!run) return null;
  return (
    <SettingsCommandTerminal
      key={`${run.command}-${run.attempt}`}
      path={run.path}
      label={run.command}
      onComplete={onComplete}
      onError={(error) => showAlert(error, "error")}
      onClose={onClose}
    />
  );
}

function harnessStatus(h: Harness): { cls: string; variant: BadgeVariant; label: string } {
  if (h.catalogPending) return { cls: "warn", variant: "warning", label: m.onboarding_checking() };
  if (h.authCheckFailed) return { cls: "warn", variant: "warning", label: m.settings_page_unable_to_verify() };
  if (h.id.startsWith("acp:") && h.authState === "needsLogin") return { cls: "warn", variant: "warning", label: m.acp_auth_setup_needed() };
  if (h.id.startsWith("acp:") && h.authState === "ready") return { cls: "ok", variant: "success", label: h.authEnvKey ? m.onboarding_api_key() : m.settings_page_ready_to_use() };
  if (h.agentReady && !h.authenticated && h.authMethod !== "local") return { cls: "warn", variant: "warning", label: m.onboarding_not_signed_in() };
  if (h.agentReady) return { cls: "ok", variant: "success", label: h.authMethod === "thirdParty" || claudeProviderLabel(h) ? m.settings_page_ready_to_use() : h.authMethod === "local" ? m.onboarding_ready() : m.settings_page_signed_in() };
  if (!h.installed) return { cls: "warn", variant: "warning", label: m.settings_page_not_installed() };
  if (h.installBroken) return { cls: "warn", variant: "warning", label: m.settings_page_install_broken() };
  if (h.authMethod === "local") return { cls: "warn", variant: "warning", label: m.onboarding_server_unavailable() };
  if (h.needsConfigRepair || h.authState === "unknown") return { cls: "warn", variant: "warning", label: m.settings_page_unable_to_verify() };
  if (h.authState === "unsupported") return { cls: "warn", variant: "warning", label: m.settings_page_update_required() };
  return { cls: "warn", variant: "warning", label: m.settings_page_not_signed_in() };
}

function AuthLabel({ h }: { h: Harness }) {
  if (h.id === "opencode" && h.agentReady && !h.authenticated && !h.authMethod) return <>{m.settings_free_models_no_sign_in()}</>;
  const provider = claudeProviderLabel(h);
  if (provider) return <>{provider}</>;
  if (!h.authMethod) return <>—</>;
  if (h.authMethod === "local") return <>{m.projects_local()}</>;
  if (h.authMethod === "thirdParty") return <>{m.settings_providers()}</>;
  return <>{h.authMethod === "oauth" ? m.settings_oauth_login() : m.onboarding_api_key()}</>;
}

export function harnessSetupPath(h: Harness, setup: HarnessSetupCommands | undefined, command: string) {
  if (!setup) return undefined;
  // Install notes quote the vendor one-liner (`curl … | bash`) while the shown
  // setup command fetches to a temp file first, so exact equality would drop the
  // play button from every install note. The shared bootstrap URL identifies it.
  const installsSameSource = setup.installUrl !== null && command.includes(setup.installUrl);
  const action = command === setup.login ? "login" : command === setup.install ? "install" : command === setup.update ? "update" : installsSameSource ? "install" : null;
  if (!action) return undefined;
  if (action !== "install" && (!h.installed || h.installBroken)) return undefined;
  return `${routePath("harnesses.setup", null)}?${new URLSearchParams({ harness: h.id, action, shell: "true" })}`;
}

function AgentsTab({ remote }: { remote: boolean }) {
  return (
    <>
      <AgentList remote={remote} />
      <NestedDelegationRow />
      <RunWatchingRow />
      <AutoReviewerRow />
      <CompactionSettingsSection />
      <ModelSettings heading={<h3 className={cn(SECTION_CLASS_NAME, "mt-8")}>{m.settings_models()}</h3>} />
    </>
  );
}

export function AgentList({ remote, host, onboarding }: {
  remote: boolean;
  host?: string;
  onboarding?: {
    host?: string;
    onAdded: (added: AddedAgent) => void;
    freeModels: FreeModelsInstall & { installing: boolean };
  };
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const workspace = useWorkspace();
  const { showCustomDialog, showConfirmDialog } = workspace.dialogs;
  const { getHarnessesQuery, getHarnessSetupCommandsQuery, getOpenCodeProvidersQuery, getLocalModelsQuery, getUiStateQuery, listAcpHarnessesQuery, refreshHarnesses, refreshHarness } = workspace.queries;
  const { workspaceKey, queryClient, api } = workspace;

  const harnessesOptions = getHarnessesQuery();
  const { data: harnesses = null, error: harnessesError } = useQuery(harnessesOptions);
  const refresh = useAgentRefresh();
  const providersOptions = getOpenCodeProvidersQuery();
  const providers = useQuery(providersOptions);
  const endpointsOptions = getLocalModelsQuery();
  const endpoints = useQuery(endpointsOptions);
  const [active, setActive] = useState<string | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const setupRun = useCommandRun();
  const signIn = useAgentSignIn();
  const setupCommands = useQuery(getHarnessSetupCommandsQuery());
  const definitions = useQuery(listAcpHarnessesQuery());
  const presets = useQuery({ queryKey: workspaceKey("getAcpPresets"), queryFn: api.listAcpPresets });
  const { data: uiState } = useQuery(getUiStateQuery());
  const withAlert = async (action: () => Promise<unknown>) => {
    try { await action(); }
    catch (error) { showAlert(error instanceof Error ? error.message : String(error), "error"); }
  };

  const load = (retryRejected = false) => {
    void refreshHarnesses(true, retryRejected).catch(() => {});
  };

  const orderedHarnesses = sortHarnesses(harnesses ?? []);
  const opencode = orderedHarnesses.find((h) => h.id === "opencode");
  const records = [...(providers.data ?? [])].sort((a, b) => providerRank(a) - providerRank(b));
  const works = (h: Harness) => h.agentReady && !h.authCheckFailed;
  const recorded = (id: string) => id === "opencode"
    || records.some((record) => record.id === id || record.canonical === id)
    || Boolean(endpoints.data?.some((connection) => connection.id === id));
  const signIns = opencode && works(opencode) ? [...(opencode.account?.split(", ") ?? []), ...opencode.models.map((model) => model.id.split("/")[0])] : [];
  const found: FoundProvider[] = !opencode?.installed ? []
    : opencode.foundProviders ?? [...new Set(signIns)].filter((id) => id && !recorded(id)).map((id) => ({ id, sources: ["catalog"], removable: false }));
  const kept = (h: Harness) => Boolean(h.profile || keptInstall(h) || definitions.data?.some((definition) => definition.id === h.id));
  const signedIn = (h: Harness) => !(h.profile || keptInstall(h)) || h.authState !== "needsLogin" || listedSignedOut(h);
  const rows = orderedHarnesses
    .filter((h) => harnessKey(h) !== adding && signedIn(h))
    .filter((h) => kept(h) || listedSignedOut(h)
      || (h.id === "opencode" ? (records.length > 0 || found.length > 0) && (h.installBroken || h.needsConfigRepair || (!h.agentReady && !h.catalogPending)) : works(h)))
    .filter((h, index, all) => h.profile || !h.setupUrl || all.findIndex((other) => other.setupUrl === h.setupUrl) === index);
  const offersFreeModels = opencode?.installed && !opencode.installBroken;
  const freeModels = opencode?.models.filter((model) => model.id.startsWith("opencode/")) ?? [];
  const listed = (provider: string) => `opencode:${provider}` !== adding;
  const empty = rows.length === 0 && !records.length && !endpoints.data?.length && !found.length && !offersFreeModels;

  const openAcp = (definition?: AcpDefinition) => showCustomDialog({
    component: AcpHarnessDialog,
    props: {
      customOnly: !definition,
      definition,
      onSaved: (id) => {
        onboarding?.onAdded({ harness: id });
        load(true);
      },
    },
    onConfirm: (save) => save(),
    onCancel: "close",
  });
  const openAuth = (harness: Harness) => showCustomDialog({
    component: AcpAuthDialog,
    props: { remote, harness },
    onConfirm: () => {},
    onCancel: "close",
  });
  const openSetup = (harness: Harness, options: { action?: SetupAction } = {}) => {
    const commands = queryClient.getQueryData(getHarnessSetupCommandsQuery().queryKey)?.[harness.id];
    if (remote || !commands) return;
    showCustomDialog({
      component: HarnessSetupDialog,
      props: { harness, commands, onAuth: openAuth, ...options },
      onConfirm: () => {},
      onCancel: "close",
    });
  };
  const openReplaceKey = (provider: OpenCodeProvider) => {
    const { tile, key } = providerTile(provider);
    const save = async (apiKey: string) => {
      await api.replaceOpenCodeProviderKey(provider.id, apiKey);
      void refreshHarness("opencode").catch(() => {});
    };
    showCustomDialog({
      component: KeyDialog,
      props: { name: provider.name, icon: provider.icon ?? undefined, tile, method: key, save },
      onConfirm: (run) => run(),
      onCancel: "close",
    });
  };
  const openCodexKey = (profile: Pick<AgentProfile, "id" | "name" | "icon">, adding = false) => {
    const save = async (apiKey: string) => { await api.setAgentProfileKey(profile.id, apiKey); };
    showCustomDialog({
      component: KeyDialog,
      props: { name: profile.name, icon: profile.icon, tile: profileTile("codex"), method: CODEX_KEY, adding, save },
      onConfirm: (run) => run(),
      onCancel: "close",
    });
  };
  const signInAgain = async (provider: OpenCodeProvider) => {
    const start = async () => {
      const method = (await api.getOpenCodeIntegrations()).find((item) => item.id === provider.id)?.methods.find((item) => item.type === "oauth");
      if (!method?.id) throw new Error(m.add_agent_oauth_unavailable({ name: provider.name }));
      return api.startOpenCodeSignIn({ integration: provider.id, method: method.id, name: provider.name, ...(provider.icon ? { icon: provider.icon } : {}) });
    };
    await withAlert(async () => {
      const first = await start();
      showCustomDialog({
        component: OpenCodeSignInDialog,
        props: { name: provider.name, first, start },
        onConfirm: () => { void refreshHarness("opencode").catch(() => {}); },
        onCancel: "disable",
      });
    });
  };
  const confirmRemove = (name: string, action: () => Promise<unknown>, description = m.settings_remove_agent_description()) => showConfirmDialog({
    title: m.settings_remove_agent_title({ name }),
    description,
    destructive: true,
    confirmLabel: m.chat_panel_remove(),
    onConfirm: async () => { await action(); },
    onCancel: "close",
  });
  const openAdd = (tile?: string) => showCustomDialog({
    component: AddAgentDialog,
    props: { remote, host: onboarding?.host ?? host, tile, hideRecommended: Boolean(onboarding), onCustomAcp: () => openAcp(), onEditAcp: openAcp, onAdding: setAdding },
    onConfirm: (added) => onboarding?.onAdded(added),
    onCancel: "disable",
  });
  const saver = (write: (changes: RecordChanges) => Promise<unknown>, queryKey: readonly unknown[]) => async (changes: RecordChanges) => {
    await write(changes);
    await queryClient.refetchQueries({ queryKey });
  };

  const hidden = uiState?.hiddenAgents ?? [];
  const legacyFound = hidden.includes("opencode") ? found.map((provider) => `opencode:${provider.id}`) : [];
  const turnedOff = new Set([...hidden, ...legacyFound]);
  const othersOn = (turningOff?: string) => {
    const agents = pickerAgents((harnesses ?? []).map((h) => ({ ...h, off: false, offProviders: [] })), records, endpoints.data ?? []);
    return agents.some((agent) => agent.provider !== "opencode" && agent.key !== turningOff && !turnedOff.has(agent.key));
  };
  const switchAgent = (key: string, on: boolean) => {
    if (!uiState) return;
    const current = [...hidden.filter((id) => id !== "opencode" || !key.startsWith("opencode:")), ...(key.startsWith("opencode:") ? legacyFound : [])];
    const hiddenAgents = on ? current.filter((id) => id !== key) : [...new Set([...current, key])];

    const freeModelsBack = !on && !othersOn(key) && !uiState.opencodeFreeModels;
    const reload = freeModelsBack ? () => load() : () => void queryClient.invalidateQueries({ queryKey: getHarnessesQuery().queryKey });
    mutUpdateUiState.runWithOptions(workspace, { hiddenAgents, ...(freeModelsBack ? { opencodeFreeModels: true } : {}) }, { onSuccessData: reload });
  };
  const freeModelsLocked = !othersOn();
  const agentSwitch = (key: string, name: string) => uiState && (
    <Switch type="button" checked={!turnedOff.has(key)} aria-label={m.settings_agent_use({ name })} onClick={() => switchAgent(key, turnedOff.has(key))} />
  );

  const expandable = !onboarding;
  const rowProps = (id: string) => ({
    expandable,
    expanded: active === id,
    controls: elementId(`agent-details-${id}`),
    onToggle: () => setActive((current) => current === id ? null : id),
  });
  const saveLabel = (key: string, ownName: string, queryKey: readonly unknown[], definition?: AcpDefinition) => saver(async ({ name, icon, logo }) => {
    if (definition && name !== undefined) {
      const { id, ...fields } = definition;
      await mutSaveAcpHarness.runAsHeadlessPromise(workspace, { ...fields, name }, id, {});
    }
    const label = {
      ...(name !== undefined && !definition ? { name: name === ownName ? null : name } : {}),
      ...(icon ? { icon } : {}),
      ...(logo !== undefined ? { logo } : {}),
    };
    if (Object.keys(label).length) await api.updateAgent(key, label);
  }, queryKey);

  const harnessRow = (h: Harness) => {
    const commands = setupCommands.data?.[h.id];
    const status = harnessStatus(h);
    const signedOut = !h.catalogPending && (!h.agentReady || Boolean(h.authCheckFailed));
    const available = modelsAvailable(agentModelLines(h.id, h.models).length);
    const openSignIn = h.authState === "needsLogin" ? signIn(h) : undefined;
    const signInButton = openSignIn && (
      <Button size="small" onClick={openSignIn} aria-haspopup="dialog">{m.harness_setup_login()}</Button>
    );
    if (h.profile) {
      const { profile } = h;
      const remove = () => confirmRemove(profile.name, () => api.removeAgentProfile(profile.id));
      const account = [h.accountName ?? h.account, h.plan].filter(Boolean).join(" · ") || (h.authMethod === "apiKey" ? m.onboarding_api_key() : status.label);
      return (
        <RecordRow
          key={profile.id}
          {...rowProps(profile.id)}
          {...harnessMark(h)}
          name={profile.name}
          detail={signedOut ? status.label : h.agentReady && h.models.length > 0 ? `${account} · ${available}` : account}
          warn={signedOut}
          off={turnedOff.has(profile.id)}
          action={<>{signInButton}{agentSwitch(profile.id, profile.name)}</>}
          logo={profile.logo}
          onRemove={remove}
          onSave={saver((changes) => api.updateAgent(profile.id, changes), harnessesOptions.queryKey)}
        >
          <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
            {h.account && <><span className="k">{m.settings_page_account()}</span><span className="v">{h.account}</span></>}
            {h.plan && <><span className="k">{m.settings_page_plan()}</span><span className="v">{h.plan}</span></>}
            <span className="k">{m.settings_page_version()}</span>
            <span className="v">{h.version ?? "—"}{h.managed && ` · ${m.settings_page_installed_by_openresearch()}`}</span>
            <span className="k">{m.settings_page_agent_models()}</span>
            <span className="v">{h.models.length > 0 ? <ModelCount harness={h.id} models={h.models} /> : h.agentReady ? m.settings_no_models() : m.settings_none()}</span>
          </div>
          <div className="mt-3 flex items-center gap-2">
            {!remote && h.id === "codex" && h.authMethod === "apiKey" && <Button size="small" onClick={() => openCodexKey(profile)} aria-haspopup="dialog">{m.settings_replace_key()}</Button>}
            <Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>
          </div>
        </RecordRow>
      );
    }
    const acp = definitions.data?.find((definition) => definition.id === h.id);
    const action = !openSignIn && !h.agentReady && !h.catalogPending && !h.id.startsWith("acp:") && Boolean(canConfigureHarness(h, remote, commands));
    const noModels = h.agentReady && !h.models.length;
    const account = [h.accountName, h.plan].filter(Boolean).join(" · ") ||
      (h.accountLoading
        ? m.onboarding_loading_account()
        : claudeProviderLabel(h) ||
          (h.authMethod === "apiKey" ? m.onboarding_api_key() : h.authMethod === "local" ? m.projects_local() : status.label));
    const detail = h.authCheckFailed || !h.agentReady
        ? status.label
        : noModels ? m.settings_no_models()
        : `${account} · ${available}`;
    const ownName = presets.data?.find((preset) => preset.setupUrl === h.setupUrl)?.name ?? h.name;
    const name = h.label?.name ?? ownName;
    const switchable = h.id !== "opencode";
    const replaceKey = h.id.startsWith("acp:") && Boolean(h.authEnvKey) && h.agentReady && !h.catalogPending;
    const showCodexKey = !remote && h.id === "codex" && Boolean(h.authEnvKey) && (h.authState === "needsLogin" || h.authMethod === "apiKey");
    const remove = acp ? () => confirmRemove(name, () => mutRemoveAcpHarness.runAsHeadlessPromise(workspace, acp.id, {}))
      : keptInstall(h) ? () => confirmRemove(name, async () => { await api.removeHarnessInstall(h.id); await refreshHarness(h.id).catch(() => {}); })
      : undefined;
    return (
      <RecordRow
        key={h.id}
        {...rowProps(h.id)}
        {...harnessMark(h)}
        name={name}
        detail={detail}
        off={switchable && turnedOff.has(h.id)}
        warn={Boolean(h.authCheckFailed) || (!h.agentReady && !h.catalogPending) || noModels}
        action={<>
          {signInButton}
          {action && (
            <Button size="small" onClick={() => openSetup(h)} disabled={!commands} aria-haspopup="dialog">
              <SquareTerminal size={14} />
              {h.authState === "unsupported" ? m.harness_setup_update() : m.harness_setup_install()}
            </Button>
          )}
          {switchable && agentSwitch(h.id, name)}
        </>}
        logo={h.label?.logo}
        onRemove={remove}
        onSave={saveLabel(h.id, ownName, harnessesOptions.queryKey, acp)}
      >
        {((!remote && h.adapterMissing) || (h.id.startsWith("acp:") && !h.adapterMissing && !h.agentReady && !h.catalogPending) || acp) && (
          <div className="mb-3 flex items-center gap-2.5">
            {!remote && h.adapterMissing && <Button size="small" onClick={() => openSetup(h)} disabled={!commands} aria-haspopup="dialog"><SquareTerminal size={14} />{m.acp_install_adapter()}</Button>}
            {h.id.startsWith("acp:") && !h.adapterMissing && !h.agentReady && !h.catalogPending && <Button size="small" onClick={() => openAuth(h)} aria-haspopup="dialog">{status.label}</Button>}
            {acp && <><Button size="small" onClick={() => openAcp(acp)}>{m.activity_edit()}</Button><Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button></>}
          </div>
        )}
        <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
          {(acp || !h.managed) && (
            <>
              <span className="k">{acp ? m.acp_executable() : m.settings_page_binary()}</span>
              <span className="v">{acp ? formatAcpCommand(acp.executable, acp.arguments ?? []) : h.binPath ?? m.settings_not_found_on_path()}</span>
            </>
          )}
          <span className="k">{m.settings_page_version()}</span>
          <span className="v">{h.version ?? "—"}{h.managed && ` · ${m.settings_page_installed_by_openresearch()}`}</span>
          {(h.authMethod === "apiKey" || h.authMethod === "thirdParty" || h.authMethod === "local" || claudeProviderLabel(h)) && (
            <>
              <span className="k">{m.settings_page_auth()}</span>
              <span className="v"><AuthLabel h={h} /></span>
            </>
          )}
          {h.account && h.id !== "opencode" && (
            <>
              <span className="k">{m.settings_page_account()}</span>
              <span className="v">{h.account}</span>
            </>
          )}
          {h.org && (
            <>
              <span className="k">{m.settings_page_org()}</span>
              <span className="v">{h.org}</span>
            </>
          )}
          <span className="k">{m.settings_page_agent_models()}</span>
          <span className="v">
            {h.catalogPending
              ? m.onboarding_checking()
              : h.models.length > 0
              ? <ModelCount harness={h.id} models={h.models} />
              : noModels ? m.settings_no_models() : m.settings_none()}
          </span>
        </div>
        {acp ? (h.agentNote || !h.agentReady ? <p className={cn(SETTINGS_NOTE_CLASS_NAME, "text-sm")}>{h.agentNote ?? m.acp_setup_help()}</p> : null) : <RunnableNote
          note={h.agentNote}
          className={cn(SETTINGS_NOTE_CLASS_NAME, "text-sm")}
          disabled={remote}
          resolve={(command) => harnessSetupPath(h, commands, command) ?? settingsCommandPath(command)}
          onRun={(command, path) => setupRun.start(command, path, h.id)}
        />}
        {!h.installed && h.needsConnectionAdapter && <p className={cn(SETTINGS_NOTE_CLASS_NAME, "text-sm")}>{m.acp_adapter_help({ name: h.name })}</p>}
        {(replaceKey || showCodexKey || (remove && !acp)) && (
          <div className="mt-3 flex items-center gap-2">
            {showCodexKey && <Button size="small" onClick={() => openCodexKey({ id: h.id, name, icon: h.label?.icon }, h.authMethod !== "apiKey")} aria-haspopup="dialog">{h.authMethod === "apiKey" ? m.settings_replace_key() : m.onboarding_api_key()}</Button>}
            {replaceKey && <Button size="small" onClick={() => openAuth(h)} aria-haspopup="dialog">{m.settings_replace_key()}</Button>}
            {remove && !acp && <Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>}
          </div>
        )}
      </RecordRow>
    );
  };

  const providerRow = (provider: OpenCodeProvider) => {
    const { key } = providerTile(provider);
    const kind = provider.kind === "oauth" ? m.add_agent_signed_in() : key ? keyKind(key) : m.add_agent_api_key();
    const installs = !opencode?.installed && !remote && opencode && setupCommands.data?.opencode;
    const models = opencode?.models.filter((model) => model.id.startsWith(`${provider.id}/`)) ?? [];
    const missing = Boolean(opencode?.installed && !opencode.catalogPending && models.length === 0);
    const lineCount = agentModelLines("opencode", models).length;
    const remove = () => confirmRemove(provider.name, () => api.removeOpenCodeProvider(provider.id));
    const detail = !opencode?.installed ? m.settings_needs_opencode()
      : opencode.catalogPending ? m.common_checking()
        : lineCount > 0 ? modelsAvailable(lineCount)
          : m.settings_no_models();
    return (
      <RecordRow
        key={provider.id}
        {...rowProps(`provider:${provider.id}`)}
        {...providerMark(provider)}
        name={provider.name}
        detail={`${kind} · ${detail}`}
        off={turnedOff.has(`opencode:${provider.id}`)}
        warn={missing}
        action={<>
          {installs && <Button size="small" onClick={() => openSetup(opencode)} aria-haspopup="dialog"><SquareTerminal size={14} />{m.harness_setup_install()}</Button>}
          {agentSwitch(`opencode:${provider.id}`, provider.name)}
        </>}
        logo={provider.logo ?? undefined}
        onRemove={remove}
        onSave={saver((changes) => api.updateAgent(`opencode:${provider.id}`, changes), providersOptions.queryKey)}
      >
        <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
          {provider.keyEnding && <><span className="k">{m.onboarding_api_key()}</span><span className="v">{m.settings_key_ending({ ending: provider.keyEnding })}</span></>}
          {opencode?.installed && (
            <>
              <span className="k">{m.settings_page_version()}</span>
              <span className="v">{m.settings_runs_on_opencode({ version: opencodeVersion(opencode) ?? "—" })}{opencode.managed && ` · ${m.settings_page_installed_by_openresearch()}`}</span>
            </>
          )}
          {models.length > 0 && <><span className="k">{m.settings_page_agent_models()}</span><span className="v"><ModelCount harness="opencode" models={models} /></span></>}
        </div>
        <div className="mt-3 flex items-center gap-2">
          {!remote && provider.kind === "key" && <Button size="small" onClick={() => openReplaceKey(provider)} aria-haspopup="dialog">{m.settings_replace_key()}</Button>}
          {!remote && provider.kind === "oauth" && missing && <Button size="small" onClick={() => void signInAgain(provider)} aria-haspopup="dialog">{m.harness_setup_login()}</Button>}
          <Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>
        </div>
      </RecordRow>
    );
  };

  const endpointRow = (connection: LocalModelConnection) => (
    <EndpointRow
      key={connection.id}
      {...rowProps(`endpoint:${connection.id}`)}
      connection={connection}
      harnessReady={opencode?.agentReady ?? false}
      availableModels={opencode?.models.map((model) => model.id) ?? []}
      checking={opencode?.catalogPending ?? false}
      unknown={Boolean(harnessesError)}
      disabled={remote}
      off={turnedOff.has(`opencode:${connection.id}`)}
      action={agentSwitch(`opencode:${connection.id}`, connection.name)}
      onSave={saver((changes) => api.updateAgent(`opencode:${connection.id}`, changes), endpointsOptions.queryKey)}
      onRemove={() => confirmRemove(connection.name, () => mutRemoveLocalModel.runAsHeadlessPromise(workspace, connection.id, {}))}
    />
  );

  const foundRow = (provider: FoundProvider) => {
    const key = `opencode:${provider.id}`;
    const look = foundProviderMark(provider);
    const models = opencode?.models.filter((model) => model.id.startsWith(`${provider.id}/`)) ?? [];
    const lineCount = agentModelLines("opencode", models).length;
    const has = (source: FoundProvider["sources"][number]) => provider.sources.includes(source);
    const where = has("config") ? m.settings_found_config()
      : has("auth") ? m.settings_found_signed_in()
        : m.settings_found_opencode();
    const count = opencode?.catalogPending ? m.common_checking()
      : lineCount > 0 ? modelsAvailable(lineCount) : m.settings_no_models();
    const file = provider.configPath && <code className="wrap-anywhere">{provider.configPath}</code>;
    const remove = provider.removable && !remote && !opencode?.catalogPending
      ? () => confirmRemove(look.name, () => api.removeFoundProvider(provider.id), m.settings_remove_found_description())
      : undefined;
    return (
      <RecordRow
        key={key}
        {...rowProps(key)}
        icon={look.icon}
        brand={look.brand}
        name={look.name}
        detail={`${where} · ${count}`}
        off={turnedOff.has(key)}
        warn={false}
        action={agentSwitch(key, look.name)}
        logo={provider.label?.logo}
        onRemove={remove}
        onSave={saveLabel(key, look.name, harnessesOptions.queryKey)}
      >
        <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
          {provider.baseUrl && <><span className="k">{m.local_models_address()}</span><span className="v wrap-anywhere">{provider.baseUrl}</span></>}
          {provider.env?.length ? (
            <>
              <span className="k">{m.onboarding_api_key()}</span>
              <span className="v">{provider.env.join(", ")}</span>
            </>
          ) : null}
          {file && <><span className="k">{m.settings_found_config_file()}</span><span className="v">{file}</span></>}
          {models.length > 0 && <><span className="k">{m.settings_page_agent_models()}</span><span className="v"><ModelCount harness="opencode" models={models} /></span></>}
        </div>
        {!provider.removable && provider.configPath && <p className={cn(SETTINGS_NOTE_CLASS_NAME, "text-sm")}>{m.settings_found_config_note({ path: ltr(provider.configPath) })}</p>}
        {remove && (
          <div className="mt-3 flex items-center gap-2">
            <Button size="small" onClick={remove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>
          </div>
        )}
      </RecordRow>
    );
  };

  const addButton = <Button onClick={() => openAdd()} disabled={!harnesses} aria-haspopup="dialog"><Plus size={14} />{m.harness_add()}</Button>;
  const anyAdded = rows.length > 0 || records.length > 0 || Boolean(endpoints.data?.length) || found.length > 0;
  const otherProviders = (
    <span aria-hidden="true" className="flex shrink-0">
      {(["deepseek", "kimi", "grok"] as const).map((brand) => (
        <span key={brand} className="-ms-2 grid size-6 place-items-center rounded-full border border-border bg-background first:ms-0">
          <BrandMark brand={brand} size={14} />
        </span>
      ))}
    </span>
  );
  const list = onboarding ? (
    <>
      <h3 className={cn(SECTION_CLASS_NAME, "mt-0")}>{m.onboarding_installed()}</h3>
      {/* Shown as on while OpenCode installs: onboarding waits for it before a first chat that needs it. */}
      <FreeModelsRow expandable={false} models={freeModels} locked={freeModelsLocked} install={offersFreeModels || onboarding.freeModels.installing ? undefined : onboarding.freeModels} onChange={() => load()} />
      {rows.map(harnessRow)}
      {records.filter((provider) => listed(provider.id)).map(providerRow)}
      {found.filter((provider) => listed(provider.id)).map(foundRow)}
      {endpoints.data?.filter((connection) => listed(connection.id)).map(endpointRow)}
      <h3 className={cn(SECTION_CLASS_NAME, "mt-8")}>{anyAdded ? m.onboarding_sign_in_more_accounts() : m.onboarding_sign_in_ai_provider()}</h3>
      <ChoiceGrid featured columns={3} choices={RECOMMENDED_TILES.map((tile) => ({ key: tile.id, name: tile.name, blurb: tile.blurb?.(), mark: <TileMark tile={tile} size={24} />, select: () => openAdd(tile.id) }))} />
      <div className="mt-2">
        <ChoiceGrid columns={2} choices={[
          { key: "endpoint", name: m.local_models_custom_endpoint(), blurb: m.add_agent_endpoint_blurb(), mark: <Link2 size={24} className="shrink-0" aria-hidden="true" />, select: () => openAdd("endpoint") },
          { key: "other", name: m.add_agent_other_providers(), blurb: m.onboarding_other_providers_blurb(), mark: otherProviders, select: () => openAdd() },
        ]} />
      </div>
    </>
  ) : empty && definitions.data && !definitions.isError ? (
    <p className="text-sm text-subtext">{m.harness_none_added()}</p>
  ) : (
    <div className="mt-5">
      {offersFreeModels && <FreeModelsRow models={freeModels} locked={freeModelsLocked} onChange={() => load()} />}
      {rows.map(harnessRow)}
      {records.filter((provider) => listed(provider.id)).map(providerRow)}
      {found.filter((provider) => listed(provider.id)).map(foundRow)}
      {endpoints.data?.filter((connection) => listed(connection.id)).map(endpointRow)}
    </div>
  );

  const catalogError = !harnesses && harnessesError;
  const retry = catalogError || (onboarding && (refresh.isPending || refresh.error));
  const refreshLabel = retry ? m.app_retry() : onboarding ? null : m.settings_page_refresh();

  return (
    <>
      {catalogError && !refresh.error && <p role="alert" className="text-sm text-accent-red">{catalogError.message}</p>}
      <div className="my-3 flex flex-wrap items-start gap-2 empty:hidden">
        {!onboarding && addButton}
        <RefreshAgents refresh={refresh} label={refreshLabel} />
      </div>
      {definitions.isError && <p role="alert" className="text-sm text-accent-red">{m.acp_definitions_load_failed()} <Button variant="ghost" onClick={() => void definitions.refetch()}>{m.app_retry()}</Button></p>}
      {harnesses ? list : !catalogError && (
        <LoadingRow><Spinner /> {m.settings_page_detecting_harnesses()}</LoadingRow>
      )}
      {setupRun.run && <CommandRunTerminal run={setupRun.run} onComplete={() => load(true)} onClose={setupRun.clear} />}
    </>
  );
}

function AgentRowButton({ expanded, controls, onToggle, mark, name, detail, warn, spaceForAction }: {
  expanded: boolean;
  controls: string;
  onToggle: () => void;
  mark: ReactNode;
  name: string;
  detail: ReactNode;
  warn: boolean;
  spaceForAction: boolean;
}) {
  return (
    <button
      type="button"
      onClick={onToggle}
      aria-expanded={expanded}
      aria-controls={controls}
      className={cn(AGENT_ROW_CLASS_NAME, "w-full text-start text-text hover:bg-surface focus-visible:outline-2 focus-visible:outline-solid focus-visible:outline-focus focus-visible:outline-offset-[-2px]")}
    >
      {mark}
      <span className={cn("flex min-w-0 flex-1 flex-col gap-0.5", spaceForAction && "me-26")}>
        <span className="font-medium">{name}</span>
        <span dir="auto" className={cn("wrap-anywhere text-sm", warn ? "text-accent-amber" : "text-subtext")}>{detail}</span>
      </span>
      <ChevronDown size={16} aria-hidden="true" className={cn("shrink-0 text-muted", expanded && "rotate-180")} />
    </button>
  );
}

type RecordChanges = { name?: string; icon?: AgentIcon; logo?: string | null };

function ModelCount({ harness, models }: { harness: string; models: HarnessModel[] }) {
  const lines = agentModelLines(harness, models);
  const shown = lines.slice(0, 15).map((line) => tidyModelName(line.label));
  const more = lines.length - shown.length;
  return (
    <Tooltip content={[...shown, ...(more > 0 ? [m.add_agent_models_more({ count: fmtNumber(more) })] : [])].join("\n")} className="rounded-sm">
      <span className="underline decoration-muted decoration-dotted underline-offset-4">{modelsAvailable(lines.length)}</span>
    </Tooltip>
  );
}

function RecordRow({ expandable, expanded, controls, onToggle, icon, brand, logo, name, detail, off = false, warn, action, onRemove, onSave, children }: {
  expandable: boolean;
  expanded: boolean;
  controls: string;
  onToggle: () => void;
  icon: AgentIcon;
  brand: Logo;
  logo?: string;
  name: string;
  detail: ReactNode;
  off?: boolean;
  warn: boolean;
  action: ReactNode;
  onRemove?: () => void;
  onSave: (changes: RecordChanges) => Promise<void>;
  children: ReactNode;
}) {
  const [picked, setPicked] = useState<{ icon: AgentIcon; logo?: string | null } | null>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const latestIcon = useRef(0);
  const shownLogo = picked?.logo === undefined ? logo : picked.logo ?? undefined;
  const shownBrand = (picked?.logo && logoMark(picked.logo)) || brand;
  const shownDetail = off && !warn ? m.settings_agent_off() : detail;
  const save = (changes: RecordChanges) => onSave(changes).catch((error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error"));
  const rename = () => {
    const next = draft?.trim();
    if (!next || next === name) { setDraft(null); return; }
    void save({ name: next }).finally(() => setDraft(null));
  };

  if (!expandable && !warn) {
    return (
      <div className={AGENT_CARD_CLASS_NAME}>
        <div className={AGENT_ROW_CLASS_NAME}>
          <AgentIconTile icon={icon} brand={brand} outline={false} />
          <span className="flex min-w-0 flex-1 flex-col gap-0.5">
            <span className="font-medium">{name}</span>
            <span dir="auto" className="wrap-anywhere text-sm text-subtext">{shownDetail}</span>
          </span>
          {(action || onRemove) && (
            <div className="flex shrink-0 items-center gap-2">
              {action}
              {onRemove && (
                <Tooltip interactive content={m.settings_remove_agent({ name: ltr(name) })}>
                  <IconButton className="[&:hover:not(:disabled)]:text-accent-red" aria-label={m.settings_remove_agent({ name: ltr(name) })} aria-haspopup="dialog" onClick={onRemove}>
                    <X size={16} />
                  </IconButton>
                </Tooltip>
              )}
            </div>
          )}
        </div>
      </div>
    );
  }
  return (
    <div className={AGENT_CARD_CLASS_NAME}>
      <div className="relative">
        <AgentRowButton expanded={expanded} controls={controls} onToggle={onToggle} mark={<AgentIconTile icon={picked?.icon ?? icon} brand={shownBrand} />} name={draft?.trim() || name} detail={shownDetail} warn={warn} spaceForAction={Boolean(action)} />
        {action && <div className="absolute end-10.25 top-1/2 flex -translate-y-1/2 items-center gap-2">{action}</div>}
      </div>
      <div id={controls} hidden={!expanded} className="px-3.5 pb-4 pt-2">
        {expanded && (
          <>
            <div className="mb-4 flex items-end gap-3">
              <AgentIconButton
                value={picked?.icon ?? icon}
                brand={shownBrand}
                logo={shownLogo}
                onChange={(next, nextLogo) => {
                  const pick = ++latestIcon.current;
                  setPicked({ icon: next, logo: nextLogo });
                  void save({ icon: next, ...(nextLogo !== undefined ? { logo: nextLogo } : {}) }).finally(() => { if (latestIcon.current === pick) setPicked(null); });
                }}
              />
              <label className="grid min-w-0 flex-1 gap-1 text-sm text-subtext">
                <span>{m.agent_name()}</span>
                <Input
                  value={draft ?? name}
                  maxLength={80}
                  onChange={(event) => setDraft(event.target.value)}
                  onBlur={rename}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") event.currentTarget.blur();
                    else if (event.key === "Escape") setDraft(null);
                  }}
                />
              </label>
            </div>
            {children}
          </>
        )}
      </div>
    </div>
  );
}

function EndpointRow({ connection, harnessReady, availableModels, checking, unknown, disabled, action, onSave, onRemove, ...row }: {
  expandable: boolean;
  expanded: boolean;
  controls: string;
  onToggle: () => void;
  off: boolean;
  action: ReactNode;
  connection: LocalModelConnection;
  harnessReady: boolean;
  availableModels: string[];
  checking: boolean;
  unknown: boolean;
  disabled: boolean;
  onSave: (changes: RecordChanges) => Promise<void>;
  onRemove: () => void;
}) {
  const { checkLocalModel } = useWorkspace().api;
  const { refreshHarnesses } = useWorkspace().queries;

  const probe = useMutation({ mutationFn: async () => {
    try { await checkLocalModel(connection.id); }
    finally { await refreshHarnesses(true); }
  } });
  const modelIds = Object.keys(connection.models);
  const connected = modelIds.length > 0 && harnessReady && modelIds.every((id) => availableModels.includes(`${connection.id}/${id}`));
  const pending = probe.isPending || checking;
  const status = pending ? m.common_checking() : unknown ? m.settings_page_unknown() : connected ? m.local_models_connected() : m.model_picker_unavailable();
  return (
    <RecordRow
      {...row}
      {...endpointMark(connection)}
      name={connection.name}
      detail={[status, modelIds.join(", ")].filter(Boolean).join(" · ")}
      warn={!pending && !unknown && !connected && !row.off}
      action={action}
      logo={connection.logo ?? undefined}
      onRemove={disabled ? undefined : onRemove}
      onSave={onSave}
    >
      <div className={cn(KV_CLASS_NAME, "[&_.v]:text-sm")}>
        <span className="k">{m.local_models_address()}</span>
        <span className="v">{connection.baseUrl}</span>
        <span className="k">{m.settings_page_agent_models()}</span>
        <span className="v">{modelIds.join(", ") || m.settings_none()}</span>
      </div>
      {probe.error && !connected && <p className="mt-2 mb-0 text-sm text-accent-red" role="alert">{probe.error.message}</p>}
      <div className="mt-3 flex items-center gap-2">
        <Button size="small" disabled={disabled || probe.isPending} onClick={() => probe.mutate()}><RefreshCw size={14} />{m.onboarding_re_check()}</Button>
        <Button size="small" disabled={disabled} onClick={onRemove} aria-haspopup="dialog">{m.chat_panel_remove()}</Button>
      </div>
    </RecordRow>
  );
}

const FEATURED_FREE_LABS: readonly string[] = ["deepseek", "thinkingmachines"];

type FreeModelsInstall = { error: string | null; onInstall: () => void };

function FreeModelsRow({ expandable = true, models, locked, install, onChange }: {
  expandable?: boolean;
  models: HarnessModel[];
  locked: boolean;
  install?: FreeModelsInstall;
  onChange: () => void;
}) {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  if (!uiState) return null;
  const end = expandable ? "me-6.5" : undefined;

  const labRank = (model: HarnessModel) => {
    const rank = FEATURED_FREE_LABS.indexOf(modelLab(model, "opencode") ?? "");
    return rank < 0 ? FEATURED_FREE_LABS.length : rank;
  };
  const named = agentModelLines("opencode", models)
    .filter((line) => modelLab(line.offers[0].model, "opencode"))
    .sort((a, b) => labRank(a.offers[0].model) - labRank(b.offers[0].model))
    .slice(0, 2);
  const slot = "\u0000";
  const sentence = m.settings_free_models_list({ first: slot, second: slot }).split(slot);
  const description = named.length === 2 ? sentence.flatMap((text, index) => {
    const line = named.at(index);
    const model = line && (
      <span key={line.key} className="inline-flex items-center gap-1 align-bottom text-text">
        <ModelMark model={line.offers[0].model} harness="opencode" size={12} />{tidyModelName(line.label)}
      </span>
    );
    return model ? [text, model] : [text];
  }) : m.settings_free_models_description();
  return (
    <div className={AGENT_CARD_CLASS_NAME}>
      <div className={AGENT_ROW_CLASS_NAME}>
        <AgentIconTile {...FREE_MODELS_MARK} outline={expandable} />
        <div className="flex min-w-0 flex-1 flex-col gap-0.5">
          <div className="font-medium">{m.settings_free_models()}</div>
          <p className={cn("m-0 text-sm text-pretty", install?.error ? "text-accent-amber" : "text-subtext")}>{install?.error ?? description}</p>
        </div>
        {install ? (
          <Button size="small" className={end} onClick={install.onInstall}>{install.error ? m.app_retry() : m.harness_setup_install()}</Button>
        ) : locked && uiState.opencodeFreeModels ? (
          <Tooltip interactive content={m.settings_free_models_locked()} className={cn("rounded-full", end)}>
            <Switch type="button" className="cursor-default opacity-45" checked aria-disabled aria-label={m.settings_free_models()} aria-description={m.settings_free_models_locked()} />
          </Tooltip>
        ) : (
          <Switch
            type="button"
            className={end}
            checked={uiState.opencodeFreeModels}
            aria-label={m.settings_free_models()}
            onClick={() => mutUpdateUiState.runWithOptions(workspace, { opencodeFreeModels: !uiState.opencodeFreeModels }, { onSuccessData: onChange })}
          />
        )}
      </div>
    </div>
  );
}

function NestedDelegationRow() {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  if (!uiState) return null;
  return (
    <div className={cn(PROJECT_DEFAULT_ROW_CLASS_NAME, "mt-4")}>
      <div>
        <div className="project-default-title text-base font-medium">{m.settings_nested_subagents()}</div>
        <p>{m.settings_nested_subagents_description()}</p>
      </div>
      <Switch
        type="button"
        checked={uiState.nestedDelegation}
        aria-label={m.settings_nested_subagents()}
        onClick={() => mutUpdateUiState.run(workspace, { nestedDelegation: !uiState.nestedDelegation })}
      />
    </div>
  );
}

function RunWatchingRow() {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  if (uiState?.runWatching === undefined) return null;
  return (
    <>
      <div className={cn(PROJECT_DEFAULT_ROW_CLASS_NAME, "mt-4")}>
        <div>
          <div className="project-default-title text-base font-medium">{m.settings_watch_runs()}</div>
          <p>{m.settings_watch_runs_sends()}</p>
        </div>
        <Switch
          type="button"
          checked={uiState.runWatching}
          aria-label={m.settings_watch_runs()}
          onClick={() => mutUpdateUiState.run(workspace, { runWatching: !uiState.runWatching })}
        />
      </div>
      {"keepResearching" in uiState && (
        <div className={cn(PROJECT_DEFAULT_ROW_CLASS_NAME, "mt-4")}>
          <div>
            <div className="project-default-title text-base font-medium">{m.settings_let_agents_keep_researching()}</div>
            <p>{m.settings_let_agents_keep_researching_description()}</p>
          </div>
          <Switch
            type="button"
            checked={uiState.keepResearching}
            aria-label={m.settings_let_agents_keep_researching()}
            onClick={() => mutUpdateUiState.run(workspace, { keepResearching: !uiState.keepResearching })}
          />
        </div>
      )}
    </>
  );
}

function AutoReviewerRow() {
  const workspace = useWorkspace();
  const { data: uiState } = useQuery(workspace.queries.getUiStateQuery());
  const { data: harnesses } = useQuery(workspace.queries.getHarnessesQuery());
  const opencode = harnesses?.find((h) => h.id === "opencode");
  if (!uiState || !opencode?.agentReady) return null;
  const labels = opencode.models.map((model) => tidyModelName(model.displayName ?? modelLabel(model.id)));
  const choices = [
    { id: "", label: m.settings_auto_reviewer_same() },
    ...opencode.models.map((model, index) => ({
      id: model.id,
      label: labels.filter((label) => label === labels[index]).length > 1 ? `${labels[index]} · ${model.id.split("/")[0]}` : labels[index],
    })),
  ];
  return (
    <div className={cn(PROJECT_DEFAULT_ROW_CLASS_NAME, "mt-4")}>
      <div>
        <div className="project-default-title text-base font-medium">{m.settings_auto_reviewer()}</div>
        <p>{m.settings_auto_reviewer_description()}</p>
      </div>
      <div className="w-64 shrink-0">
        <OptionPicker
          choices={choices}
          value={uiState.opencodeReviewModel ?? ""}
          searchPlaceholder={m.model_picker_search_models()}
          title={m.settings_auto_reviewer()}
          header={m.settings_auto_reviewer()}
          renderIcon={(choice) => {
            const model = opencode.models.find((item) => item.id === choice.id);
            return model ? <ModelMark model={model} harness="opencode" size={16} /> : <MessageSquare size={16} className="block shrink-0 text-muted" aria-hidden="true" />;
          }}
          variant="field"
          floating
          dropDown
          onSelect={(id) => mutUpdateUiState.run(workspace, { opencodeReviewModel: id })}
        />
      </div>
    </div>
  );
}

const COMPACTION_FIELDS = ["opencode", "codex", "claudeCode", "antigravity", "fallback"] as const;
type CompactionField = (typeof COMPACTION_FIELDS)[number];
type CompactionDraft = Record<CompactionField, string>;

function compactionDraft(settings: CompactionSettingsView): CompactionDraft {
  const value = (field: CompactionField) => settings.values[field] === settings.defaults[field] ? "" : String(settings.values[field]);
  return {
    opencode: value("opencode"),
    codex: value("codex"),
    claudeCode: value("claudeCode"),
    antigravity: value("antigravity"),
    fallback: value("fallback"),
  };
}

function CompactionSettingsSection() {
  const workspace = useWorkspace();
  const settingsQuery = useQuery(workspace.queries.getCompactionSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const [draft, setDraft] = useState<CompactionDraft>({
    opencode: "",
    codex: "",
    claudeCode: "",
    antigravity: "",
    fallback: "",
  });
  const [dirtyFields, setDirtyFields] = useState<Set<CompactionField>>(new Set());
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const formId = useId();
  const errorId = `${formId}-compaction-error`;

  useEffect(() => {
    const guard = workspace.compactionSettings;
    guard.dirty = dirtyFields.size > 0;
    guard.saving = saving;
    guard.discard = () => {
      setDirtyFields(new Set());
      setSaveError(null);
      if (settings) setDraft(compactionDraft(settings));
      guard.dirty = false;
    };
    return () => { guard.discard = undefined; };
  }, [workspace, dirtyFields, saving, settings]);

  useEffect(() => () => {
    workspace.compactionSettings.dirty = false;
    workspace.compactionSettings.saving = false;
    workspace.compactionSettings.discard = undefined;
  }, [workspace]);

  useEffect(() => {
    if (!settings) return;
    const fresh = compactionDraft(settings);
    setDraft((current) => {
      let changed = false;
      const next = { ...current };
      for (const field of COMPACTION_FIELDS) {
        if (!dirtyFields.has(field) && next[field] !== fresh[field]) {
          next[field] = fresh[field];
          changed = true;
        }
      }
      return changed ? next : current;
    });
  }, [settings, dirtyFields]);

  const labels: Record<CompactionField, string> = {
    opencode: m.settings_compaction_opencode(),
    codex: m.settings_compaction_codex(),
    claudeCode: m.settings_compaction_claude_code(),
    antigravity: m.settings_compaction_antigravity(),
    fallback: m.settings_compaction_fallback(),
  };
  const isInvalid = (field: CompactionField) => {
    const raw = draft[field].trim();
    return raw !== "" && (!/^\d+$/.test(raw) || Number(raw) < 1 || Number(raw) > 86_400);
  };
  const invalid = COMPACTION_FIELDS.some(isInvalid);
  const queryError = settingsQuery.error?.message ?? null;
  const error = saveError ?? queryError;
  const shownError = invalid ? m.settings_compaction_invalid() : error;

  const update = (field: CompactionField, value: string) => {
    setDraft((current) => ({ ...current, [field]: value }));
    setDirtyFields((current) => {
      const next = new Set(current);
      const raw = value.trim();
      const unchanged = settings && (raw === "" || /^\d+$/.test(raw)) && (raw === ""
        ? settings.values[field] === settings.defaults[field]
        : Number(raw) === settings.values[field]);
      if (unchanged) next.delete(field);
      else next.add(field);
      return next;
    });
    setSaveError(null);
  };

  const save = async () => {
    if (!settings || invalid || saving || dirtyFields.size === 0) return;
    const values = Object.fromEntries(
      COMPACTION_FIELDS.filter((field) => dirtyFields.has(field)).map((field) => {
        const raw = draft[field].trim();
        const parsed = raw === "" ? null : Number(raw);
        return [field, parsed === settings.defaults[field] ? null : parsed];
      }),
    ) as CompactionSettingsPatch;
    setSaving(true);
    setSaveError(null);
    try {
      const saved = await mutSetCompactionSettings.runAsHeadlessPromise(workspace, { values }, {});
      setDraft(compactionDraft(saved));
      setDirtyFields(new Set());
    } catch (error) {
      setSaveError(error instanceof Error ? error.message : String(error));
    } finally {
      setSaving(false);
    }
  };

  if (!settings) {
    return (
      <>
        <h3 className={cn(SECTION_CLASS_NAME, "mt-8")}>{m.settings_compaction_heading()}</h3>
        {queryError ? (
          <div className={SETTINGS_CARD_CLASS_NAME}>
            <p className="m-0 text-sm text-accent-red whitespace-pre-wrap" role="alert">{queryError}</p>
          </div>
        ) : (
          <LoadingRow><Spinner /> {m.settings_page_loading()}</LoadingRow>
        )}
      </>
    );
  }

  return (
    <>
      <h3 className={cn(SECTION_CLASS_NAME, "mt-8")}>{m.settings_compaction_heading()}</h3>
      <p className="mt-0 mb-3 text-sm text-subtext">{m.settings_compaction_description()}</p>
      <form
        className={SETTINGS_CARD_CLASS_NAME}
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        {COMPACTION_FIELDS.map((field) => {
          const label = labels[field];
          const inputId = `${formId}-${field}`;
          const fieldInvalid = isInvalid(field);
          const resetLabel = m.settings_compaction_reset_field({ field: autoDir(label) });
          const resetDisabled = saving || draft[field] === "";
          return (
            <div key={field} className={cn(PROJECT_DEFAULT_ROW_CLASS_NAME, "flex-wrap gap-y-2")}>
              <div className="min-w-40 flex-1">
                <label htmlFor={inputId} className="project-default-title block text-base font-medium">{label}</label>
                {field === "fallback" && (
                  <div className="mt-0.5 text-xs text-subtext">{m.settings_compaction_fallback_description()}</div>
                )}
              </div>
              <div className="flex shrink-0 items-center gap-2">
                <Input
                  id={inputId}
                  aria-invalid={fieldInvalid || undefined}
                  aria-describedby={fieldInvalid && shownError ? errorId : undefined}
                  type="text"
                  inputMode="numeric"
                  value={draft[field]}
                  placeholder={String(settings.defaults[field])}
                  onChange={(event) => update(field, event.target.value)}
                  disabled={saving}
                  className={cn("w-24 min-w-0", fieldInvalid && "border-accent-red focus:border-accent-red")}
                  autoComplete="off"
                />
                <span className="text-sm text-subtext">{m.settings_compaction_seconds()}</span>
                <Tooltip interactive content={resetLabel} disabled={resetDisabled}>
                  <IconButton
                    type="button"
                    size="small"
                    aria-label={resetLabel}
                    disabled={resetDisabled}
                    onClick={() => update(field, "")}
                  >
                    <RotateCcw size={14} aria-hidden="true" />
                  </IconButton>
                </Tooltip>
              </div>
            </div>
          );
        })}
        {(invalid || error) && (
          <p id={errorId} className="mt-3 mb-0 text-sm text-accent-red whitespace-pre-wrap" role="alert">{shownError}</p>
        )}
        <div className="mt-3.5 flex justify-end border-t border-t-border-variant pt-3.5">
          <Button
            type="submit"
            variant="primary"
            aria-busy={saving}
            disabled={dirtyFields.size === 0 || saving || invalid}
          >
            {saving && <Spinner />}
            {m.common_save()}
          </Button>
        </div>
      </form>
    </>
  );
}

function K8sHealthBadge({ s }: { s: K8sSettings }) {
  const p = s.preflight;
  if (!p.kubectlFound) return <Badge variant="error">{m.settings_page_kubectl_not_found()}</Badge>;
  if (!p.reachable) return <Badge variant="error">{m.settings_page_cluster_unreachable()}</Badge>;
  if (!p.canCreateJobs) return <Badge variant="error">{m.settings_page_no_job_create_permission()}</Badge>;
  if (!p.canPatchJobs) return <Badge variant="error">{m.settings_page_no_job_patch_permission()}</Badge>;
  return <Badge variant="success">{m.settings_page_connected()}</Badge>;
}

function K8sSection({
  onEditState,
}: {
  onEditState?: (state: { dirty: boolean; saving: boolean }) => void;
}) {
  const workspace = useWorkspace();
  const { getK8sSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;
  const formId = useId();

  const settingsQuery = useQuery(getK8sSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [context, setContext] = useState("");
  const [namespace, setNamespace] = useState("");
  const [saving, setSaving] = useState(false);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const previousSettings = useRef<K8sSettings | null>(null);
  useEffect(() => {
    const previous = previousSettings.current;
    previousSettings.current = settings;
    if (settings && (!previous || (
      context === (previous.context ?? "") && namespace.trim() === previous.namespace
    ))) {
      setContext(settings.context ?? "");
      setNamespace(settings.namespace);
    }
  }, [settings, context, namespace]);

  const unchanged =
    settings !== null &&
    context === (settings.context ?? "") &&
    namespace.trim() === settings.namespace;
  const dirty = settings !== null && !unchanged;

  useEffect(() => {
    onEditState?.({ dirty, saving });
  }, [dirty, saving, onEditState]);

  async function checkAgain() {
    if (checking || saving || !unchanged) return;
    setChecking(true);
    try {
      await queryClient.query({ ...getK8sSettingsQuery(), staleTime: 0 });
    } catch (err) {
      showAlert(err instanceof Error ? err.message : String(err), "error");
    } finally {
      setChecking(false);
    }
  }

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (saving || checking) return;
    setSaving(true);
    setError(null);
    try {
      const saved = await mutSaveK8sSettings.runAsHeadlessPromise(workspace, { context, namespace: namespace.trim() }, {});
      setContext(saved.context ?? "");
      setNamespace(saved.namespace);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      {loadError ? (
        <p className="m-0 text-sm text-accent-red whitespace-pre-wrap break-words">{loadError}</p>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_checking_kubectl()}
        </LoadingRow>
      ) : (
        <>
          <dl className="m-0 flex items-center justify-between gap-4 text-sm">
            <dt className="text-subtext">{m.settings_page_status()}</dt>
            <dd className="m-0">
              {checking || saving ? (
                <Badge>{m.common_checking()}</Badge>
              ) : dirty ? (
                <Badge>{m.file_viewer_unsaved()}</Badge>
              ) : (
                <K8sHealthBadge s={settings} />
              )}
            </dd>
          </dl>
          {unchanged && !checking && !saving && settings.preflight.error && (
            <p className={`${COMPUTE_DIAGNOSTIC_CLASS_NAME} break-words`}>{settings.preflight.error}</p>
          )}
          <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
            <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
              {m.settings_page_context()}
              <OptionPicker
                choices={[
                  {
                    id: "",
                    label: settings.currentContext ? m.settings_kubectl_default_context({ context: ltr(settings.currentContext) }) : m.settings_kubectl_default(),
                  },
                  ...(context && !settings.contexts.includes(context)
                    ? [{ id: context, label: m.settings_not_in_kubeconfig({ context: ltr(context) }) }]
                    : []),
                  ...settings.contexts.map((item) => ({ id: item, label: item })),
                ]}
                value={context}
                variant="field"
                dropDown
                disabled={saving || checking}
                onSelect={setContext}
              />
            </label>
            <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
              {m.settings_page_namespace()}
              <Input
                type="text"
                value={namespace}
                disabled={saving || checking}
                onChange={(e) => setNamespace(e.target.value)}
                placeholder={m.settings_page_default()}
                autoComplete="off"
                spellCheck={false}
              />
            </label>
            {error && <p className="m-0 text-sm text-accent-red whitespace-pre-wrap break-words">{error}</p>}
            <DialogActions className="flex justify-end gap-2">
              <Button type="button" onClick={() => void checkAgain()} disabled={saving || checking || !unchanged}>
                <RefreshCw size={14} /> {checking ? m.common_checking() : m.settings_check_again()}
              </Button>
              <Button variant="primary" type="submit" form={formId} disabled={saving || checking || unchanged}>
                {saving ? m.common_saving() : m.common_save()}
              </Button>
            </DialogActions>
          </form>
        </>
      )}
    </>
  );
}

function ModalSection() {
  const workspace = useWorkspace();
  const { getModalSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;
  const formId = useId();

  const sQuery = useQuery(getModalSettingsQuery());
  const s = sQuery.data ?? null;
  const [actionError, setError] = useState<string | null>(null);
  const error = actionError ?? sQuery.error?.message ?? null;
  const [tokenId, setTokenId] = useState("");
  const [tokenSecret, setTokenSecret] = useState("");
  const [refreshing, setRefreshing] = useState(false);
  const loading = sQuery.isPending || refreshing;
  const [saving, setSaving] = useState(false);

  async function refresh() {
    if (loading || saving) return;
    setRefreshing(true);
    setError(null);
    try {
      await queryClient.query({ ...getModalSettingsQuery(), staleTime: 0 });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  async function submit(event: React.SubmitEvent) {
    event.preventDefault();
    if (!tokenId.trim() || !tokenSecret.trim() || loading || saving || s?.processEnv) return;
    setSaving(true);
    setError(null);
    try {
      await mutSaveModalToken.runAsHeadlessPromise(workspace, tokenId.trim(), tokenSecret.trim(), {});
      setTokenId("");
      setTokenSecret("");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      {!s && loading ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_checking_modal()}
        </LoadingRow>
      ) : s && (
        <dl className="m-0 flex items-center justify-between gap-4 text-sm">
          <dt className="font-medium text-subtext">{m.settings_page_status()}</dt>
          <dd className="m-0">
            <Badge variant={s.tokenConfigured ? "success" : "warning"}>
              {s.tokenConfigured ? m.settings_page_ready_to_use() : m.settings_page_not_configured()}
            </Badge>
          </dd>
        </dl>
      )}
      {s?.processEnv && <p className="mt-2 mb-0 text-sm text-subtext">{m.settings_modal_env_override()}</p>}
      <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {s?.tokenConfigured ? m.settings_modal_replace_id() : m.settings_modal_token_id()}
          <Input type="password" value={tokenId} onChange={(event) => setTokenId(event.target.value)}
            placeholder={s?.maskedTokenId ?? "ak-…"} autoComplete="new-password" disabled={s?.processEnv} />
        </label>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {s?.tokenConfigured ? m.settings_modal_replace_secret() : m.settings_modal_token_secret()}
          <Input type="password" value={tokenSecret} onChange={(event) => setTokenSecret(event.target.value)}
            placeholder={s?.maskedTokenSecret ?? "as-…"} autoComplete="new-password" disabled={s?.processEnv} />
        </label>
        <a className="self-start text-sm text-subtext underline" href="https://modal.com/docs/sdk/py/latest/config" target="_blank" rel="noreferrer">
          {m.settings_modal_setup_help()}
        </a>
        {error && <p className="m-0 text-sm text-accent-red">{error}</p>}
        <DialogActions className="flex justify-end gap-2">
          <Button type="button" disabled={loading || saving} onClick={() => void refresh()}>
            <RefreshCw size={14} /> {m.settings_page_refresh()}
          </Button>
          <Button variant="primary" type="submit" form={formId} disabled={!tokenId.trim() || !tokenSecret.trim() || loading || saving || s?.processEnv}>
            {saving ? m.common_saving() : m.common_save()}
          </Button>
        </DialogActions>
      </form>
    </>
  );
}

const VERCEL_NEW_PROJECT = "openresearch";

const VERCEL_PLAN_LIMITS: Record<TeamPlan, () => string> = {
  hobby: m.settings_vercel_plan_hobby,
  pro: m.settings_vercel_plan_pro,
  enterprise: m.settings_vercel_plan_enterprise,
};

function VercelSection() {
  const workspace = useWorkspace();
  const { getVercelScopes } = workspace.api;
  const { getVercelSettingsQuery } = workspace.queries;
  const formId = useId();

  const sQuery = useQuery(getVercelSettingsQuery());
  const s = sQuery.data ?? null;
  const [token, setToken] = useState("");
  const [pickedTeam, setPickedTeam] = useState<string | null>(null);
  const [pickedProject, setPickedProject] = useState<string | null>(null);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const typedToken = useDebouncedValue(token.trim(), 400);

  const savedScopes = s?.scopes ?? null;
  const lookup = typedToken || (pickedTeam && pickedTeam !== savedScopes?.teamId)
    ? { token: typedToken || null, teamId: pickedTeam }
    : null;
  const lookupQuery = useQuery({
    queryKey: workspace.workspaceKey("vercelScopes", lookup?.token, lookup?.teamId),
    queryFn: lookup ? () => getVercelScopes(lookup.token, lookup.teamId) : skipToken,
    retry: false,
    gcTime: 0,
  });
  const scopes = lookup ? lookupQuery.data ?? null : savedScopes;
  const lookupError = lookup ? lookupQuery.error?.message ?? null : s?.error ?? null;
  const finding = lookup !== null && lookupQuery.isFetching;

  const teamId = pickedTeam ?? scopes?.teamId ?? null;
  const team = scopes?.teams.find((item) => item.id === teamId) ?? null;
  const projects = scopes?.teamId === teamId ? scopes.projects : [];
  const hasDefaultProject = projects.some((project) => project.name === VERCEL_NEW_PROJECT);
  const savedProject = teamId === savedScopes?.teamId && projects.some((project) => project.id === s?.projectId)
    ? s?.projectId ?? null
    : null;
  const projectId = pickedProject
    ?? savedProject
    ?? projects.find((project) => project.name === VERCEL_NEW_PROJECT)?.id
    ?? "new";
  const projectChoices = [
    ...(hasDefaultProject ? [] : [{ id: "new", label: m.settings_vercel_new_project({ name: VERCEL_NEW_PROJECT }) }]),
    ...projects.map((project) => ({ id: project.id, label: project.name })),
  ];

  const locked = !!s?.processEnv;
  const changed = !!typedToken || teamId !== savedScopes?.teamId || projectId !== s?.projectId;
  const canSave = !locked && !saving && !finding && changed && !!scopes && !!teamId && (!!typedToken || !!s?.maskedToken);

  async function submit(event: React.SubmitEvent) {
    event.preventDefault();
    if (!canSave || !teamId) return;
    setSaving(true);
    setSaveError(null);
    try {
      await mutSaveVercelSetup.runAsHeadlessPromise(workspace, {
        token: typedToken || null,
        teamId,
        projectId: projectId === "new" ? null : projectId,
        newProject: projectId === "new" ? VERCEL_NEW_PROJECT : null,
      }, {});
      setToken("");
      setPickedTeam(null);
      setPickedProject(null);
    } catch (err) {
      setSaveError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  if (!s) {
    return sQuery.error
      ? <div className="error">{sQuery.error.message}</div>
      : <LoadingRow><Spinner /> {m.settings_page_checking_vercel()}</LoadingRow>;
  }

  return (
    <>
      <dl className="m-0 flex items-center justify-between gap-4 text-sm">
        <dt className="font-medium text-subtext">{m.settings_page_status()}</dt>
        <dd className="m-0">
          {!s.configured ? (
            <Badge variant="warning">{m.settings_page_not_configured()}</Badge>
          ) : s.error ? (
            <Badge variant="error">{m.settings_vercel_cant_connect()}</Badge>
          ) : (
            <Badge variant="success">{m.settings_page_ready()}</Badge>
          )}
        </dd>
      </dl>
      {locked && <p className={SETTINGS_NOTE_CLASS_NAME}>{m.settings_vercel_env_override()}</p>}
      {!locked && s.oidc && <p className={SETTINGS_NOTE_CLASS_NAME}>{m.settings_vercel_replaces_oidc()}</p>}
      <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {s.maskedToken ? m.settings_replace_token() : m.settings_vercel_access_token()}
          <Input
            type="password"
            value={token}
            onChange={(event) => {
              setToken(event.target.value);
              setPickedTeam(null);
              setPickedProject(null);
            }}
            placeholder={s.maskedToken ?? undefined}
            autoComplete="new-password"
            disabled={locked}
          />
        </label>
        <a className="self-start text-sm text-subtext underline" href="https://vercel.com/account/settings/tokens" target="_blank" rel="noreferrer">
          {m.settings_vercel_create_token()}
        </a>
        {finding && !scopes ? (
          <LoadingRow><Spinner /> {m.settings_vercel_finding_teams()}</LoadingRow>
        ) : lookupError ? (
          <p className="m-0 text-sm text-accent-red break-words">{lookupError}</p>
        ) : scopes && (
          <>
            <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
              {m.settings_vercel_team()}
              <OptionPicker
                choices={scopes.teams.map((item) => ({ id: item.id, label: item.name }))}
                value={teamId}
                variant="field"
                floating
                dropDown
                disabled={locked || saving}
                onSelect={(id) => {
                  setPickedTeam(id);
                  setPickedProject(null);
                }}
              />
              {team?.plan && <span className="font-normal">{VERCEL_PLAN_LIMITS[team.plan]()}</span>}
            </label>
            <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
              {m.settings_vercel_project()}
              <OptionPicker
                choices={projectChoices}
                value={projectId}
                variant="field"
                floating
                dropDown
                disabled={locked || saving || finding}
                onSelect={setPickedProject}
              />
            </label>
          </>
        )}
        {saveError && <p className="m-0 text-sm text-accent-red break-words">{saveError}</p>}
        <DialogActions className="flex justify-end gap-2">
          <Button variant="primary" type="submit" form={formId} disabled={!canSave}>
            {saving ? m.common_saving() : m.common_save()}
          </Button>
        </DialogActions>
      </form>
    </>
  );
}

const CONNECTION_BADGE_IDLE_CLASS = "rounded-sm border-border-strong bg-surface text-subtext";
const CONNECTION_BADGE_CONNECTING_CLASS = "rounded-sm border-accent-blue bg-accent-blue-subtle text-accent-blue";
const SSH_MASTER_POLL_MS = 5_000;

function useSshMasterStatuses(hosts: string[]) {
  const { workspaceScope, isCurrentScope, setScopedQueryData } = useWorkspace();
  const { getSshMasterStatusQuery } = useWorkspace().queries;

  const scope = workspaceScope();
  const options = hosts.map((host) => getSshMasterStatusQuery(host));
  const queries = useQueries({ queries: options.map((query) => ({ ...query, refetchInterval: SSH_MASTER_POLL_MS })) });
  const statuses = Object.fromEntries(hosts.flatMap((host, index) => queries[index].data ? [[host, queries[index].data.running]] : []));
  const markRunning = (host: string) => {
    if (isCurrentScope(scope)) setScopedQueryData(getSshMasterStatusQuery(host).queryKey, { running: true });
  };
  return [statuses, markRunning] as const;
}

function EngineHostCell({ host }: { host: HostView }) {
  let badge = <Badge className="rounded-sm" variant="success">{m.settings_host_connected()}</Badge>;
  let note: string | null = null;

  if (host.status === "needs_auth") {
    badge = <Badge className="rounded-sm" variant="warning">{m.status_needs_auth()}</Badge>;
  } else if (host.status === "backoff") {
    badge = <Badge className="rounded-sm" variant="warning">{m.status_unreachable()}</Badge>;
    const since = fmtClock(host.sinceMs);
    note = host.nextRetryMs === null
      ? m.settings_host_since({ time: since })
      : m.settings_host_since_next_try({ time: since, next: fmtClock(host.nextRetryMs) });
  }

  return (
    <div className="flex flex-col items-start gap-1" role="status">
      {badge}
      {note && <span className="text-xs text-subtext">{note}</span>}
    </div>
  );
}

const ENGINE_HOST_SHOWN: ReadonlySet<HostView["status"]> = new Set(["live", "backoff", "needs_auth"]);

function HostTestCell({ test, connecting, masterRunning, containerFailed = false }: { test: Omit<SshPreflight, "container"> | undefined; connecting: boolean; masterRunning: boolean | null | undefined; containerFailed?: boolean }) {
  if (connecting)
    return (
      <span role="status">
        <Badge className={CONNECTION_BADGE_CONNECTING_CLASS}>{m.settings_connecting()}</Badge>
      </span>
    );
  if (test === undefined) return <Badge className={CONNECTION_BADGE_IDLE_CLASS}>{m.settings_page_not_checked()}</Badge>;
  const { missingTools } = test;
  const disconnected = test.reachable && test.toolsFound && masterRunning === false;
  const badge = !test.reachable || containerFailed ? (
    <Badge className="rounded-sm" variant="error">{m.settings_page_failed()}</Badge>
  ) : !test.toolsFound ? (
    <Badge className="rounded-sm" variant="error">
      {missingTools.length === 1 ? m.settings_needs_tool({ tool: ltr(missingTools[0]) }) : m.settings_needs_tools()}
    </Badge>
  ) : disconnected ? (
    <Badge className="rounded-sm" variant="warning">{m.settings_disconnected()}</Badge>
  ) : (
    <Badge className="rounded-sm" variant="success">{m.settings_page_ready()}</Badge>
  );
  return (
    <div className="flex items-center gap-4" role="status">
      {badge}
      {!disconnected && (
        <span className="ssh-tested-at whitespace-nowrap text-xs text-subtext">{timeAgo(test.testedAt)}</span>
      )}
    </div>
  );
}

function SshSection() {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const workspace = useWorkspace();
  const { useEngineHosts, getSshSettingsQuery } = workspace.queries;
  const { hostConnect } = workspace.requests;
  const { testSshExecution } = workspace.api;
  const { dialogs } = workspace;

  const hostsOptions = getSshSettingsQuery();
  const hostsQuery = useQuery(hostsOptions);
  const hosts = hostsQuery.data?.hosts ?? (hostsQuery.isError ? [] : null);
  const [tests, setTests] = useState<Partial<Record<string, SshPreflight>>>({});
  const [drafts, setDrafts] = useState<Partial<Record<string, string | null>>>({});
  const activeAttempt = useRef(0);
  const [probing, setProbing] = useState(false);
  const [expandedHosts, setExpandedHosts] = useState<Record<string, boolean>>({});
  const [connectingHost, setConnectingHost] = useState<string | null>(null);
  const [connectionFailed, setConnectionFailed] = useState(false);
  const [connectionAttempt, setConnectionAttempt] = useState(0);
  const checkedHosts = hosts
    ?.filter((host) => {
      const test = tests[host.host] ?? host.lastTest;
      return test?.reachable && test.toolsFound;
    })
    .map((host) => host.host) ?? [];
  const [masterRunning, markMasterRunning] = useSshMasterStatuses(checkedHosts);
  const engineHosts = useEngineHosts();
  const engineByAlias = worstPerAlias(engineHosts ?? []);
  const [busyHost, setBusyHost] = useState<string | null>(null);
  const [hostError, setHostError] = useState<{ host: string; message: string } | null>(null);

  function connect(host: string) {
    activeAttempt.current += 1;
    setProbing(false);
    setConnectionFailed(false);
    setConnectionAttempt((attempt) => attempt + 1);
    setConnectingHost(host);
    setExpandedHosts((expanded) => ({ ...expanded, [host]: true }));
  }

  useEffect(() => {
    const take = () => {
      const host = hostConnect.take();
      if (!host) return;
      connect(host);
      requestAnimationFrame(() => document.getElementById(elementId(`ssh-host-${host}`))?.scrollIntoView({ block: "center" }));
    };
    take();
    return hostConnect.onSent(take);
  }, [hostConnect, elementId]);

  async function hostAction(host: string, action: () => Promise<void>) {
    setBusyHost(host);
    setHostError(null);
    try {
      await action();
    } catch (error) {
      setHostError({ host, message: error instanceof Error ? error.message : String(error) });
    } finally {
      setBusyHost(null);
    }
  }

  const retry = (host: string) => hostAction(host, async () => { await mutRetryEngineHost.runAsHeadlessPromise(workspace, host, {}); });

  const test = (host: string, reference: string | null) => hostAction(host, async () => {
    const result = await testSshExecution(host, reference?.trim() || null);
    setTests((tests) => ({ ...tests, [host]: result }));
  });

  function cancelConnect() {
    activeAttempt.current += 1;
    setProbing(false);
    setConnectionFailed(false);
    setConnectingHost(null);
  }

  function toggle(host: string, open: boolean) {
    setExpandedHosts((expanded) => ({ ...expanded, [host]: !open }));
  }

  return (
    <>
      {hostsQuery.error && <p className="text-sm text-accent-red">{hostsQuery.error.message}</p>}
      <div className="mb-4 flex flex-wrap items-center gap-2">
        <Button onClick={() => showRemoteHostDialog(dialogs, { forCompute: true })} aria-haspopup="dialog">
          <Plus size={14} />{m.compute_add_ssh_machine()}
        </Button>
        <Button variant="ghost" onClick={() => showSshConfigDialog(dialogs)}>
          <Settings size={14} /> {m.ssh_configure_hosts()}
        </Button>
      </div>
      {hostsQuery.data && <div className="mb-3"><SshDefaultHost settings={hostsQuery.data} /></div>}
      {hosts === null ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_reading_ssh_config()}
        </LoadingRow>
      ) : hosts.length === 0 ? (
        <p className="settings-empty mt-1 mx-0 mb-0 text-base text-subtext">{m.ssh_no_hosts()}</p>
      ) : (
        <div className="border-y border-border-variant divide-y divide-border-variant">
          {hosts.map((h) => {
            const draft = drafts[h.host];
            const reference = draft === undefined ? h.container ?? null : draft;
            const executionTest = tests[h.host];
            const containerTest = reference !== null && executionTest?.container?.reference === reference.trim()
              ? executionTest : undefined;
            const hostTest = reference !== null ? containerTest
              : executionTest?.container ? h.lastTest : executionTest ?? h.lastTest;
            const containerError = containerTest?.container?.error;
            const containerFailed = containerTest?.container?.ready === false;
            const connectionError = hostTest?.error || containerError;
            const connecting = connectingHost === h.host;
            const engine = engineByAlias.get(h.host);
            const engineShown = !connecting && engine !== undefined && ENGINE_HOST_SHOWN.has(engine.status)
              && !(engine.status === "live" && executionTest) ? engine : null;
            const keyHost = engine?.class === "key";
            const keyAction = !keyHost || engineShown?.status === "needs_auth" ? null : engineShown?.status === "backoff" ? "retry" : "test";
            const open = expandedHosts[h.host] ?? false;
            const hasTerminal = connecting || Boolean(connectionError);
            const address =
              `${h.user ? `${h.user}@` : ""}${h.hostname ?? h.host}${h.port ? `:${h.port}` : ""}`;
            return (
              <div key={h.host} id={elementId(`ssh-host-${h.host}`)} data-ssh-host={h.host}>
                <div
                  className="flex items-center gap-3 py-3"
                >
                  <div className="flex min-w-0 flex-1 items-center gap-2.5">
                    <div className="min-w-0">
                      <div className="truncate text-base font-medium text-text" title={h.host}>{h.host}</div>
                      <div className="mt-1 truncate text-sm text-subtext" title={address}>{address}</div>
                    </div>
                  </div>
                  <div className="grid flex-none grid-cols-[8.5rem_5rem] items-center gap-x-12">
                    <div className="flex items-center gap-2 text-start">
                      {engineShown
                        ? <EngineHostCell host={engineShown} />
                        : <HostTestCell test={hostTest} connecting={connecting && !connectionFailed} masterRunning={keyHost ? undefined : masterRunning[h.host]} containerFailed={containerFailed} />}
                      {hasTerminal && (
                        <button
                          type="button"
                          className="flex-none inline-flex items-center p-0.5 rounded-sm [&:hover]:bg-panel"
                          aria-expanded={open}
                          aria-label={open ? m.a11y_collapse_item({ name: ltr(h.host) }) : m.a11y_expand_item({ name: ltr(h.host) })}
                          onClick={(event) => {
                            event.stopPropagation();
                            toggle(h.host, open);
                          }}
                        >
                          <ChevronDown
                            size={18}
                            className={`text-muted transition-transform duration-120 ease-standard${open ? " rotate-180" : ""}`}
                          />
                        </button>
                      )}
                    </div>
                    {keyAction ? (
                      <Button size="small" type="button" className="justify-self-end" disabled={busyHost === h.host} onClick={() => void (keyAction === "retry" ? retry(h.host) : test(h.host, reference))}>
                        {keyAction === "retry" ? m.app_retry() : m.settings_host_test()}
                      </Button>
                    ) : (
                      <Button size="small"
                        type="button"
                        variant={engineShown?.status === "needs_auth" ? "primary" : "default"}
                        className="justify-self-end"
                        onClick={(event) => {
                          event.stopPropagation();
                          if (connecting && !connectionFailed) cancelConnect();
                          else connect(h.host);
                        }}
                        disabled={!connecting && ((connectingHost !== null && !connectionFailed) || (reference !== null && !reference.trim()))}
                      >
                        {connecting
                          ? connectionFailed
                            ? m.app_retry()
                            : m.settings_page_cancel()
                          : engineShown?.status === "needs_auth"
                            ? m.settings_connect()
                            : hostTest?.reachable === false || containerFailed
                              ? m.app_retry()
                              : hostTest
                                ? m.settings_reconnect()
                                : m.settings_connect()}
                      </Button>
                    )}
                  </div>
                </div>
                {hostError?.host === h.host && <p role="alert" className="m-0 pb-3 text-sm text-accent-red">{hostError.message}</p>}
                <SshExecutionSettings host={h} connecting={connecting && !connectionFailed} reference={reference}
                  onChange={(value) => {
                    if (connecting) cancelConnect();
                    setDrafts((drafts) => ({ ...drafts, [h.host]: value }));
                    setTests((tests) => {
                      const next = { ...tests };
                      delete next[h.host];
                      return next;
                    });
                  }} />
                {hasTerminal && (open || connecting) && (
                  <div className={`border-t border-t-border-variant py-3${open ? "" : " hidden"}`}>
                    {!connecting && connectionError && (
                      <SshTerminalTranscript host={h.host} transcript={connectionError} />
                    )}
                    {connecting && !probing && (
                      <SshConnectTerminal
                        key={connectionAttempt}
                        host={h.host}
                        backend="ssh"
                        active={open}
                        onComplete={(complete) => {
                          if (complete.backend !== "ssh") return;
                          markMasterRunning(h.host);
                          const attempt = activeAttempt.current;
                          if (reference === null) {
                            setTests((tests) => ({ ...tests, [h.host]: { ...complete.result, container: null } }));
                            setConnectionFailed(false);
                            setConnectingHost(null);
                            return;
                          }
                          setProbing(true);
                          void testSshExecution(h.host, reference.trim()).then((result) => {
                            if (activeAttempt.current !== attempt) return;
                            setTests((tests) => ({ ...tests, [h.host]: {
                              ...result,
                              container: result.container ?? { reference: reference.trim(), ready: false, error: result.error ?? null },
                            } }));
                          }).catch((error: unknown) => {
                            if (activeAttempt.current !== attempt) return;
                            setTests((tests) => ({ ...tests, [h.host]: {
                              ...complete.result,
                              container: { reference: reference.trim(), ready: false, error: error instanceof Error ? error.message : String(error) },
                            } }));
                          }).finally(() => {
                            if (activeAttempt.current !== attempt) return;
                            setProbing(false);
                            setConnectionFailed(false);
                            setConnectingHost(null);
                          });
                        }}
                        onError={(error) => {
                          setConnectionFailed(true);
                          setTests((tests) => ({
                            ...tests,
                            [h.host]: {
                              container: reference === null ? null : { reference: reference.trim(), ready: false, error },
                              reachable: false,
                              toolsFound: false,
                              missingTools: [],
                              error,
                              testedAt: Date.now(),
                            },
                          }));
                        }}
                      />
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </>
  );
}

function SlurmTestBadge({ test, connecting, masterRunning }: { test: SlurmPreflight | null; connecting: boolean; masterRunning: boolean | null | undefined }) {
  if (connecting) return <Badge className={CONNECTION_BADGE_CONNECTING_CLASS}>{m.settings_connecting()}</Badge>;
  if (test === null) return <Badge className={CONNECTION_BADGE_IDLE_CLASS}>{m.settings_page_not_checked()}</Badge>;
  if (!test.reachable) return <Badge className="rounded-sm" variant="error">{m.settings_page_failed()}</Badge>;
  if (!test.slurmFound) return <Badge className="rounded-sm" variant="error">{m.settings_page_no_slurm_cli()}</Badge>;
  if (!test.toolsFound) return <Badge className="rounded-sm" variant="error">{m.settings_page_missing_bash_tar()}</Badge>;
  if (masterRunning === false) return <Badge className="rounded-sm" variant="warning">{m.settings_disconnected()}</Badge>;
  return <Badge className="rounded-sm" variant="success">{m.settings_page_ready()}</Badge>;
}

const SLURM_FIELDS_WITH_ERRORS = ["qos", "timeLimit", "mem", "sbatchArgs"];

const SBATCH_OPTION_EXAMPLE = "--rsc p=1:g=1";

function SlurmSection() {
  const formId = useId();
  const { id: elementId } = useContext(WorkspaceDomContext);

  const workspace = useWorkspace();

  const settingsQuery = useQuery(workspace.queries.getSlurmSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [host, setHost] = useState("");
  const [partition, setPartition] = useState("");
  const [account, setAccount] = useState("");
  const [qos, setQos] = useState("");
  const [timeLimit, setTimeLimit] = useState("");
  const [cpusPerTask, setCpusPerTask] = useState("");
  const [mem, setMem] = useState("");
  const [sbatchArgs, setSbatchArgs] = useState("");
  const [requestOneTask, setRequestOneTask] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [fieldErrors, setFieldErrors] = useState<Partial<Record<string, string[]>>>({});
  const [test, setTest] = useState<SlurmPreflight | null>(null);
  const [connecting, setConnecting] = useState(false);
  const [connectionFailed, setConnectionFailed] = useState(false);
  const [connectionAttempt, setConnectionAttempt] = useState(0);
  const readyHost = host && test?.reachable && test.slurmFound && test.toolsFound ? [host] : [];
  const [masterRunning, markMasterRunning] = useSshMasterStatuses(readyHost);

  function connect() {
    setConnectionFailed(false);
    setConnectionAttempt((attempt) => attempt + 1);
    setConnecting(true);
  }

  const showSaved = (s: SlurmSettings) => {
    setHost(s.host ?? "");
    setPartition(s.partition ?? "");
    setAccount(s.account ?? "");
    setQos(s.qos ?? "");
    setTimeLimit(s.timeLimit ?? "");
    setCpusPerTask(s.cpusPerTask === null ? "" : String(s.cpusPerTask));
    setMem(s.mem ?? "");
    setSbatchArgs(s.sbatchArgs.join("\n"));
    setRequestOneTask(s.requestOneTask);
  };
  const sbatchArgList = sbatchArgs.split("\n").map((line) => line.trim()).filter(Boolean);
  const edited = (field: string, set: (value: string) => void) => (e: React.ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    set(e.target.value);
    setFieldErrors(({ [field]: _, ...rest }) => rest);
  };
  const errorId = (field: string) => elementId(`slurm-${field}-error`);
  const fieldError = (field: string) =>
    fieldErrors[field] && (
      <span id={errorId(field)} className="text-sm font-normal text-accent-red">
        {fieldErrors[field].map((message) => <span key={message} className="block">{message}</span>)}
      </span>
    );
  const describedBy = (field: string, hint?: string) => ({
    "aria-invalid": fieldErrors[field] ? true : undefined,
    "aria-describedby": [fieldErrors[field] && errorId(field), hint].filter(Boolean).join(" ") || undefined,
  });
  const matchesSaved = (s: SlurmSettings) =>
    host === (s.host ?? "")
    && partition.trim() === (s.partition ?? "")
    && account.trim() === (s.account ?? "")
    && qos.trim() === (s.qos ?? "")
    && timeLimit.trim() === (s.timeLimit ?? "")
    && cpusPerTask.trim() === (s.cpusPerTask === null ? "" : String(s.cpusPerTask))
    && mem.trim() === (s.mem ?? "")
    && sbatchArgList.join("\n") === s.sbatchArgs.join("\n")
    && requestOneTask === s.requestOneTask;
  const launchOptions = settings?.sbatchArgs !== undefined;

  const previousSettings = useRef<SlurmSettings | null>(null);
  const editsMatch = useEffectEvent(matchesSaved);
  useEffect(() => {
    const previous = previousSettings.current;
    previousSettings.current = settings;
    if (settings && (!previous || editsMatch(previous))) showSaved(settings);
  }, [settings]);

  const unchanged = settings !== null && matchesSaved(settings);

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (saving) return;
    setSaving(true);
    setError(null);
    setFieldErrors({});
    try {
      showSaved(await mutSaveSlurmSettings.runAsHeadlessPromise(workspace, {
        host,
        partition: partition.trim(),
        account: account.trim(),
        timeLimit: timeLimit.trim(),
        cpusPerTask: Number(cpusPerTask.trim()) || 0,
        mem: mem.trim(),
        ...(launchOptions && { qos: qos.trim(), sbatchArgs: sbatchArgList, requestOneTask }),
      }, {}));
    } catch (err) {
      if (err instanceof FieldErrors) {
        setFieldErrors(err.fields);
        if (Object.keys(err.fields).some((field) => !SLURM_FIELDS_WITH_ERRORS.includes(field))) setError(err.message);
        return;
      }
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      {loadError ? (
        <div className="error">{loadError}</div>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading_slurm_settings()}
        </LoadingRow>
      ) : (
        <>
          {!connecting && test?.error && <p className={COMPUTE_DIAGNOSTIC_CLASS_NAME}>{test.error}</p>}
          <form id={formId} className={FORM_CLASS_NAME} onSubmit={(e) => void submit(e)}>
            <div className="max-w-xl">
              <label>
                {m.settings_page_login_node()}
                <OptionPicker
                  choices={[
                    { id: "", label: m.settings_page_not_set_pass_host_per_launch() },
                    ...(host && !settings.hosts.some((item) => item.host === host)
                      ? [{ id: host, label: `${host} (not in ~/.ssh/config)` }]
                      : []),
                    ...settings.hosts.map((item) => ({ id: item.host, label: item.host })),
                  ]}
                  value={host}
                  variant="field"
                  dropDown
                  disabled={saving || connecting}
                  onSelect={(id) => {
                    setHost(id);
                    setTest(null); // a badge earned by cluster A must not vouch for cluster B
                    setConnecting(false);
                    setConnectionFailed(false);
                  }}
                />
              </label>
            </div>
            <div className="actions flex-wrap items-center">
              <Button
                type="button"
                onClick={() => {
                  if (connecting && !connectionFailed) {
                    setConnectionFailed(false);
                    setConnecting(false);
                  } else {
                    connect();
                  }
                }}
                disabled={!host}
                aria-describedby={!host ? elementId("slurm-login-node-hint") : undefined}
              >
                {connecting
                  ? connectionFailed
                    ? m.app_retry()
                    : m.settings_page_cancel()
                  : test
                    ? m.settings_reconnect()
                    : m.settings_connect()}
              </Button>
              {!host && <span id={elementId("slurm-login-node-hint")} className="text-sm text-subtext">{m.settings_pick_login_node()}</span>}
              <span role="status">
                <SlurmTestBadge
                  test={test}
                  connecting={connecting && !connectionFailed}
                  masterRunning={masterRunning[host]}
                />
              </span>
            </div>
            <div className="mt-5 border-t border-border pt-5">
              <div className="row2">
                <label>
                  {m.settings_page_partition()}
                  <Input
                    type="text"
                    list={elementId("slurm-partitions")}
                    value={partition}
                    onChange={(e) => setPartition(e.target.value)}
                    placeholder={m.settings_page_cluster_default()}
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <datalist id={elementId("slurm-partitions")}>
                    {test?.partitions.map((p) => <option key={p} value={p} />)}
                  </datalist>
                </label>
                <label>
                  {m.settings_page_account()}
                  <Input
                    type="text"
                    value={account}
                    onChange={(e) => setAccount(e.target.value)}
                    placeholder={m.settings_page_cluster_default()}
                    autoComplete="off"
                    spellCheck={false}
                  />
                </label>
              </div>
              <div className="row2 mt-3">
                {launchOptions && (
                  <label>
                    {m.settings_slurm_qos()}
                    <Input
                      type="text"
                      value={qos}
                      onChange={edited("qos", setQos)}
                      placeholder={m.settings_page_cluster_default()}
                      autoComplete="off"
                      spellCheck={false}
                      {...describedBy("qos")}
                    />
                    {fieldError("qos")}
                  </label>
                )}
                <label>
                  {m.settings_page_time_limit()}
                  <Input
                    type="text"
                    value={timeLimit}
                    onChange={edited("timeLimit", setTimeLimit)}
                    placeholder={m.settings_page_cluster_default_e_g_4h_30m()}
                    autoComplete="off"
                    spellCheck={false}
                    {...describedBy("timeLimit")}
                  />
                  {fieldError("timeLimit")}
                </label>
              </div>
              <div className="row2 mt-3">
                <label>
                  {m.settings_slurm_cpus_per_job()}
                  <Input
                    type="number"
                    min={1}
                    value={cpusPerTask}
                    onChange={(e) => setCpusPerTask(e.target.value)}
                    placeholder={m.settings_slurm_cpus_placeholder()}
                    autoComplete="off"
                  />
                </label>
                <label>
                  {m.settings_slurm_memory()}
                  <Input
                    type="text"
                    value={mem}
                    onChange={edited("mem", setMem)}
                    placeholder={m.settings_slurm_memory_placeholder()}
                    autoComplete="off"
                    spellCheck={false}
                    {...describedBy("mem")}
                  />
                  {fieldError("mem")}
                </label>
              </div>
              {launchOptions && (
                <>
                  <label className="mt-3">
                    {m.settings_slurm_extra_options()}
                    <Textarea
                      className="font-mono"
                      rows={Math.max(2, sbatchArgs.split("\n").length)}
                      value={sbatchArgs}
                      onChange={edited("sbatchArgs", setSbatchArgs)}
                      placeholder={SBATCH_OPTION_EXAMPLE}
                      autoComplete="off"
                      spellCheck={false}
                      {...describedBy("sbatchArgs", elementId("slurm-sbatch-options-hint"))}
                    />
                    {fieldError("sbatchArgs")}
                    <span id={elementId("slurm-sbatch-options-hint")} className="text-sm font-normal text-subtext">
                      {m.settings_slurm_sbatch_options_hint({ directive: ltr("#SBATCH") })}
                    </span>
                  </label>
                  <div className="mt-3 flex items-center justify-between gap-6">
                    <div className="flex flex-col gap-1">
                      <span id={elementId("slurm-one-task")} className="font-medium">{m.settings_slurm_one_task()}</span>
                      <span id={elementId("slurm-one-task-hint")} className="text-sm text-subtext">
                        {m.settings_slurm_one_task_hint({ option: ltr("--ntasks=1") })}
                      </span>
                    </div>
                    <Switch
                      type="button"
                      checked={requestOneTask}
                      aria-labelledby={elementId("slurm-one-task")}
                      aria-describedby={elementId("slurm-one-task-hint")}
                      onClick={() => {
                        setRequestOneTask(!requestOneTask);
                        setFieldErrors(({ sbatchArgs: _, ...rest }) => rest);
                      }}
                    />
                  </div>
                </>
              )}
            </div>
            {error && <div className="error">{error}</div>}
            <DialogActions className="actions">
              <Button variant="primary" type="submit" form={formId} disabled={saving || unchanged || connecting}>
                {saving ? m.common_saving() : m.common_save()}
              </Button>
            </DialogActions>
          </form>
          {connecting && (
            <SshConnectTerminal
              key={connectionAttempt}
              host={host}
              backend="slurm"
              onComplete={(complete) => {
                if (complete.backend !== "slurm") return;
                setTest(complete.result);
                markMasterRunning(host);
                setConnectionFailed(false);
                setConnecting(false);
              }}
              onError={(error) => {
                setConnectionFailed(true);
                setTest({
                  reachable: false,
                  slurmFound: false,
                  toolsFound: false,
                  partitions: [],
                  error,
                });
              }}
            />
          )}
        </>
      )}
    </>
  );
}

function RaySection() {
  const formId = useId();
  const workspace = useWorkspace();
  const { rayPreflight } = workspace.api;

  const settingsQuery = useQuery(workspace.queries.getRaySettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [address, setAddress] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [test, setTest] = useState<"testing" | RayPreflight | null>(null);
  const preflight = test !== null && test !== "testing" ? test : null;

  const previousSettings = useRef<RaySettings | null>(null);
  useEffect(() => {
    const previous = previousSettings.current;
    previousSettings.current = settings;
    if (settings && (!previous || (address === (previous.address ?? "")))) {
      setAddress(settings.address ?? "");
    }
  }, [settings, address]);

  const unchanged = settings !== null && address === (settings.address ?? "");

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      const saved = await mutSaveRaySettings.runAsHeadlessPromise(workspace, { address }, {});
      setAddress(saved.address ?? "");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  async function runPreflight() {
    setTest("testing");
    try {
      setTest(await rayPreflight(address.trim() || undefined));
    } catch (err) {
      setTest({
        reachable: false,
        address: address.trim() || "(unknown)",
        rayVersion: null,
        error: err instanceof Error ? err.message : String(err),
      });
    }
  }

  return (
    <>
      {loadError ? (
        <div className="error">{loadError}</div>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading_ray_settings()}
        </LoadingRow>
      ) : (
        <>
          {preflight?.error && <p className={COMPUTE_DIAGNOSTIC_CLASS_NAME}>{preflight.error}</p>}
          <form id={formId} className={FORM_CLASS_NAME} onSubmit={(e) => void submit(e)}>
            <label>
              {m.settings_page_jobs_dashboard_url()}
              <Input
                type="text"
                value={address}
                onChange={(e) => {
                  setAddress(e.target.value);
                  setTest(null);
                }}
                placeholder="http://127.0.0.1:8265"
                autoComplete="off"
                spellCheck={false}
              />
            </label>
            <p className="m-0 text-sm text-subtext">
              {m.settings_page_effective_url()}: {ltr(settings.resolvedAddress)} · {m.settings_page_source()}: {settings.source}
            </p>
            {error && <div className="error">{error}</div>}
            <DialogActions className="actions items-center">
              <PreflightBadge test={test} />
              <Button type="button" onClick={() => void runPreflight()} disabled={test === "testing"}>
                {m.settings_page_test_connection()}
              </Button>
              <Button variant="primary" type="submit" form={formId} disabled={saving || unchanged}>
                {saving ? m.common_saving() : m.common_save()}
              </Button>
            </DialogActions>
            {preflight?.reachable && preflight.rayVersion && (
              <p className="m-0 text-sm text-subtext">
                {m.settings_page_ray_version()}: {preflight.rayVersion}
              </p>
            )}
          </form>
        </>
      )}
    </>
  );
}

function PreflightBadge({ test }: { test: "testing" | { reachable: boolean } | null }) {
  if (test === null) return null;
  if (test === "testing") return <Badge>{m.settings_page_testing()}</Badge>;
  if (test.reachable) return <Badge variant="success">{m.settings_page_reachable()}</Badge>;
  return <Badge variant="error">{m.settings_page_failed()}</Badge>;
}

function OpenResearchSection({ remote }: { remote: boolean }) {
  const { getOpenResearchSettingsQuery } = useWorkspace().queries;

  const settingsQuery = useQuery(getOpenResearchSettingsQuery());
  const { owner } = useMachines();
  const { useOpenResearchAccount, useAlphaXivFolders } = owner.queries;
  const openSignIn = useSignIn();
  const accountQuery = useOpenResearchAccount();
  const account = remote ? undefined : accountQuery.data;
  const accountFailed = !remote && accountQuery.isError;
  const folders = useAlphaXivFolders();
  const alphaXivStatus = folders.isSuccess ? m.library_connected() : folders.error instanceof AlphaXivNotConnectedError ? m.library_not_connected() : null;
  const [editProfileBefore, editProfileAfter] = m.settings_openresearch_edit_profile({ settings: "\0" }).split("\0");
  const accountError = remote ? null : accountErrorMessage(accountQuery.error);
  const s = settingsQuery.data;
  const signedOut = account && !account.loggedIn;
  const expired = signedOut && s?.loggedIn;
  const loadError = settingsQuery.error?.message;
  const busy = settingsQuery.isFetching;
  const refresh = () => { void accountQuery.refetch(); return settingsQuery.refetch(); };
  const { dialogs } = useWorkspace();

  return (
    <>
      {loadError && !s ? (
        <div className="error">{loadError}</div>
      ) : (
        <>
          <div className={COMPUTE_DETAILS_CLASS_NAME}>
            <span className="k">{m.settings_page_status()}</span>
            <span className="v">
              {!s && busy ? (
                <Badge className="gap-1.5" role="status"><Spinner />{m.common_checking()}</Badge>
              ) : signedOut ? (
                <Badge variant="warning">{m.settings_page_not_signed_in()}</Badge>
              ) : loadError || s?.error || accountFailed ? (
                <Badge variant="warning">{m.settings_page_unable_to_verify()}</Badge>
              ) : !s ? null : !s.loggedIn ? (
                <Badge variant="warning">{m.settings_page_not_signed_in()}</Badge>
              ) : s.sshKeyStatus === "matched" ? (
                <Badge variant="success">{m.settings_page_ready()}</Badge>
              ) : s.sshKeyStatus === "unknown" ? (
                <Badge variant="warning">{m.settings_page_unable_to_verify()}</Badge>
              ) : (
                <Badge variant="warning">{m.settings_page_not_configured()}</Badge>
              )}
            </span>
            {s?.loggedIn && !signedOut && <>
              {!remote && !accountFailed && <>
              <span className="k self-start">{account?.user?.alphaxivUrl ? m.settings_openresearch_alphaxiv_account() : m.settings_page_account()}</span>
              <span className="v">
                {accountQuery.isLoading ? m.common_checking() : <><OpenResearchAccount user={account?.user ?? null} />{alphaXivStatus && <span className="basis-full text-sm text-subtext">{alphaXivStatus}</span>}{account?.user?.alphaxivUrl && <span className="basis-full text-sm text-subtext">{editProfileBefore}<a className="text-text underline" href={new URL("/settings", account.user.alphaxivUrl).href} target="_blank" rel="noreferrer">{m.settings_openresearch_alphaxiv_settings()}</a>{editProfileAfter}</span>}</>}
              </span>
              </>}
              <span className="k self-start">{m.settings_openresearch_organizations()}</span>
              <div className="v">
                {s.organizations == null ? "—" : s.organizations.length === 0 ? m.settings_openresearch_no_orgs() : <ul className="m-0 list-none p-0 space-y-2">
                  {s.organizations.map((org) => <li key={org.id} className="min-w-0">
                    <div dir="auto">{org.name}{account?.user?.id === org.createdBy && <span className="text-sm text-subtext"> · {m.settings_openresearch_owner()}</span>}</div>
                    {s.organizations && s.organizations.length > 1 && <code className="text-sm text-subtext break-all">{org.id}</code>}
                  </li>)}
                </ul>}
                {s.organizations && s.organizations.length > 0 && <p className="basis-full m-0 text-sm text-subtext">{s.organizations.length === 1 ? m.settings_openresearch_one_org() : m.settings_openresearch_choose_org()}</p>}
              </div>
            </>}
            <span className="k">{m.settings_page_ssh_key()}</span>
            <span className="v">
              {!s?.loggedIn || signedOut ? "—" : s.sshKeyStatus === "matched" ? (
                <Badge variant="success">{m.settings_page_on_this_computer()}</Badge>
              ) : s.sshKeyStatus === "no_local_match" ? (
                <Badge variant="warning">{m.settings_page_not_on_this_computer()}</Badge>
              ) : s.sshKeyStatus === "none_registered" ? (
                <Badge variant="error">{m.settings_page_none_registered()}</Badge>
              ) : (
                <Badge>{m.settings_page_unknown()}</Badge>
              )}
            </span>
          </div>
          {remote && s && !s.loggedIn && (
            <p className="mt-4 mb-0 text-sm text-subtext">
              {m.settings_login_help({ command: ltr("orx login") })}
            </p>
          )}
          {!remote && !signedOut && s?.loggedIn && s.sshKeyToAdd && <OpenResearchSshKey sshKey={s.sshKeyToAdd} />}
          {remote && s?.loggedIn && s.sshKeyStatus === "none_registered" &&
            (s.sshKeyPath ? (
              <p dir="auto" className={SETTINGS_NOTE_CLASS_NAME}>
                {m.settings_page_add_one_with()} <code>orx ssh-key add {s.sshKeyPath}</code>.
              </p>
            ) : (
              <p dir="auto" className={SETTINGS_NOTE_CLASS_NAME}>
                {m.settings_page_no_key_on_this_computer_yet_create_one()}{" "}
                <code>ssh-keygen -t ed25519</code>{m.settings_page_then_add_it_with()}{" "}
                <code>orx ssh-key add</code>.
              </p>
            ))}
          {remote && s?.loggedIn && s.sshKeyStatus === "no_local_match" &&
            (s.sshKeyPath ? (
              <p dir="auto" className={SETTINGS_NOTE_CLASS_NAME}>
                {m.settings_register_computer_help({ register: ltr(`orx ssh-key add ${s.sshKeyPath}`), load: ltr("ssh-add") })}
              </p>
            ) : (
              <p dir="auto" className={SETTINGS_NOTE_CLASS_NAME}>
                {m.settings_page_no_key_on_this_computer_to_register_load()}{" "}
                <code>ssh-add</code>{m.settings_page_or_create_one_with()}{" "}
                <code>ssh-keygen -t ed25519</code>.
              </p>
            ))}
          {!busy && (expired || accountError || loadError || s?.error) && <p role="status" dir="auto" className="mt-4 mb-0 text-sm text-accent-red whitespace-pre-wrap break-words">{expired ? m.account_sign_in_expired() : accountError || loadError || s?.error}</p>}
        </>
      )}
      <DialogActions className="mt-4 flex flex-wrap justify-end gap-2">
        {(account?.apiUrl || s?.apiUrl) && <ButtonLink href={`${(account?.apiUrl || s?.apiUrl || "").replace(/\/$/, "")}/auth/login`} target="_blank" rel="noreferrer">{m.settings_openresearch_dashboard()} <ExternalLink size={14} /></ButtonLink>}
        {!remote && !signedOut && (account?.loggedIn || s?.loggedIn) && <Button disabled={busy} onClick={() => confirmOpenResearchSignOut(dialogs, () => mutSignOutOpenResearch.runAsHeadlessPromise(owner, {}))}>{m.settings_openresearch_sign_out()}</Button>}
        <Button onClick={() => void refresh()} disabled={busy}>
          <RefreshCw size={14} /> {busy ? m.common_checking() : m.settings_check_again()}
        </Button>
        {!remote && s && signedOut && (
          <Button variant="primary" disabled={busy} onClick={(event) => openSignIn(false, event.currentTarget)}>
            {m.account_sign_in_alphaxiv()}
          </Button>
        )}
      </DialogActions>
    </>
  );
}

const TARGET_CARD_DESCRIPTIONS: Record<ComputeTargetId, () => string> = {
  local: m.compute_description_local,
  ssh: m.compute_description_ssh,
  tinker: m.compute_description_tinker,
  hf: m.compute_description_hf,
  modal: m.compute_description_modal,
  k8s: m.compute_description_k8s,
  slurm: m.compute_description_slurm,
  ray: m.compute_description_ray,
  vercel: m.compute_description_vercel,
  openresearch: m.compute_description_openresearch,
};

const TARGET_KIND: Record<ComputeTargetId, string> = {
  local: "local_job",
  tinker: "tinker_job",
  hf: "hf_job",
  modal: "modal_job",
  k8s: "k8s_job",
  ssh: "ssh_job",
  slurm: "slurm_job",
  ray: "ray_job",
  vercel: "vercel_job",
  openresearch: "openresearch_job",
};

const FLAVORED_TARGETS: ComputeTargetId[] = [
  "hf",
  "modal",
  "slurm",
  "ray",
  "vercel",
  "openresearch",
];
const FLAVOR_REQUIRED: ComputeTargetId[] = ["hf", "modal", "openresearch"];

const FLAVOR_SUGGESTIONS: Partial<Record<ComputeTargetId, string[]>> = {
  hf: ["cpu-basic", "t4-small", "a10g-small", "a10g-large", "a100-large", "h100", "h200"],
  modal: ["cpu", "t4", "l4", "a10g", "a100", "a100-80gb", "l40s", "h100", "h100:2"],
  slurm: ["cpu", "gpu", "h100:1", "h100:2", "a100:4"],
  ray: ["cpu", "cpu:2", "gpu", "gpu:1", "gpu:1,cpu:4", "gpu:1,mem:8GiB"],
  vercel: ["cpu", "cpu-1", "cpu-4", "cpu-8", "cpu-16", "cpu-32"],
  openresearch: ["h100_sxm", "h100_sxm:2", "cpu5c", "cpu5g", "cpu5m"],
};

const QUICK_SETUP_TARGETS: ComputeTargetId[] = ["tinker", "hf", "modal", "ray", "k8s", "vercel"];

const TARGET_USAGE: Partial<Record<ComputeTargetId, () => string>> = {
  tinker: m.compute_usage_tinker,
  hf: m.compute_usage_hf,
  modal: m.compute_usage_modal,
  openresearch: m.compute_usage_openresearch,
};

const CUSTOM_FLAVOR_ID = "__custom__";

function isCustomFlavor(backend: ComputeTargetId | typeof DEFAULT_TARGET_ID, flavor: string) {
  const suggestions = backend === DEFAULT_TARGET_ID ? undefined : FLAVOR_SUGGESTIONS[backend];
  return Boolean(flavor && !(suggestions ?? []).includes(flavor));
}

function machineDefault(settings: ComputeSettings): ComputeDefault {
  return {
    backend: settings.configuredDefaultBackend ?? settings.defaultBackend,
    flavor: settings.configuredDefaultFlavor ?? settings.defaultFlavor,
  };
}

function useTargetHost() {
  const machines = useMachines();
  const { identity } = useWorkspace();
  const runtime = useContext(RuntimeContext);
  const session = machines.machines.find((entry) => entry.workspace.identity === identity)?.session;
  const standaloneHost = machines.oneMachine && runtime?.kind === "ssh" ? runtime.session.host : null;
  return session?.host ?? standaloneHost;
}

function useTargetLabel() {
  const machine = useMachines().machineName(useTargetHost() ?? "local");
  return (id: ComputeTargetId) => id === "local" ? machine : TARGET_LABELS[id]();
}

function TargetLogo({ id, size }: { id: ComputeTargetId; size: number }) {
  const { LocalIcon } = useMachines();
  const host = useTargetHost();
  if (id !== "local") return <BackendLogo kind={TARGET_KIND[id]} size={size} />;
  const Icon = host ? Server : LocalIcon;
  return <Icon size={size} strokeWidth={1.5} aria-hidden="true" />;
}

function computeLabel(target: ComputeDefault, targetLabel: (id: ComputeTargetId) => string) {
  const destination = targetLabel(target.backend);
  return target.flavor ? `${destination} · ${target.flavor}` : destination;
}

function ProjectSettingRow({
  title,
  own,
  defaultValue,
  onReset,
  children,
}: {
  title: string;
  own: boolean;
  defaultValue: string;
  onReset: () => void;
  children: ReactNode;
}) {
  return (
    <div className={cn(PROJECT_DEFAULT_ROW_CLASS_NAME, "items-start")}>
      <div className="min-w-0">
        <div className="flex items-center gap-2">
          <span dir="auto" className="project-default-title text-base font-medium">{title}</span>
          {own && <Badge size="small">{m.project_setting_changed()}</Badge>}
        </div>
        <p>
          {own ? m.project_setting_default_is({ value: defaultValue }) : m.project_setting_uses_default()}
        </p>
        {own && (
          <Button type="button" variant="ghost" size="small" className="mt-2 -ms-2" onClick={onReset}>
            <RotateCcw size={12} />{m.project_setting_reset()}
          </Button>
        )}
      </div>
      <div className="flex min-w-0 shrink-0 justify-end">{children}</div>
    </div>
  );
}

function ProjectComputeDefault({ settings, project, title }: { settings: ComputeSettings; project: Project; title: string }) {
  const workspace = useWorkspace();
  const targetLabel = useTargetLabel();
  const own = settings.projectDefault ?? null;
  const fallback = machineDefault(settings);
  const save = (compute: ComputeDefault | null) =>
    mutUpdateProjectSettings.runAsHeadlessPromise(workspace, project.id, { compute }, {});
  return (
    <ProjectSettingRow title={title} own={own !== null} defaultValue={computeLabel(fallback, targetLabel)} onReset={() => void save(null).catch(showSaveError)}>
      <DestinationPicker settings={settings} value={own} fallback={fallback} label={title} onSave={save} />
    </ProjectSettingRow>
  );
}

function showSaveError(error: unknown) {
  showAlert(error instanceof Error ? error.message : String(error), "error");
}

function DefaultComputeSection({ settings, project }: { settings: ComputeSettings; project: Project | null }) {
  const workspace = useWorkspace();
  const saveMachine = (target: ComputeDefault | null) =>
    mutSetComputeDefault.runAsHeadlessPromise(workspace, { backend: target?.backend ?? null, flavor: target?.flavor ?? null }, {});
  return (
    <section className="mb-8">
      <h2 className="mt-0 mx-0 mb-2 text-lg">{m.settings_page_default_destination()}</h2>
      <div className={SETTINGS_CARD_CLASS_NAME}>
        {project && <ProjectComputeDefault settings={settings} project={project} title={project.name} />}
        <div className={cn(PROJECT_DEFAULT_ROW_CLASS_NAME, "items-start")}>
          <div className="min-w-0">
            <div className="project-default-title text-base font-medium">{m.settings_compute_all_projects()}</div>
            <p>{m.settings_compute_all_projects_note()}</p>
          </div>
          <div className="flex min-w-0 shrink-0 justify-end">
            <DestinationPicker settings={settings} value={machineDefault(settings)} label={m.settings_compute_all_projects()} onSave={saveMachine} />
          </div>
        </div>
      </div>
    </section>
  );
}

const DEFAULT_TARGET_ID = "__default__";

function DestinationPicker({
  settings,
  value,
  fallback,
  label,
  onSave,
}: {
  settings: ComputeSettings;
  value: ComputeDefault | null;
  fallback?: ComputeDefault;
  label: string;
  onSave: (target: ComputeDefault | null) => Promise<unknown>;
}) {
  const savedBackend: ComputeTargetId | typeof DEFAULT_TARGET_ID = value?.backend ?? DEFAULT_TARGET_ID;
  const savedFlavor = value?.flavor ?? "";
  const [backend, setBackend] = useState(savedBackend);
  const [flavor, setFlavor] = useState(savedFlavor);
  const [customFlavor, setCustomFlavor] = useState(isCustomFlavor(savedBackend, savedFlavor));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const targetLabel = useTargetLabel();
  const target = settings.targets.find((candidate) => candidate.id === backend);
  const targetChoices = settings.targets
    .filter((candidate) => candidate.configured || candidate.id === savedBackend)
    .map((choice) => ({ id: choice.id, label: targetLabel(choice.id) }));
  const choices = fallback
    ? [{ id: DEFAULT_TARGET_ID, label: m.project_setting_default_choice({ value: computeLabel(fallback, targetLabel) }) }, ...targetChoices]
    : targetChoices;
  const picked = backend === DEFAULT_TARGET_ID ? null : backend;
  const flavored = picked !== null && FLAVORED_TARGETS.includes(picked);
  const flavorRequired = picked !== null && FLAVOR_REQUIRED.includes(picked);
  const flavorSuggestions = picked ? FLAVOR_SUGGESTIONS[picked] ?? [] : [];
  const unchanged =
    backend === savedBackend && (!flavored || flavor.trim() === savedFlavor);
  const destination = picked ? targetLabel(picked) : "";
  const usage = picked ? TARGET_USAGE[picked] : undefined;
  const helperText =
    saving
      ? m.settings_updating_default_destination()
      : flavorRequired && !flavor.trim()
        ? m.settings_flavor_unsaved({ destination })
        : backend === "ssh"
          ? m.settings_new_runs_use_ssh()
          : null;

  useEffect(() => {
    setBackend(savedBackend);
    setFlavor(savedFlavor);
    setCustomFlavor(isCustomFlavor(savedBackend, savedFlavor));
  }, [savedBackend, savedFlavor]);

  async function save(nextBackend: ComputeTargetId | typeof DEFAULT_TARGET_ID, nextFlavor: string) {
    if (saving) return;
    const target = nextBackend === DEFAULT_TARGET_ID
      ? null
      : { backend: nextBackend, flavor: FLAVORED_TARGETS.includes(nextBackend) ? nextFlavor.trim() || null : null };
    if (target && FLAVOR_REQUIRED.includes(target.backend) && !target.flavor) return;
    setSaving(true);
    setError(null);
    try {
      await onSave(target);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      setBackend(savedBackend);
      setFlavor(savedFlavor);
      setCustomFlavor(isCustomFlavor(savedBackend, savedFlavor));
    } finally {
      setSaving(false);
    }
  }

  function changeBackend(id: string) {
    if (id === DEFAULT_TARGET_ID) {
      setBackend(DEFAULT_TARGET_ID);
      setFlavor("");
      setCustomFlavor(false);
      if (savedBackend !== DEFAULT_TARGET_ID) void save(DEFAULT_TARGET_ID, "");
      return;
    }
    const next = settings.targets.find((candidate) => candidate.id === id);
    if (!next) return;
    setBackend(next.id);
    const nextFlavor = next.id === savedBackend ? savedFlavor : "";
    setFlavor(nextFlavor);
    setCustomFlavor(isCustomFlavor(next.id, nextFlavor));
    if (!FLAVOR_REQUIRED.includes(next.id)) void save(next.id, nextFlavor);
  }

  function changeFlavor(id: string) {
    if (id === CUSTOM_FLAVOR_ID) {
      setCustomFlavor(true);
      return;
    }
    setCustomFlavor(false);
    setFlavor(id);
    if (!flavorRequired || id) void save(backend, id);
  }

  return (
    <div className="w-72 max-w-full">
      <div>
        <form
          aria-label={label}
          className="flex flex-col gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (!unchanged) void save(backend, flavor);
          }}
        >
          <OptionPicker
            choices={choices}
            value={backend}
            variant="field"
            dropDown
            disabled={saving}
            renderIcon={(choice) => {
              const id = choice.id === DEFAULT_TARGET_ID ? fallback?.backend : settings.targets.find((target) => target.id === choice.id)?.id;
              return id ? <TargetLogo id={id} size={16} /> : null;
            }}
            onSelect={changeBackend}
          />
          {flavored && (
            <div>
              {customFlavor ? (
                <div className="relative">
                  <input
                    className="h-9 w-full rounded-md border border-border bg-background py-0 pe-10 ps-3 font-sans text-sm text-text outline-none focus:border-focus-border focus:ring-3 focus:ring-focus-ring"
                    type="text"
                    value={flavor}
                    onChange={(event) => setFlavor(event.target.value)}
                    onBlur={() => {
                      if (flavorRequired && !flavor.trim()) {
                        if (backend === savedBackend) {
                          setFlavor(savedFlavor);
                          setCustomFlavor(isCustomFlavor(savedBackend, savedFlavor));
                        }
                        return;
                      }
                      if (!unchanged) void save(backend, flavor);
                    }}
                    placeholder={m.settings_page_custom_flavor()}
                    autoFocus
                    autoComplete="off"
                    spellCheck={false}
                    disabled={saving}
                  />
                  <button
                    type="button"
                    className="absolute inset-y-0 end-0 inline-flex w-9 items-center justify-center text-muted hover:text-text"
                    aria-label={m.settings_page_choose_a_preset_flavor()}
                    title={m.settings_page_choose_a_preset_flavor()}
                    onMouseDown={(event) => event.preventDefault()}
                    onClick={() => setCustomFlavor(false)}
                  >
                    <ChevronDown size={12} />
                  </button>
                </div>
              ) : (
                <OptionPicker
                  choices={[
                    {
                      id: "",
                      label: flavorRequired ? m.settings_choose_flavor() : m.settings_no_default_flavor(),
                    },
                    ...(flavor && !flavorSuggestions.includes(flavor)
                      ? [{ id: flavor, label: m.settings_custom_value({ value: ltr(flavor) }) }]
                      : []),
                    ...flavorSuggestions.map((suggestion) => ({
                      id: suggestion,
                      label: suggestion,
                    })),
                    { id: CUSTOM_FLAVOR_ID, label: m.settings_page_custom_flavor_1c8a207() },
                  ]}
                  value={flavor}
                  variant="field"
                  dropDown
                  disabled={saving}
                  onSelect={changeFlavor}
                />
              )}
            </div>
          )}
        </form>
        {error && <div className="error mt-2.5">{error}</div>}
        {target && !target.configured && (
          <p className={SETTINGS_NOTE_CLASS_NAME}>
            {m.settings_page_this_saved_destination_is_not_configured_set_it()}
          </p>
        )}
      </div>
      {helperText && <p className="mt-2 mb-0 text-sm leading-relaxed text-subtext">{helperText}</p>}
      {usage && <p className="mt-1 mb-0 text-sm leading-relaxed text-subtext">{usage()}</p>}
    </div>
  );
}

function ComputeRow({
  target,
  name,
  isDefault,
  detail,
  attention,
  onOpen,
  onOpenEnvironment,
}: {
  target: ComputeTargetSummary;
  name: string;
  isDefault: boolean;
  detail: string;
  attention?: string;
  onOpen?: () => void;
  onOpenEnvironment: () => void;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);

  const detailId = elementId(`compute-${target.id}-detail`);
  const openable = Boolean(onOpen) && target.enabled;

  return (
    <div className={cn(AGENT_CARD_CLASS_NAME, "relative", openable && "transition-colors duration-120 ease-standard hover:bg-surface", !target.enabled && "opacity-52")}>
      {onOpen && (
        <button
          type="button"
          className="absolute inset-0 z-10 rounded-lg focus-visible:outline-2 focus-visible:outline-focus focus-visible:outline-offset-[-2px] disabled:cursor-default"
          onClick={onOpen}
          disabled={!target.enabled}
          aria-label={name}
          aria-describedby={detailId}
          aria-haspopup={QUICK_SETUP_TARGETS.includes(target.id) ? "dialog" : undefined}
        />
      )}
      <div className={AGENT_ROW_CLASS_NAME}>
        <AgentIconTile icon={BRAND_ICON} brand={(size) => <TargetLogo id={target.id} size={size} />} outline={false} />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span dir="auto" className="font-medium">{name}</span>
          <span id={detailId} dir="auto" className="wrap-anywhere text-sm text-subtext">
            {target.fromEnvironmentTab ? (
              <>
                {target.id === "tinker" ? m.settings_key_from() : m.settings_token_from()}{" "}
                <button
                  type="button"
                  className="relative z-20 text-accent-blue-strong underline-offset-2 hover:underline"
                  onClick={onOpenEnvironment}
                >
                  {m.settings_environment_tab()}
                </button>
              </>
            ) : target.enabled ? detail : target.disabledReason ?? detail}
          </span>
          {attention && <span className="text-sm text-accent-amber">{attention}</span>}
        </span>
        {isDefault && <Badge size="small" className="shrink-0">{m.settings_page_default_808d7dc()}</Badge>}
        {onOpen && <ChevronRight size={16} aria-hidden="true" className="shrink-0 text-muted rtl:rotate-180" />}
      </div>
    </div>
  );
}

const BACKEND_SECTION_CLASS_NAME = "font-sans text-base text-text [&_.settings-card]:mb-0 [&_.settings-form]:mt-6 [&_.settings-form]:border-t-0 [&_.settings-form]:pt-0 [&>.settings-form:first-child]:mt-0 [&>div:first-child]:border-t-0";

function BackendDetailPage({
  target,
  isDefault,
  onBack,
  remote,
}: {
  target: ComputeTargetSummary;
  isDefault: boolean;
  onBack: () => void;
  remote: boolean;
}) {
  return (
    <>
      <button
        type="button"
        className="settings-back mb-6 inline-flex items-center gap-2 text-sm font-medium text-subtext hover:text-text"
        onClick={onBack}
      >
        <ArrowLeft size={16} /> {m.settings_page_back_to_compute()}
      </button>
      <div className="flex items-center justify-between gap-6">
        <div className="flex min-w-0 items-center gap-3">
          <span className="flex h-10 w-10 flex-none items-center justify-center">
            <TargetLogo id={target.id} size={36} />
          </span>
          <h2 className="m-0 min-w-0 text-2xl">{TARGET_LABELS[target.id]()}</h2>
        </div>
        {isDefault && (
          <Badge className="flex-none">
            {m.settings_page_default_808d7dc()}
          </Badge>
        )}
      </div>
      <div className={cn("mt-6", BACKEND_SECTION_CLASS_NAME)}>
        {target.id === "ssh" && <SshSection />}
        {target.id === "slurm" && <SlurmSection />}
        {target.id === "openresearch" && <OpenResearchSection remote={remote} />}
      </div>
    </>
  );
}

const COMPUTE_CATALOG: { heading: () => string; targets: ComputeTargetId[] }[] = [
  { heading: m.compute_catalog_own, targets: ["ssh", "slurm", "k8s", "ray"] },
  { heading: m.compute_catalog_cloud, targets: ["openresearch", "modal", "hf", "vercel", "tinker"] },
];

type EditState = { dirty: boolean; saving: boolean };

function ComputeSetupDialog({ targetId: openedTarget, projectId, remote, cancel, isDisabled, onEditState }: DialogContentProps<void> & {
  targetId: ComputeTargetId | null;
  projectId: string | undefined;
  remote: boolean;
  onEditState: (state: EditState) => void;
}) {
  const workspace = useWorkspace();
  const { dialogs } = workspace;

  const settingsQuery = useQuery(workspace.queries.getComputeSettingsQuery(projectId));
  const settings = settingsQuery.data ?? null;
  const [targetId, setTargetId] = useState(openedTarget);
  const [editState, setEditState] = useState<EditState>({ dirty: false, saving: false });
  const [actions, setActions] = useState<HTMLDivElement | null>(null);
  const target = settings?.targets.find((item) => item.id === targetId);

  const updateEditState = useCallback((state: EditState) => {
    setEditState(state);
    onEditState(state);
  }, [onEditState]);

  const pick = (id: ComputeTargetId) => {
    if (id === "ssh") {
      cancel();
      showRemoteHostDialog(dialogs, { forCompute: true });
      return;
    }
    setTargetId(id);
  };

  const back = () => {
    const leave = () => {
      updateEditState({ dirty: false, saving: false });
      setTargetId(null);
    };
    if (!editState.dirty) {
      leave();
      return;
    }
    dialogs.showConfirmDialog({
      title: TARGET_LABELS.k8s(),
      description: m.settings_k8s_discard_changes(),
      destructive: true,
      onConfirm: leave,
      onCancel: "close",
    });
  };

  const catalog = settings && COMPUTE_CATALOG.map((group) => {
    const choices = group.targets.flatMap((id) => {
      const candidate = settings.targets.find((item) => item.id === id);
      if (!candidate || (candidate.configured && id !== "ssh")) return [];
      return [{
        key: id,
        name: id === "ssh" ? m.compute_ssh_machine() : TARGET_LABELS[id](),
        blurb: candidate.enabled ? TARGET_CARD_DESCRIPTIONS[id]() : candidate.disabledReason ?? TARGET_CARD_DESCRIPTIONS[id](),
        mark: <TargetLogo id={id} size={24} />,
        unavailable: !candidate.enabled,
        select: () => pick(id),
      }];
    });
    if (choices.length === 0) return null;
    return (
      <section key={group.targets[0]} className="mt-5 first:mt-0">
        <h3 className="mt-0 mb-2 text-sm font-medium text-subtext">{group.heading()}</h3>
        <ChoiceGrid choices={choices} columns={2} />
      </section>
    );
  });

  return (
    <DialogContent className={cn("relative flex max-h-[calc(100vh_-_40px)] max-w-full flex-col p-0 text-text", openedTarget ? "w-140" : "w-180")}>
      <div className="shrink-0 border-b border-border px-5 pt-5 pb-4">
        <IconButton className="absolute end-3.5 top-3.5" aria-label={m.window_close()} onClick={cancel} disabled={isDisabled || editState.saving}>
          <X size={16} />
        </IconButton>
        <DialogTitle className="m-0 flex items-center gap-2.5 pe-8 text-xl font-medium">
          {targetId && <TargetLogo id={targetId} size={24} />}
          {targetId ? TARGET_LABELS[targetId]() : m.compute_add()}
        </DialogTitle>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-4">
        {settingsQuery.error && !settings ? (
          <p role="alert" className="m-0 text-sm text-accent-red">{settingsQuery.error.message}</p>
        ) : !settings ? (
          <LoadingRow><Spinner /> {m.settings_page_checking_compute_targets()}</LoadingRow>
        ) : targetId === null ? catalog : (
          <DialogActionsSlot value={actions}>
            {targetId === "tinker" && target && <TinkerSection target={target} />}
            {targetId === "hf" && <HfSection remote={remote} />}
            {targetId === "modal" && <ModalSection />}
            {targetId === "ray" && <RaySection />}
            {targetId === "k8s" && <K8sSection onEditState={updateEditState} />}
            {targetId === "vercel" && <VercelSection />}
            {targetId === "slurm" && <div className={BACKEND_SECTION_CLASS_NAME}><SlurmSection /></div>}
            {targetId === "openresearch" && <div className={BACKEND_SECTION_CLASS_NAME}><OpenResearchSection remote={remote} /></div>}
          </DialogActionsSlot>
        )}
      </div>
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-t border-border px-5 py-3">
        {targetId && !openedTarget && (
          <Button variant="ghost" onClick={back} disabled={isDisabled || editState.saving}>
            <ArrowLeft size={14} />{m.onboarding_back()}
          </Button>
        )}
        <div className="ms-auto flex flex-wrap items-center justify-end gap-2">
          <div ref={setActions} className="peer contents" />
          {targetId ? (
            <Button variant="primary" className="peer-[:not(:empty)]:hidden" onClick={cancel} disabled={isDisabled || editState.saving}>{m.status_done()}</Button>
          ) : (
            <Button onClick={cancel} disabled={isDisabled}>{m.settings_page_cancel()}</Button>
          )}
        </div>
      </div>
    </DialogContent>
  );
}

function ComputeTab({
  project,
  onViewHistory,
  onOpenEnvironment,
  remote,
}: {
  project: Project | null;
  onViewHistory: () => void;
  onOpenEnvironment: () => void;
  remote: boolean;
}) {
  const scoped = useWorkspace();
  const usageAgent = useAgentMachines().of(scoped);
  const { useEngineHosts } = useWorkspace().queries;
  const { hostConnect } = useWorkspace().requests;
  const { showCustomDialog, showConfirmDialog } = useWorkspace().dialogs;

  const { getComputeSettingsQuery, getLocalMachineQuery } = useWorkspace().queries;
  const targetLabel = useTargetLabel();

  const settingsQuery = useQuery(getComputeSettingsQuery(project?.id));
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [selectedTarget, setSelectedTarget] = useState<ComputeTargetId | null>(null);
  const localMachineOptions = getLocalMachineQuery();
  const localMachineQuery = useQuery(localMachineOptions);
  const localMachine = localMachineQuery.data ?? null;
  const localMachineError = localMachineQuery.error?.message ?? null;
  useEffect(() => setSelectedTarget(null), [project?.id]);
  useEffect(() => {
    const open = () => { if (hostConnect.peek()) setSelectedTarget("ssh"); };
    open();
    return hostConnect.onSent(open);
  }, [hostConnect]);
  const needsConnect = [...worstPerAlias(useEngineHosts() ?? []).values()].filter((host) => host.status === "needs_auth");

  const defaultBackend = settings ? (settings.projectDefault ?? machineDefault(settings)).backend : undefined;
  const listed = settings
    ? settings.targets
      .filter((target) => target.configured || target.unverified)
      .sort((a, b) => Number(b.id === defaultBackend) - Number(a.id === defaultBackend))
    : [];

  const openSetup = (targetId: ComputeTargetId | null) => {
    let editState: EditState = { dirty: false, saving: false };
    showCustomDialog({
      component: ComputeSetupDialog,
      props: {
        targetId,
        projectId: project?.id,
        remote,
        onEditState: (state) => { editState = state; },
      },
      onConfirm: () => {},
      onCancel: () => {
        if (editState.saving) return Promise.reject(new Error("Compute setup is still saving"));
        if (!editState.dirty) return undefined;
        return new Promise<void>((resolve, reject) => showConfirmDialog({
          title: TARGET_LABELS.k8s(),
          description: m.settings_k8s_discard_changes(),
          destructive: true,
          onConfirm: resolve,
          onCancel: reject,
        }));
      },
    });
  };

  const selected = selectedTarget
    ? settings?.targets.find((target) => target.id === selectedTarget)
    : null;

  if (selected && !QUICK_SETUP_TARGETS.includes(selected.id)) {
    return (
      <BackendDetailPage
        target={selected}
        isDefault={defaultBackend === selected.id}
        onBack={() => setSelectedTarget(null)}
        remote={remote}
      />
    );
  }

  return (
    <>
      <p className="settings-sub mt-0 mx-0 mb-4.5 text-base leading-relaxed text-text">
        {m.settings_page_connect_compute_backends_and_choose_where_new_runs()}
      </p>
      <ComputeActivity projectId={project?.id} onViewHistory={onViewHistory} />
      {loadError ? (
        <div className="error">{loadError}</div>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_checking_compute_targets()}
        </LoadingRow>
      ) : (
        <>
          <ComputeFleetSection machine={usageAgent} dialogs={scoped.dialogs} />
          <DefaultComputeSection settings={settings} project={project} />
          <section className="mb-8">
            <div className="mb-3 flex items-center justify-between gap-3">
              <h2 className="m-0 text-lg">{m.settings_page_ready_to_use()}</h2>
              <Button onClick={() => openSetup(null)} aria-haspopup="dialog"><Plus size={14} />{m.compute_add()}</Button>
            </div>
            {listed.map((target) => (
              <ComputeRow
                key={`${project?.id ?? "none"}:${target.id}`}
                target={target}
                name={targetLabel(target.id)}
                isDefault={defaultBackend === target.id}
                detail={target.id === "local"
                  ? localMachine ? localMachineSummary(localMachine) : localMachineError ?? m.settings_page_detecting_hardware()
                  : target.summary}
                attention={target.unverified
                  ? m.settings_check_setup()
                  : target.id !== "ssh" || needsConnect.length === 0
                    ? undefined
                    : needsConnect.length === 1
                      ? m.settings_ssh_host_needs_connect({ host: ltr(needsConnect[0].alias) })
                      : m.settings_ssh_hosts_need_connect({ count: fmtNumber(needsConnect.length) })}
                onOpen={target.id === "local" ? undefined : QUICK_SETUP_TARGETS.includes(target.id)
                  ? () => openSetup(target.id)
                  : () => setSelectedTarget(target.id)}
                onOpenEnvironment={onOpenEnvironment}
              />
            ))}
          </section>
        </>
      )}
    </>
  );
}

function TinkerSection({ target }: { target: ComputeTargetSummary }) {
  const formId = useId();
  const workspace = useWorkspace();
  const { getTinkerSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;

  const [apiKey, setApiKey] = useState("");
  const [saving, setSaving] = useState(false);
  const [actionError, setError] = useState<string | null>(null);

  const settingsQuery = useQuery(getTinkerSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const error = actionError ?? settingsQuery.error?.message ?? null;
  const [refreshing, setRefreshing] = useState(false);
  const checking = settingsQuery.isPending || refreshing;

  async function refresh() {
    if (checking || saving) return;
    setRefreshing(true);
    setError(null);
    try {
      await queryClient.query({ ...getTinkerSettingsQuery(), staleTime: 0 });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (!apiKey.trim() || saving || checking) return;
    setSaving(true);
    setError(null);
    try {
      await mutSaveTinkerKey.runAsHeadlessPromise(workspace, apiKey.trim(), {});
      setApiKey("");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <>
      {!settings && checking ? <LoadingRow><Spinner /> {m.common_checking()}</LoadingRow> : settings && <dl className="m-0 flex items-center justify-between gap-4 text-sm">
        <dt className="font-medium text-subtext">{m.settings_page_status()}</dt>
        <dd className="m-0">
          <Badge variant={settings.validationStatus === "valid" ? "success" : settings.validationStatus === "invalid" ? "error" : "warning"}>
            {settings.validationStatus === "valid" ? m.settings_page_ready()
              : settings.validationStatus === "invalid" ? m.settings_tinker_invalid_key()
                : settings.validationStatus === "billingRequired" ? m.settings_tinker_billing_required()
                  : m.settings_page_not_configured()}
          </Badge>
        </dd>
      </dl>}
      {settings?.validationStatus === "billingRequired" && (
        <p className="mt-2 mb-0 text-sm text-subtext">
          <a className="underline" href="https://tinker.thinkingmachines.ai/" target="_blank" rel="noreferrer">{m.settings_tinker_billing_help()}</a>
        </p>
      )}
      {settings?.processEnv && <p className="mt-2 mb-0 text-sm text-subtext">{m.settings_tinker_env_override()}</p>}
      <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {target.configured || (settings !== null && settings.validationStatus !== "missing") ? m.settings_replace_key() : m.onboarding_api_key()}
          <Input
            type="password"
            value={apiKey}
            placeholder={settings?.maskedKey ?? ""}
            onChange={(e) => setApiKey(e.target.value)}
            autoComplete="new-password"
          />
        </label>
        {error && <p className="m-0 text-sm text-accent-red">{error}</p>}
        <DialogActions className="flex justify-end gap-2">
          <Button type="button" disabled={saving || checking} onClick={() => void refresh()}>
            <RefreshCw size={14} /> {checking ? m.common_checking() : m.settings_check_again()}
          </Button>
          <Button variant="primary" type="submit" form={formId} disabled={!apiKey.trim() || saving || checking}>
            {saving ? m.settings_validating() : m.common_save()}
          </Button>
        </DialogActions>
      </form>
    </>
  );
}

function HfStatusBadge({ settings }: { settings: HfSettings }) {
  if (settings.validationStatus === "missing") return <Badge variant="warning">{m.settings_page_not_configured()}</Badge>;
  if (settings.validationStatus === "invalid") return <Badge variant="error">{m.settings_page_invalid_token()}</Badge>;
  if (settings.validationStatus !== "valid") return null;
  if (settings.jobsWrite === false)
    return (
      <span className="inline-flex items-center gap-2">
        <Badge variant="warning">{m.settings_page_no_job_write_permission()}</Badge>
        <Tooltip content={m.settings_hf_write_permission_help()} className="text-subtext">
          <Info size={16} />
        </Tooltip>
      </span>
    );
  if (settings.sourceStaging === false)
    return (
      <span className="inline-flex items-center gap-2">
        <Badge variant="warning">{m.settings_page_no_bucket_permission()}</Badge>
        <Tooltip content={m.settings_hf_bucket_permission_help()} className="text-subtext">
          <Info size={16} />
        </Tooltip>
      </span>
    );
  if (settings.jobsWrite === true && settings.sourceStaging === true)
    return <Badge variant="success">{m.settings_page_ready()}</Badge>;
  return null;
}

export function HfSection({ remote }: { remote: boolean }) {
  const formId = useId();
  const workspace = useWorkspace();
  const { getHfSettingsQuery } = workspace.queries;
  const { queryClient } = workspace;

  const settingsQuery = useQuery(getHfSettingsQuery());
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [token, setToken] = useState("");
  const [saving, setSaving] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [namespaceSaving, setNamespaceSaving] = useState(false);
  const namespaceLabelId = useId();
  const login = useCommandRun();
  const busy = saving || refreshing || namespaceSaving;

  async function chooseNamespace(id: string) {
    if (!settings?.username || busy) return;
    setNamespaceSaving(true);
    setError(null);
    try {
      await mutSaveHfNamespace.runAsHeadlessPromise(workspace, id === settings.username ? null : id, {});
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setNamespaceSaving(false);
    }
  }

  async function refresh() {
    if (busy || (!settings && !loadError)) return;
    setRefreshing(true);
    setError(null);
    try {
      await queryClient.query({ ...getHfSettingsQuery(), staleTime: 0 });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRefreshing(false);
    }
  }

  async function submit(e: React.SubmitEvent) {
    e.preventDefault();
    if (!token.trim() || busy || (!settings && !loadError)) return;
    setSaving(true);
    setError(null);
    try {
      await mutSaveHfToken.runAsHeadlessPromise(workspace, token.trim(), {});
      setToken("");
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  }

  const personalNamespace = settings?.namespaceError && settings.namespaceSource === "syncedEnv" ? settings.username : null;

  return (
    <>
      {loadError ? (
        <div className="error">{loadError}</div>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading_status()}
        </LoadingRow>
      ) : (
        <>
          <dl className="m-0 flex flex-col gap-3 text-sm">
            {settings.username && <div className="flex items-center justify-between gap-4">
              <dt className="font-medium text-subtext">{m.settings_page_account()}</dt>
              <dd className="m-0 text-text">
                {settings.username}
              </dd>
            </div>}
            {settings.username && settings.orgs.length > 0 && !(settings.namespaceError && settings.namespaceSource === "env") && (
              <div className="flex items-center justify-between gap-4">
                <dt id={namespaceLabelId} className="font-medium text-subtext">{m.settings_hf_namespace()}</dt>
                <dd className="m-0 min-w-0">
                  <OptionPicker
                    choices={[
                      { id: settings.username, label: m.settings_hf_namespace_personal({ name: ltr(settings.username) }) },
                      ...settings.orgs.map((org) => ({
                        id: org.name,
                        label: org.plan
                          ? m.settings_hf_namespace_org_plan({ name: ltr(org.name), plan: ltr(org.plan) })
                          : org.name,
                      })),
                    ]}
                    value={settings.namespaceError ? null : (settings.namespace ?? settings.username)}
                    placeholder={m.settings_hf_namespace_choose()}
                    ariaLabelledBy={namespaceLabelId}
                    variant="field"
                    floating
                    dropDown
                    disabled={settings.namespaceSource === "env" || busy}
                    onSelect={(id) => void chooseNamespace(id)}
                  />
                </dd>
              </div>
            )}
            {(settings.validationStatus === "missing" || settings.validationStatus === "invalid" ||
              (settings.validationStatus === "valid" && (settings.jobsWrite !== null || settings.sourceStaging === false))) && (
                <div className="flex items-center justify-between gap-4">
                  <dt className="font-medium text-subtext">{m.settings_page_status()}</dt>
                  <dd className="m-0 text-text"><HfStatusBadge settings={settings} /></dd>
                </div>
              )}
          </dl>
          {settings.validationStatus === "unreachable" && settings.validationError && (
            <p className={COMPUTE_DIAGNOSTIC_CLASS_NAME}>{settings.validationError}</p>
          )}
          {settings.namespaceError && <p className={COMPUTE_DIAGNOSTIC_CLASS_NAME}>{settings.namespaceError}</p>}
          {personalNamespace && (
            <Button
              type="button"
              className="mt-2 self-start"
              disabled={busy}
              onClick={() => void chooseNamespace(personalNamespace)}
            >
              {m.settings_hf_namespace_use_personal({ name: ltr(personalNamespace) })}
            </Button>
          )}
          {settings.namespaceSource === "env" && (
            <p className={SETTINGS_NOTE_CLASS_NAME}>{m.settings_hf_namespace_env_override()}</p>
          )}
          {settings.sourceStaging === null && settings.sourceStagingError && (
            <p className={COMPUTE_DIAGNOSTIC_CLASS_NAME}>{settings.sourceStagingError}</p>
          )}
          {settings.source === "env" && (
            <p className={SETTINGS_NOTE_CLASS_NAME}>
              {m.settings_page_hf_token_is_set_in_the_environment_and()}
            </p>
          )}
          {settings.validationStatus === "valid" && settings.jobsWrite === null && !settings.namespaceError && (
            <RunnableNote
              note={m.settings_hf_token_help({ login: "`hf auth login`", url: ltr("huggingface.co/settings/tokens") })}
              className={SETTINGS_NOTE_CLASS_NAME}
              disabled={remote}
              onRun={login.start}
            />
          )}
          <CommandRunTerminal run={login.run} onComplete={() => void settingsQuery.refetch()} onClose={login.clear} />
        </>
      )}
      <form id={formId} className="mt-5 flex flex-col gap-4" onSubmit={(e) => void submit(e)}>
        <label className="flex flex-col gap-2 text-sm font-medium text-subtext">
          {settings?.configured ? m.settings_replace_token() : m.settings_new_token()}
          <Input
            type="password"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            placeholder={settings?.maskedToken ?? m.settings_page_hf()}
            autoComplete="off"
          />
        </label>
        {error && <div className="error">{error}</div>}
        <DialogActions className="flex justify-end gap-2">
          <Button type="button" disabled={busy || (!settings && !loadError)} onClick={() => void refresh()}>
            <RefreshCw size={14} /> {refreshing ? m.common_checking() : m.settings_check_again()}
          </Button>
          <Button variant="primary" type="submit" form={formId} disabled={!token.trim() || busy || (!settings && !loadError)}>
            {saving ? m.settings_validating() : m.common_save()}
          </Button>
        </DialogActions>
      </form>
    </>
  );
}

const HF_TOKEN_RE = /^hf_[A-Za-z0-9]{10,}$/;

function HfHintRow() {
  return (
    <tr>
      {/* colSpan tracks the EnvRow/AddVarRow column count */}
      <td colSpan={3}>
        <p dir="auto" className={SETTINGS_NOTE_CLASS_NAME}>
          {m.settings_page_this_value_looks_like_a_hugging_face_token()}{" "}
          <code>HF_TOKEN</code>{m.settings_page_save_it_under_that_key_if_it_apos()}
        </p>
      </td>
    </tr>
  );
}

const RECOMMENDED_ENV_KEYS = ["TINKER_API_KEY", "HF_TOKEN", "WANDB_API_KEY"];

function showEnvError(name: string, err: unknown) {
  const message = err instanceof Error ? err.message : String(err);
  showAlert(message.includes(name) ? message : `${name}: ${message}`, "error");
}

function EnvDescription({ name, description, projectId }: { name: string; description: string; projectId?: string }) {
  const workspace = useWorkspace();

  const [value, setValue] = useState(description);
  // Reset during render: an effect would also rerun when a hidden machine is shown and erase the edit.
  const [shown, setShown] = useState(description);
  if (shown !== description) {
    setShown(description);
    setValue(description);
  }

  function save() {
    if (value.trim() === description) return;
    mutSetEnvVar.runWithOptions(workspace, { key: name, description: value.trim(), projectId }, {
      onError: (err) => { setValue(description); showEnvError(name, err); },
    });
  }

  return (
    <Input
      variant="inline"
      className="h-6 text-sm text-subtext"
      value={value}
      onChange={(e) => setValue(e.target.value)}
      onBlur={save}
      onKeyDown={(e) => {
        if (e.key === "Enter") e.currentTarget.blur();
        if (e.key === "Escape") setValue(description);
      }}
      placeholder={m.settings_env_add_description()}
      aria-label={m.settings_env_description_of({ name: ltr(name) })}
    />
  );
}

function EnvRow({
  name,
  entry,
  projectId,
  remote,
}: {
  name: string;
  entry: EnvVarView | undefined;
  projectId?: string;
  remote: boolean;
}) {
  const workspace = useWorkspace();
  const { showCustomDialog } = workspace.dialogs;
  const agentProvider = envVarProvider(name);

  const plain = entry?.value != null;
  const stored = entry?.value ?? "";
  const [value, setValue] = useState(stored);
  const [saving, setSaving] = useState(false);
  // Reset during render: an effect would also rerun when a hidden machine is shown and erase the edit.
  const [shownStored, setShownStored] = useState(stored);
  if (shownStored !== stored) {
    setShownStored(stored);
    setValue(stored);
  }
  const dirty = value.trim() !== stored;

  async function save() {
    // An unchanged plain row shows a cleaned value; resaving it would drop a token in the stored URL.
    if (!value.trim() || saving || (plain && !dirty)) return;
    setSaving(true);
    try {
      const saved = await mutSetEnvVar.runAsHeadlessPromise(workspace, { key: name, value: value.trim(), projectId }, {});
      const vars = projectId ? saved.projectVars : saved.vars;
      setValue(plain ? vars?.find((v) => v.key === name)?.value ?? "" : "");
    } catch (err) {
      showEnvError(name, err);
    } finally {
      setSaving(false);
    }
  }

  function remove() {
    if (saving) return;
    mutDeleteEnvVar.runWithOptions(workspace, name, projectId, { onError: (err) => showEnvError(name, err) });
  }

  function addAsAgent() {
    if (!agentProvider) return;
    showCustomDialog({
      component: AddAgentDialog,
      props: {
        remote,
        fromEnv: { provider: agentProvider, envKey: name, projectId },
        onCustomAcp: () => {},
        onEditAcp: () => {},
      },
      onConfirm: (added) => {
        if (added.name) showAlert(m.settings_env_added_agent({ name: autoDir(added.name) }), "info");
      },
      onCancel: "disable",
    });
  }

  return (
    <>
      <tr>
        <td>
          <div className="font-mono text-sm">{name}</div>
          {entry && <EnvDescription name={name} description={entry.description ?? ""} projectId={projectId} />}
        </td>
        <td className="text-base text-subtext">
          {entry && !plain ? (
            <>
              {entry.maskedValue}
              {entry.inProcessEnv && <Badge>{m.settings_page_overridden_by_env()}</Badge>}
            </>
          ) : (
            <Input
              variant="inline"
              className="text-base"
              type={plain ? "text" : "password"}
              value={value}
              onChange={(e) => setValue(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void save();
                }
                if (e.key === "Escape" && !saving) setValue(stored);
              }}
              placeholder={m.settings_page_value()}
              aria-label={m.a11y_value_for({ name: ltr(name) })}
              autoComplete={plain ? "off" : "new-password"}
              disabled={saving}
            />
          )}
          {plain && entry.inProcessEnv && <Badge>{m.settings_page_overridden_by_env()}</Badge>}
        </td>
        <td>
          {entry && !(plain && dirty && value.trim()) ? (
            <>
              {agentProvider && (
                <Tooltip interactive content={m.settings_env_add_as_agent()}>
                  <IconButton
                    aria-label={m.settings_env_add_as_agent_for({ name: ltr(name) })}
                    aria-haspopup="dialog"
                    onClick={addAsAgent}
                    disabled={saving}
                  >
                    <Bot size={14} />
                  </IconButton>
                </Tooltip>
              )}
              <Tooltip interactive content={m.a11y_delete_item({ name: ltr(name) })}>
                <IconButton
                  className="[&:hover:not(:disabled)]:text-accent-red"
                  aria-label={m.a11y_delete_item({ name: ltr(name) })}
                  onClick={remove}
                  disabled={saving}
                >
                  <Trash2 size={14} />
                </IconButton>
              </Tooltip>
            </>
          ) : (
            value.trim() && (
              <Button size="small" onClick={() => void save()} disabled={saving}>
                {saving ? m.common_saving() : m.common_save()}
              </Button>
            )
          )}
        </td>
      </tr>
      {!entry && name !== "HF_TOKEN" && HF_TOKEN_RE.test(value.trim()) && <HfHintRow />}
    </>
  );
}

function AddVarRow({ projectId, onDone }: { projectId?: string; onDone: () => void }) {
  const workspace = useWorkspace();

  const [key, setKey] = useState("");
  const [value, setValue] = useState("");
  const [saving, setSaving] = useState(false);

  async function save() {
    if (!key.trim() || !value.trim() || saving) return;
    setSaving(true);
    try {
      await mutSetEnvVar.runAsHeadlessPromise(workspace, { key: key.trim(), value: value.trim(), projectId }, {});
      onDone();
    } catch (err) {
      showEnvError(key.trim(), err);
    } finally {
      setSaving(false);
    }
  }

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Enter") {
      e.preventDefault();
      void save();
    }
    if (e.key === "Escape" && !saving) onDone();
  };

  return (
    <>
      <tr>
        <td>
          <Input
            autoFocus
            variant="inline"
            className="font-mono text-sm"
            type="text"
            value={key}
            onChange={(e) => setKey(e.target.value)}
            onKeyDown={onKeyDown}
            placeholder="MY_API_KEY"
            aria-label={m.settings_page_new_variable_key()}
            autoComplete="off"
            spellCheck={false}
            disabled={saving}
          />
        </td>
        <td>
          <Input
            variant="inline"
            className="text-base"
            type="password"
            value={value}
            onChange={(e) => setValue(e.target.value)}
            onKeyDown={onKeyDown}
            placeholder={m.settings_page_value()}
            aria-label={m.settings_page_new_variable_value()}
            autoComplete="new-password"
            disabled={saving}
          />
        </td>
        <td>
          <Button size="small"
            onClick={() => void save()}
            disabled={saving || !key.trim() || !value.trim()}
          >
            {saving ? m.common_saving() : m.common_save()}
          </Button>
          <Tooltip interactive content={m.settings_page_cancel()}>
            <IconButton
              aria-description={m.settings_page_cancel()}
              aria-label={m.settings_page_cancel_new_variable()}
              onClick={onDone}
              disabled={saving}
            >
              <X size={14} />
            </IconButton>
          </Tooltip>
        </td>
      </tr>
      {key.trim() !== "HF_TOKEN" && HF_TOKEN_RE.test(value.trim()) && <HfHintRow />}
    </>
  );
}

const ENV_TABLE_CLASS_NAME = "env-table w-full table-fixed border-collapse text-base [&_td:first-child]:w-[32%] [&_td:first-child]:wrap-anywhere [&_.badge]:ms-2 [&_td]:h-12 [&_td]:pt-0 [&_td]:pe-2.5 [&_td]:pb-0 [&_td]:ps-0 [&_td]:align-middle [&_td]:border-b [&_td]:border-b-border-variant [&_tr:last-child_td]:border-b-0 [&_td:last-child]:w-29 [&_td:last-child]:whitespace-nowrap [&_td:last-child]:text-end [&_td[colspan]]:whitespace-normal [&_td[colspan]]:text-start [&_.icon-btn]:ms-2 [&_.icon-btn]:align-middle";

function EnvVarsSection({ project, remote }: { project: Project | null; remote: boolean }) {
  const varsQuery = useQuery(useWorkspace().queries.getEnvVarsQuery(project?.id));
  const settings = varsQuery.data ?? null;
  const vars = settings?.vars ?? null;
  const projectVars = settings?.projectVars ?? [];
  const loadError = settings ? null : varsQuery.error?.message ?? null;
  const [adding, setAdding] = useState(false);

  const customKeys =
    vars === null ? [] : vars.map((v) => v.key).filter((k) => !RECOMMENDED_ENV_KEYS.includes(k));
  const names = [...RECOMMENDED_ENV_KEYS, ...customKeys];

  return (
    <>
      <div className="mb-4.5 flex items-center justify-between gap-4">
        <p className="m-0 text-base leading-relaxed text-text">
          {project ? m.settings_env_project_scope_note() : m.settings_env_scope_note()}
        </p>
        <Button size="small" className="shrink-0"
          onClick={() => setAdding(true)}
          disabled={adding || vars === null}
        >
          <Plus size={12} /> {m.settings_page_add_variable()}
        </Button>
      </div>
      <div className={SETTINGS_CARD_CLASS_NAME}>
        {loadError ? (
          <div className="error">{loadError}</div>
        ) : vars === null ? (
          <LoadingRow>
            <Spinner /> {m.settings_page_loading()}
          </LoadingRow>
        ) : project && projectVars.length === 0 && !adding ? (
          <p className="m-0 text-base text-subtext">{m.settings_env_project_empty()}</p>
        ) : (
          <table className={ENV_TABLE_CLASS_NAME}>
            <tbody>
              {project
                ? projectVars.map((entry) => <EnvRow key={entry.key} name={entry.key} entry={entry} projectId={project.id} remote={remote} />)
                : names.map((name) => <EnvRow key={name} name={name} entry={vars.find((v) => v.key === name)} remote={remote} />)}
              {adding && (
                <AddVarRow projectId={project?.id} onDone={() => setAdding(false)} />
              )}
            </tbody>
          </table>
        )}
        {!project && vars?.some((v) => v.key === "TRACKIO_SERVER_URL" || v.key === "TRACKIO_SPACE_ID") && (
          <TrackioCheck
            key={vars.filter((v) => v.key.startsWith("TRACKIO_")).map((v) => `${v.key}=${v.value ?? v.maskedValue}`).join()}
            space={vars.some((v) => v.key === "TRACKIO_SPACE_ID")}
          />
        )}
      </div>
    </>
  );
}

function TrackioCheck({ space }: { space: boolean }) {
  const { trackioPreflight } = useWorkspace().api;

  const [test, setTest] = useState<"testing" | TrackioPreflight | null>(null);

  async function runPreflight() {
    setTest("testing");
    try {
      setTest(await trackioPreflight());
    } catch (err) {
      setTest({ reachable: false, version: null, writeAccess: null, spaceStage: null, error: err instanceof Error ? err.message : String(err) });
    }
  }

  const result = test === null || test === "testing" ? null : test;
  const details = result
    ? [
        result.version && m.settings_trackio_version({ version: ltr(result.version) }),
        result.spaceStage && result.spaceStage !== "RUNNING" && m.settings_trackio_space_stage({ stage: ltr(result.spaceStage) }),
        result.writeAccess === true && (space ? m.settings_trackio_hf_write_ok() : m.settings_trackio_write_ok()),
        result.writeAccess === false && (space ? m.settings_trackio_hf_write_rejected() : m.settings_trackio_write_rejected()),
      ].filter(Boolean)
    : [];
  return (
    <div className="mt-3">
      <div className="flex items-center gap-2.5">
        <Button type="button" size="small" onClick={() => void runPreflight()} disabled={test === "testing"}>
          {m.settings_trackio_test()}
        </Button>
        <PreflightBadge test={test} />
      </div>
      {details.length > 0 && <p className="m-0 mt-2 text-sm text-subtext">{details.join(" · ")}</p>}
      {result?.error && <p className={COMPUTE_DIAGNOSTIC_CLASS_NAME}>{result.error}</p>}
    </div>
  );
}

const THEME_OPTIONS: {
  value: ThemePreference;
  label: () => string;
  icon: typeof Monitor;
}[] = [
    { value: "system", label: m.settings_theme_system, icon: Monitor },
    { value: "light", label: m.settings_theme_light, icon: Sun },
    { value: "dark", label: m.settings_theme_dark, icon: Moon },
  ];

const CHAT_WIDTH_OPTIONS: { value: ChatWidth; label: () => string }[] = [
  { value: "balanced", label: m.settings_chat_width_balanced },
  { value: "wide", label: m.settings_chat_width_wide },
  { value: "full", label: m.settings_chat_width_full },
];

const LOCALE_CHOICES: { id: Locale; label: string }[] = [
  { id: "en", label: "English" },
  { id: "zh-CN", label: "简体中文" },
  { id: "fa", label: "فارسی" },
  { id: "ar", label: "العربية" },
  { id: "es", label: "Español" },
  { id: "hi", label: "हिन्दी" },
  { id: "ko", label: "한국어" },
  { id: "ja", label: "日本語" },
  { id: "pl", label: "Polski" },
  { id: "ru", label: "Русский" },
  { id: "tr", label: "Türkçe" },
  { id: "vi", label: "Tiếng Việt" },
  { id: "te", label: "తెలుగు" },
];

function AppearanceTab() {
  const locale = useLocale();
  const [preference, setPreference] = useThemePreference();
  const [coloredMarkdown, setColoredMarkdown] = useColoredMarkdown();
  const [chatWidth, setChatWidth] = useChatWidth();
  const [sidebarGrouping, setSidebarGrouping] = useSidebarGrouping();
  const [workingPlace, setWorkingPlace] = useWorkingPlace();

  const onKeyDown = (e: React.KeyboardEvent) => {
    const dir =
      e.key === "ArrowRight" || e.key === "ArrowDown"
        ? 1
        : e.key === "ArrowLeft" || e.key === "ArrowUp"
          ? -1
          : 0;
    if (!dir) return;
    e.preventDefault();
    const radios = [
      ...e.currentTarget.querySelectorAll<HTMLButtonElement>('[role="radio"]'),
    ];
    const from = radios.findIndex((r) => r === document.activeElement);
    const anchor =
      from === -1 ? THEME_OPTIONS.findIndex((o) => o.value === preference) : from;
    const next = (anchor + dir + THEME_OPTIONS.length) % THEME_OPTIONS.length;
    setPreference(THEME_OPTIONS[next].value);
    radios[next]?.focus();
  };

  const groupingOptions: { value: SidebarGrouping; label: () => string }[] = [
    { value: "inbox", label: m.sidebar_one_list },
    { value: "projects", label: m.projects_home_projects },
  ];
  const workingPlaceOptions: { value: WorkingPlace; label: () => string }[] = [
    { value: "above", label: m.sidebar_working_above },
    { value: "below", label: m.sidebar_working_below },
    { value: "bottom", label: m.sidebar_working_bottom },
  ];

  return (
    <div className="settings-stack">
      <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
        <h2>{m.settings_appearance_heading()}</h2>
        <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`}>
          <div className={`${PROJECT_DEFAULT_ROW_CLASS_NAME} flex-wrap gap-y-2`}>
            <div className="project-default-title text-base font-medium">{m.settings_theme_heading()}</div>
            <div
              className={`${SEGMENTED_CLASS_NAME} theme-segmented flex-none`}
              role="radiogroup"
              aria-label={m.settings_theme_heading()}
              onKeyDown={onKeyDown}
            >
              {THEME_OPTIONS.map(({ value, label, icon: Icon }) => (
                <button
                  key={value}
                  type="button"
                  role="radio"
                  aria-checked={preference === value}
                  tabIndex={preference === value ? 0 : -1}
                  className={`theme-segment ${preference === value ? "active" : ""}`}
                  onClick={() => setPreference(value)}
                >
                  <Icon size={14} />
                  {label()}
                </button>
              ))}
            </div>
          </div>
          <div className={`${PROJECT_DEFAULT_ROW_CLASS_NAME} flex-wrap gap-y-2`}>
            <div>
              <div className="project-default-title text-base font-medium">{m.settings_chat_width_heading()}</div>
              <p>{m.settings_chat_width_description()}</p>
            </div>
            <div
              className={`${SEGMENTED_CLASS_NAME} flex-none`}
              role="group"
              aria-label={m.settings_chat_width_heading()}
            >
              {CHAT_WIDTH_OPTIONS.map(({ value, label }) => (
                <button
                  key={value}
                  type="button"
                  aria-pressed={chatWidth === value}
                  className={chatWidth === value ? "active" : ""}
                  onClick={() => setChatWidth(value)}
                >
                  {label()}
                </button>
              ))}
            </div>
          </div>
          <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
            <div>
              <div className="project-default-title text-base font-medium">{m.settings_colored_markdown_heading()}</div>
              <p>{m.settings_colored_markdown_description()}</p>
            </div>
            <Switch
              type="button"
              checked={coloredMarkdown}
              aria-label={m.settings_colored_markdown_heading()}
              onClick={() => setColoredMarkdown(!coloredMarkdown)}
            />
          </div>
          <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
            <div className="project-default-title text-base font-medium">{m.settings_language_heading()}</div>
            <div className="w-52 flex-none">
              <OptionPicker
                choices={LOCALE_CHOICES}
                value={locale}
                variant="field"
                dropDown
                onSelect={(next) => {
                  if (isLocale(next)) setLocale(next);
                }}
              />
            </div>
          </div>
        </div>
      </section>
      <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
        <h2>{m.settings_sidebar_heading()}</h2>
        <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`}>
          <div className={`${PROJECT_DEFAULT_ROW_CLASS_NAME} flex-wrap gap-y-2`}>
            <div>
              <div className="project-default-title text-base font-medium">{m.sidebar_group_by()}</div>
              <p>{m.settings_sidebar_grouping_description()}</p>
            </div>
            <div
              className={`${SEGMENTED_CLASS_NAME} flex-none`}
              role="group"
              aria-label={m.sidebar_group_by()}
            >
              {groupingOptions.map(({ value, label }) => (
                <button
                  key={value}
                  type="button"
                  aria-pressed={sidebarGrouping === value}
                  className={sidebarGrouping === value ? "active" : ""}
                  onClick={() => setSidebarGrouping(value)}
                >
                  {label()}
                </button>
              ))}
            </div>
          </div>
          {sidebarGrouping === "inbox" && (
            <div className={`${PROJECT_DEFAULT_ROW_CLASS_NAME} flex-wrap gap-y-2`}>
              <div>
                <div className="project-default-title text-base font-medium">{m.sidebar_working_section()}</div>
                <p>{m.settings_sidebar_working_description()}</p>
              </div>
              <div
                className={`${SEGMENTED_CLASS_NAME} flex-none`}
                role="group"
                aria-label={m.sidebar_working_section()}
              >
                {workingPlaceOptions.map(({ value, label }) => (
                  <button
                    key={value}
                    type="button"
                    aria-pressed={workingPlace === value}
                    className={workingPlace === value ? "active" : ""}
                    onClick={() => setWorkingPlace(value)}
                  >
                    {label()}
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      </section>
    </div>
  );
}

const CHANNEL_LABELS: Record<InstallChannel, () => string> = {
  installer: m.updates_channel_installer,
  "app-bundle": m.updates_channel_app,
  appimage: m.updates_channel_appimage,
  portable: m.updates_channel_portable,
  cargo: m.updates_channel_cargo,
  homebrew: m.updates_channel_homebrew,
  nix: m.updates_channel_nix,
  unknown: m.updates_channel_unknown,
};

const MANUAL_UPDATE_HINT: Partial<Record<InstallChannel, () => string>> = {
  cargo: m.updates_hint_cargo,
  homebrew: m.updates_hint_homebrew,
  nix: m.updates_hint_nix,
};

function UpdatesTab() {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;

  const { status, error: loadError } = useUpdateStatus();
  const runtime = useRuntime();
  const [busy, setBusy] = useState<"apply" | "cli" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const channelGroupRef = useRef<HTMLDivElement>(null);
  const restart = useRestartApp(status);
  const locked = busy !== null || restart.restarting;

  if (!status) {
    return (
      <>
        <h2>{m.settings_page_updates()}</h2>
        {loadError ? (
          <div className={SETTINGS_CARD_CLASS_NAME}>
            <div className="error">{loadError}</div>
          </div>
        ) : (
          <LoadingRow>
            <Spinner /> {m.settings_page_loading()}
          </LoadingRow>
        )}
      </>
    );
  }

  const run = async (which: "apply" | "cli", action: () => Promise<unknown>) => {
    setBusy(which);
    setError(null);
    try {
      await action();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(null);
    }
  };

  const showError = (e: unknown) => setError(e instanceof Error ? e.message : String(e));

  const applyChannel = (channel: "stable" | "canary") => {
    setError(null);
    mutSetReleaseChannel.runWithOptions(workspace, channel, { onError: showError });
    requestAnimationFrame(() => {
      const group = channelGroupRef.current;
      if (group?.contains(document.activeElement)) group.querySelector<HTMLButtonElement>(`[data-channel="${channel}"]`)?.focus();
    });
  };

  const changeChannel = (channel: "stable" | "canary") => {
    if (locked || status.releaseChannel === channel) return;
    if (channel === "canary") showConfirmDialog({
      title: m.settings_canary_confirm_title(),
      description: m.settings_canary_confirm_description(),
      confirmLabel: m.settings_canary_confirm_action(),
      onCancel: "close",
      onConfirm: async () => {
        setError(null);
        await mutSetReleaseChannel.runAsHeadlessPromise(workspace, "canary", {});
      },
    });
    else applyChannel(channel);
  };

  return <>{(
    <>
      <h2>{m.settings_page_updates()}</h2>
      <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`}>
        <div className={`${KV_CLASS_NAME} pb-3.5`}>
          <div className="k">{m.settings_page_version()}</div>
          <div className="v">{status.current}</div>
          <div className="k">{m.settings_page_latest()}</div>
          <div className="v">{status.latest ?? "—"}</div>
          <div className="k">{m.settings_page_install()}</div>
          <div className="v">{CHANNEL_LABELS[status.channel]()}</div>
        </div>

        {status.restartRequired && (
          <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
            <div>
              <div className="project-default-title text-base font-medium">
                {m.settings_page_restart_to_finish_updating()}
              </div>
              <p>
                {restart.error
                  ? m.update_banner_restart_failed({ error: restart.error })
                  : m.settings_restart_version({ installed: ltr(status.installedVersion ?? "—"), current: ltr(status.current) })}
              </p>
            </div>
            {status.canRestart && (
              <Button
                size="small"
                type="button"
                disabled={locked}
                onClick={restart.restart}
              >
                {restart.restarting ? m.update_banner_restarting() : m.update_banner_restart()}
              </Button>
            )}
          </div>
        )}

        {status.selfUpdates ? (
          <>
            {status.releaseChannelsAvailable && (
              <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
                <div>
                  <div className="project-default-title text-base font-medium">{m.settings_update_channel()}</div>
                  <p>{status.releaseChannel === "stable" ? m.settings_update_stable_description() : m.settings_update_canary_description()}</p>
                </div>
                <div ref={channelGroupRef} className={SEGMENTED_CLASS_NAME} role="radiogroup" aria-label={m.settings_update_channel()}
                  aria-disabled={locked}
                  onKeyDown={(event) => {
                    if (locked || !["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"].includes(event.key)) return;
                    event.preventDefault();
                    const next = status.releaseChannel === "stable" ? "canary" : "stable";
                    changeChannel(next);
                  }}>
                  {(["stable", "canary"] as const).map((channel) => (
                    <button key={channel} type="button" role="radio" data-channel={channel}
                      aria-checked={status.releaseChannel === channel} tabIndex={status.releaseChannel === channel ? 0 : -1}
                      className={status.releaseChannel === channel ? "active" : ""}
                      onClick={() => changeChannel(channel)}>
                      {channel === "stable" ? m.settings_update_channel_stable() : m.settings_update_channel_canary()}
                    </button>
                  ))}
                </div>
              </div>
            )}
            <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
              <div>
                <div className="project-default-title text-base font-medium">
                  {m.settings_page_install_updates_automatically()}
                </div>
                <p>
                  {m.settings_page_new_releases_are_downloaded_and_installed_in_the()}
                  {status.envDisabled &&
                    m.settings_updates_disabled_by_env()}
                </p>
              </div>
              <Switch
                type="button"
                checked={status.autoUpdate}
                aria-label={m.settings_page_install_updates_automatically()}
                disabled={locked}
                onClick={() => {
                  setError(null);
                  mutSetAutoUpdate.runWithOptions(workspace, !status.autoUpdate, { onError: showError });
                }}
              />
            </div>
            <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
              <div>
                <div className="project-default-title text-base font-medium">
                  {status.waitingForStable ? m.settings_waiting_for_stable() : status.waitingForCanary ? m.settings_waiting_for_canary() : status.updateAvailable ? m.settings_update_to_version({ version: ltr(status.latest ?? "—") }) : m.settings_check_for_updates()}
                </div>
                <p>
                  {status.waitingForStable
                    ? m.settings_stable_catches_up()
                    : status.waitingForCanary
                    ? m.settings_canary_catches_up()
                    : status.updateAvailable
                    ? m.settings_install_release_now()
                    : m.settings_checks_automatically()}
                  {status.updateAvailable && status.latestTag && (
                    <> <a href={releaseNotesUrl(status.latestTag)} target="_blank" rel="noreferrer" className="underline">{m.settings_release_notes()}</a></>
                  )}
                </p>
              </div>
              <Button size="small"
                type="button"

                disabled={locked}
                onClick={() => void run("apply", () => mutApplyUpdate.runAsHeadlessPromise(workspace, {}))}
              >
                {busy === "apply"
                  ? m.chat_working()
                  : status.updateAvailable
                    ? m.settings_update_now()
                    : m.settings_check_now()}
              </Button>
            </div>
          </>
        ) : (
          <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
            <div>
              <div className="project-default-title text-base font-medium">
                {m.settings_page_orx_can_t_update_this_install()}
              </div>
              <p>
                {MANUAL_UPDATE_HINT[status.channel]?.() ??
                  m.settings_reinstall_for_updates()}
              </p>
            </div>
          </div>
        )}

        {status.channel === "app-bundle" && (
          <InstallCliRow busy={busy} disabled={locked} run={run} />
        )}
        {bugReportsOffered(runtime, status) && <BugReportsRow />}
        {error && <div className="error">{error}</div>}
      </div>
    </>
  )}</>;
}

function BugReportsRow() {
  const workspace = useWorkspace();
  const settings = useQuery(workspace.queries.getBugReportsQuery());
  const save = useMutate(mutSetBugReports);
  const failure: unknown = save.error ?? settings.error;
  const failureText = failure instanceof Error ? failure.message : String(failure);
  const label = m.settings_bug_reports_linear();

  return (
    <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
      <div>
        <div className="project-default-title text-base font-medium">{label}</div>
        <p>{m.settings_bug_reports_linear_description()}</p>
        {failure ? <div className="error">{failureText}</div> : null}
      </div>
      <Switch
        type="button"
        checked={settings.data?.linear ?? false}
        aria-label={label}
        disabled={!settings.data}
        onClick={() => settings.data && save.run(workspace, !settings.data.linear)}
      />
    </div>
  );
}

function TelemetryTab() {
  const workspace = useWorkspace();

  const settingsQuery = useQuery(workspace.queries.getTelemetryQuery());
  const settings = settingsQuery.data ?? null;
  const save = useMutate(mutSetTelemetry);
  const failure: unknown = save.error ?? settingsQuery.error;
  const failureText = failure instanceof Error ? failure.message : String(failure);
  const error = failure ? failureText : null;

  return (
    <>
      <h2>{m.settings_page_usage_analytics()}</h2>
      {!settings ? (
        error ? <div className="error">{error}</div> : <LoadingRow><Spinner /> {m.settings_page_loading()}</LoadingRow>
      ) : (
        <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`}>
          <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
            <div>
              <div className="project-default-title inline-flex items-center gap-1.5 text-base font-medium">
                {m.settings_page_anonymous_usage_analytics()}
                {settings.locked && settings.reason && (
                  <Tooltip
                    content={`${m.settings_page_currently_off()} ${settings.reason}.`}
                    className="text-subtext"
                  >
                    <Info size={16} />
                  </Tooltip>
                )}
              </div>
              <p>{m.settings_page_no_code_prompts_file_contents_or_account_identifiers()}</p>
            </div>
            <Switch
              type="button"
              checked={settings.enabled}
              aria-label={m.settings_page_anonymous_usage_analytics()}
              disabled={settings.locked}
              onClick={() => save.run(workspace, !settings.preferenceEnabled)}
            />
          </div>
          {error && <div className="error">{error}</div>}
        </div>
      )}
    </>
  );
}

function InstallCliRow({
  busy,
  disabled,
  run,
}: {
  busy: "apply" | "cli" | null;
  disabled: boolean;
  run: (which: "cli", action: () => Promise<unknown>) => Promise<void>;
}) {
  const workspace = useWorkspace();

  const [result, setResult] = useState<InstalledCli | null>(null);
  const [needsForce, setNeedsForce] = useState(false);

  const install = (force: boolean) =>
    void run("cli", () =>
      mutInstallCli.runAsHeadlessPromise(workspace, force, {})
        .then((r) => {
          setResult(r);
          setNeedsForce(false);
        })
        .catch((e: unknown) => {
          const message: unknown = typeof e === "object" && e !== null && "message" in e ? e.message : undefined;
          setNeedsForce(!force && String(message ?? e).includes("--force"));
          throw e;
        }),
    );

  return (
    <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
      <div>
        <div className="project-default-title text-base font-medium">
          {m.settings_install_cli_title({ command: ltr("orx") })}
        </div>
        {result ? (
          <p>
            {result.alreadyCurrent
              ? m.settings_cli_already_linked({ link: ltr(result.link) })
              : m.settings_cli_linked({ link: ltr(result.link) })}
            {!result.onPath && m.settings_add_to_path({ directory: ltr(result.dir) })}
          </p>
        ) : (
          <p>
            {m.settings_install_cli_description({ command: ltr("orx") })}
          </p>
        )}
      </div>
      <Button size="small"
        type="button"

        disabled={disabled}
        onClick={() => install(needsForce)}
      >
        {busy === "cli" ? m.chat_working() : needsForce ? m.settings_replace_anyway() : result ? m.settings_relink() : m.settings_install()}
      </Button>
    </div>
  );
}

function GithubSettings({ remote }: { remote: boolean }) {
  const workspace = useWorkspace();
  const {
    getProjectDefaultsQuery,
    githubAccountQuery,
    githubOrganizationsQuery,
  } = workspace.queries;
  const { queryClient } = workspace;

  const settingsQuery = useQuery(getProjectDefaultsQuery());
  const settings = settingsQuery.data ?? null;
  useQuery({ ...githubAccountQuery(), enabled: Boolean(settings?.githubAuthenticated) });
  useQuery({ ...githubOrganizationsQuery(), enabled: Boolean(settings?.githubAuthenticated) });
  const save = useMutate(mutSetGithubForNewProjects);
  const failure: unknown = save.error ?? settingsQuery.error;
  const failureText = failure instanceof Error ? failure.message : String(failure);
  const error = failure ? failureText : null;

  const load = async () => {
    await settingsQuery.refetch({ cancelRefetch: false });
    await Promise.all([
      queryClient.invalidateQueries(githubAccountQuery()),
      queryClient.invalidateQueries(githubOrganizationsQuery()),
    ]);
  };
  const gh = useCommandRun();

  return (
    <>
      <h2>{m.settings_page_git_hub_publishing()}</h2>
      {!settings ? (
        error ? <div className="error">{error}</div> : (
          <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`} role="status" aria-label={m.settings_page_loading()} aria-busy="true">
            <div aria-hidden="true" className="motion-safe:animate-pulse">
              <div className="mb-4 flex justify-start"><div className="h-6 w-48 rounded-full bg-surface" /></div>
              <div className="flex items-center justify-between gap-6">
                <div className="flex-1 space-y-2">
                  <div className="h-5 w-2/3 rounded-xs bg-surface" />
                  <div className="h-4 rounded-xs bg-surface" />
                  <div className="h-4 w-3/4 rounded-xs bg-surface" />
                </div>
                <div className="h-6 w-10 shrink-0 rounded-full bg-surface" />
              </div>
              <div className="mt-6 h-4 w-44 rounded-xs bg-surface" />
              <div className="mt-2 h-8 rounded-xs bg-surface" />
            </div>
          </div>
        )
      ) : (
        <div className={`${SETTINGS_CARD_CLASS_NAME} mt-3`}>
          <div className="mb-4 flex justify-start">
            <Badge variant={settings.githubAuthenticated ? "success" : settings.ghInstalled ? "warning" : "error"}>
              {settings.githubAuthenticated ? m.settings_connected_via_github_cli() : m.settings_not_connected()}
            </Badge>
          </div>
          <div className="flex items-center justify-between gap-6 [&_p]:mt-1 [&_p]:mb-0 [&_p]:text-sm [&_p]:leading-relaxed">
            <div>
              <div className="project-default-title text-base font-medium">{m.settings_page_enable_git_hub_syncing_for_new_projects()}</div>
              <p>
                {m.settings_page_when_enabled_each_new_project_gets_a_private()}
              </p>
            </div>
            <Switch
              type="button"
              checked={settings.githubForNewProjects}
              aria-label={m.settings_page_enable_git_hub_syncing_for_new_projects()}
              disabled={!settings.githubAuthenticated && !settings.githubForNewProjects}
              onClick={() => save.run(workspace, !settings.githubForNewProjects)}
            />
          </div>
          {!settings.githubAuthenticated && (
            <div className="mt-4">
              <GitHubCliHelp ghInstalled={settings.ghInstalled} remote={remote} onCheck={load} onRun={gh.start} />
            </div>
          )}
          <CommandRunTerminal run={gh.run} onComplete={() => void load()} onClose={gh.clear} />
          {error && <div className="error">{error}</div>}
        </div>
      )}
    </>
  );
}

function GitHubCliHelp({
  ghInstalled,
  remote,
  onCheck,
  onRun,
}: {
  ghInstalled: boolean;
  remote: boolean;
  onCheck: () => Promise<void>;
  onRun: (command: string, path: string) => void;
}) {
  const [checking, setChecking] = useState(false);
  const check = () => {
    setChecking(true);
    void onCheck().finally(() => setChecking(false));
  };

  return (
    <>
      <RunnableNote
        note={ghInstalled ? m.settings_run_gh_auth_login() : m.settings_install_gh_then_login()}
        className="git-card-helper m-0 text-sm leading-relaxed text-text"
        disabled={remote || !ghInstalled}
        onRun={onRun}
      />
      <div className="flex flex-wrap gap-2 mt-2.5">
        {!ghInstalled && (
          <ButtonLink variant="primary"
            href="https://cli.github.com/"
            target="_blank"
            rel="noreferrer"
          >
            {m.settings_page_install_git_hub_cli()} <ExternalLink size={12} />
          </ButtonLink>
        )}
        <Button type="button" variant={ghInstalled ? "warning" : "default"} disabled={checking} onClick={check}>
          {checking ? m.common_checking() : m.settings_check_again()}
        </Button>
      </div>
    </>
  );
}

function OverleafCard() {
  const workspace = useWorkspace();
  const settings = useQuery(workspace.queries.getOverleafSettingsQuery());
  const [tokenOpen, setTokenOpen] = useState(false);
  const [sessionOpen, setSessionOpen] = useState(false);

  return (
    <>
      <h2>{m.settings_page_overleaf()}</h2>
      <p className="mt-1 mb-3 text-sm text-text">{m.settings_overleaf_intro()}</p>
      <div className={`${SETTINGS_CARD_CLASS_NAME} space-y-5`}>
        <div>
          <div className="flex items-center justify-between gap-4">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-base font-medium">{m.settings_overleaf_file_sync()}</span>
              <Badge variant={settings.data?.hasToken ? "success" : "default"}>
                {settings.isPending ? m.common_checking() : !settings.data ? m.model_picker_unavailable() : settings.data.hasToken ? m.settings_saved() : m.settings_not_set()}
              </Badge>
            </div>
            {settings.data?.hasToken ? (
              <Button size="small" onClick={() => mutDeleteOverleafToken.run(workspace)}>
                {m.remote_disconnect()}
              </Button>
            ) : (
              <Button size="small" disabled={!settings.data} aria-expanded={tokenOpen} onClick={() => setTokenOpen(!tokenOpen)}>
                {tokenOpen ? m.tour_close() : m.settings_connect()}
              </Button>
            )}
          </div>
          {tokenOpen && !settings.data?.hasToken && (
            <div className="mt-3">
              <p className="mt-0 mb-2 text-sm leading-relaxed text-text">{m.overleaf_token_instructions()}</p>
              <TokenForm
                save={(token) => mutSaveOverleafToken.runAsHeadlessPromise(workspace, token, {})}
                onSaved={() => setTokenOpen(false)}
                placeholder={m.settings_page_overleaf_git_authentication_token()}
                createHref="https://www.overleaf.com/user/settings"
              />
            </div>
          )}
        </div>
        <div>
          <div className="flex items-center justify-between gap-4">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-base font-medium">{m.settings_overleaf_live_sync()}</span>
              <Badge variant={settings.data?.hasSession ? "success" : "default"}>
                {settings.isPending ? m.common_checking() : !settings.data ? m.model_picker_unavailable() : settings.data.hasSession ? m.settings_saved() : m.settings_not_set()}
              </Badge>
            </div>
            {settings.data?.hasSession ? (
              <Button size="small" onClick={() => mutDeleteOverleafSession.run(workspace)}>
                {m.remote_disconnect()}
              </Button>
            ) : (
              <Button size="small" disabled={!settings.data} aria-expanded={sessionOpen} onClick={() => setSessionOpen(!sessionOpen)}>
                {sessionOpen ? m.tour_close() : m.settings_connect()}
              </Button>
            )}
          </div>
          {sessionOpen && !settings.data?.hasSession && (
            <div className="mt-3">
              <p className="mt-0 mb-2 text-sm leading-relaxed text-text">{m.overleaf_session_instructions()}</p>
              <TokenForm
                save={(session) => mutSaveOverleafSession.runAsHeadlessPromise(workspace, session, null, {})}
                onSaved={() => setSessionOpen(false)}
                placeholder={m.overleaf_session_cookie()}
                createHref="https://www.overleaf.com/project"
                createLabel={m.overleaf_open_overleaf()}
              />
            </div>
          )}
        </div>
        {settings.error && <div className="error">{settings.error.message}</div>}
      </div>
    </>
  );
}

export function GitTab({ project }: { project: Project }) {
  const { portalContainer } = useContext(WorkspaceDomContext);

  const workspace = useWorkspace();
  const {
    getProjectGitStatusQuery,
    repoAccessQuery,
    githubAccountQuery,
    githubOrganizationsQuery,
  } = workspace.queries;

  const statusQuery = useQuery(getProjectGitStatusQuery(project.id));
  const status = statusQuery.data ?? null;
  const [saving, setSaving] = useState(false);
  const [actionError, setError] = useState<string | null>(null);
  const error = actionError ?? statusQuery.error?.message ?? null;
  const hasGithubRepository = Boolean(status?.github.owner && status.github.repo);
  const accessQuery = useQuery({
    ...repoAccessQuery(status?.github.owner ?? "", status?.github.repo ?? ""),
    enabled: hasGithubRepository && Boolean(status?.github.authenticated) && !status?.github.enabled,
  });
  const checkingAccess = hasGithubRepository && !accessQuery.data && !accessQuery.error;
  const canResumeRepository = hasGithubRepository && Boolean(accessQuery.data?.canPush);
  const [ownerMenuOpen, setOwnerMenuOpen] = useState(false);
  const accountQuery = useQuery({ ...githubAccountQuery(), enabled: ownerMenuOpen });
  const organizationsQuery = useQuery({ ...githubOrganizationsQuery(), enabled: ownerMenuOpen });
  const githubLogin = accountQuery.data?.login ?? null;
  const owners = [
    ...(githubLogin ? [githubLogin] : []),
    ...(organizationsQuery.data?.organizations ?? []),
  ];

  const syncErrorMessage = (err: unknown) => {
    const message = err instanceof Error ? err.message : String(err);
    if (message.startsWith("GitHub denied repository creation")) {
      return message;
    }
    if (message.toLowerCase().includes("archived")) {
      return m.settings_github_archived_error();
    }
    if (message.includes("(fetch first)") || message.includes("non-fast-forward")) {
      return m.settings_github_fetch_first_error();
    }
    if (message.includes("403") || message.toLowerCase().includes("permission denied")) {
      return m.settings_github_permission_error();
    }
    return message;
  };

  const enableSync = (owner?: string) => {
    setOwnerMenuOpen(false);
    setSaving(true);
    setError(null);
    mutEnableProjectGithub.runWithOptions(workspace, project.id, owner === githubLogin ? undefined : owner, {
      onError: (err) => setError(syncErrorMessage(err)),
      onSettled: () => setSaving(false),
    });
  };

  return (
    <>
      {error && !status ? (
        <div className="error">{error}</div>
      ) : !status ? (
        <div className="mt-4 min-h-22" role="status" aria-label={m.settings_page_loading()} aria-busy="true">
          <div aria-hidden="true" className="motion-safe:animate-pulse">
            <div className="flex items-center gap-4">
              <div className="h-4 w-16 rounded-xs bg-surface" />
              <div className="h-6 w-24 rounded-full bg-surface" />
            </div>
            <div className="mt-3.5 h-8 w-48 rounded-xs bg-surface" />
          </div>
        </div>
      ) : (
        <>
          <div className="mt-4 min-h-22">
            {!status.initialized && <div className="flex flex-wrap gap-2 mt-3.5"><Button variant="primary" onClick={() => mutInitializeProjectGit.runWithOptions(workspace, project.id, { onError: (err) => setError(err instanceof Error ? err.message : String(err)) })}>{m.settings_page_initialize_git()}</Button></div>}
            <div className={KV_CLASS_NAME}>
              <span className="k">{m.settings_page_project()}</span><span className="v">{hasGithubRepository ? <><span>{status.github.owner}/{status.github.repo}</span>{!status.github.enabled && <Badge>{m.settings_page_syncing_off()}</Badge>}</> : <Badge>{m.settings_page_local_only()}</Badge>}</span>
              {status.github.enabled && <><span className="k">{m.settings_page_sync()}</span><span className="v">{status.github.syncStatus}</span></>}
            </div>
            {status.github.authenticated && !status.github.enabled && (
              <div className="flex flex-wrap gap-2 mt-3.5">
                {hasGithubRepository && status.github.url && <ButtonLink href={status.github.url} target="_blank" rel="noreferrer">{m.settings_page_open_on_git_hub()} <ExternalLink size={12} /></ButtonLink>}
                <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
                  <Popover.Root open={ownerMenuOpen} onOpenChange={setOwnerMenuOpen}>
                    <div className="relative">
                      {canResumeRepository ? (
                        <Button variant="primary" disabled={saving || checkingAccess || Boolean(accessQuery.error)} onClick={() => enableSync()}>{saving ? m.repository_enabling() : checkingAccess ? m.common_checking() : m.repository_enable_syncing()}</Button>
                      ) : (
                        <Popover.Trigger render={<Button variant="primary" />} disabled={saving || checkingAccess || Boolean(accessQuery.error)}>{saving ? m.repository_enabling() : checkingAccess ? m.common_checking() : m.repository_enable_syncing()} {!checkingAccess && <ChevronDown size={14} />}</Popover.Trigger>
                      )}
                      <Popover.Portal container={portalContainer}>
                        <Popover.Positioner positionMethod="fixed" side="bottom" align="start" sideOffset={8} collisionPadding={16} className="z-50">
                          <Popover.Popup aria-label={m.settings_github_new_repository_destination()} className="outline-none w-72 max-w-[calc(100vw-2rem)] max-h-64 overflow-y-auto rounded-lg border border-border bg-background p-2 shadow-modal">
                            <div className="px-2 py-1 text-sm font-medium text-subtext">{m.settings_github_enable_under()}</div>
                            {hasGithubRepository && <p className="px-2 py-1 m-0 text-sm text-text">{m.settings_create_private_github_repository()}</p>}
                            {owners.map((owner) => <MenuItem key={owner} onClick={() => enableSync(owner)}>{owner}</MenuItem>)}
                            {!owners.length && (accountQuery.isFetching || organizationsQuery.isFetching) && (
                              <div role="status" aria-label={m.settings_page_loading()} aria-busy="true" className="px-2 py-2">
                                <div aria-hidden="true" className="space-y-3 motion-safe:animate-pulse">
                                  <div className="h-4 w-28 rounded-xs bg-surface" />
                                  <div className="h-4 w-36 rounded-xs bg-surface" />
                                </div>
                              </div>
                            )}
                            {(accountQuery.error || organizationsQuery.error || !githubLogin && !accountQuery.isFetching) && (
                              <div className="px-2 py-1 text-sm text-text">
                                <p className="m-0">{accountQuery.error?.message ?? organizationsQuery.error?.message ?? m.settings_github_account_unavailable()}</p>
                                <Button size="small" className="mt-2" onClick={() => { void accountQuery.refetch(); void organizationsQuery.refetch(); }}>{m.app_retry()}</Button>
                              </div>
                            )}
                          </Popover.Popup>
                        </Popover.Positioner>
                      </Popover.Portal>
                    </div>
                  </Popover.Root>
                </DirectionProvider>
                {accessQuery.error && (
                  <div className="basis-full text-sm text-text">
                    <p className="mt-2 mb-0">{accessQuery.error.message}</p>
                    <Button size="small" className="mt-2" onClick={() => void accessQuery.refetch()}>{m.app_retry()}</Button>
                  </div>
                )}
              </div>
            )}
            {status.github.enabled && (
              <>
                <p className="git-card-helper mt-3.5 mx-0 mb-0 text-sm leading-relaxed text-text">
                  {m.settings_page_disabling_syncing_stops_automatic_pushes_compute_continues_to()}
                </p>
                <div className="flex flex-wrap gap-2 mt-3.5">
                  {status.github.url && <ButtonLink href={status.github.url} target="_blank" rel="noreferrer">{m.settings_page_open_on_git_hub()} <ExternalLink size={12} /></ButtonLink>}
                  <Button disabled={saving} onClick={() => {
                    setSaving(true);
                    mutDisableProjectGithub.runWithOptions(workspace, project.id, {
                      onError: (err) => setError(err instanceof Error ? err.message : String(err)),
                      onSettled: () => setSaving(false),
                    });
                  }}>{saving ? m.repository_updating() : m.repository_disable_syncing()}</Button>
                </div>
              </>
            )}
          </div>
          {error && <div className="error">{syncErrorMessage(error)}</div>}
        </>
      )}
    </>
  );
}

const DATA_DIR_SOURCE_LABEL: Record<DataDirSettings["source"], () => string> = {
  env: m.storage_source_env,
  config: m.storage_source_saved,
  xdg: m.storage_source_xdg,
  default: m.storage_source_default,
};

const MOVE_PHASE_LABELS: Partial<Record<string, () => string>> = {
  preparing: m.storage_preparing,
  copying: m.storage_copying,
  verifying: m.storage_verifying,
  finalizing: m.storage_finalizing,
};
const movePhaseLabel = (phase: string) => MOVE_PHASE_LABELS[phase]?.() ?? phase;

type MoveState =
  | { kind: "idle" }
  | { kind: "moving"; phase: string; copied: number; total: number }
  | { kind: "done"; oldPathLeft?: string | null }
  | { kind: "error"; message: string };

function StorageTab() {
  const { showConfirmDialog } = useWorkspace().dialogs;

  const { getDataDirQuery } = useWorkspace().queries;
  const { listen } = useWorkspace().events;
  const { validateDataDir, moveDataDir } = useWorkspace().api;

  const settingsOptions = getDataDirQuery();
  const settingsQuery = useQuery(settingsOptions);
  const settings = settingsQuery.data ?? null;
  const loadError = settings ? null : settingsQuery.error?.message ?? null;
  const [path, setPath] = useState("");
  const [checking, setChecking] = useState(false);
  const [validation, setValidation] = useState<DataDirValidation | null>(null);
  const [move, setMove] = useState<MoveState>({ kind: "idle" });
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (settings) setPath((current) => current || settings.current);
  }, [settings]);

  useEffect(() => {
    return listen({
      "datadir.move.progress"({ phase, copiedBytes, totalBytes }) {
        setMove((m) => {
          const prevTotal = m.kind === "moving" ? m.total : 0;
          return {
            kind: "moving",
            phase,
            copied: copiedBytes,
            total: totalBytes || prevTotal,
          };
        });
      },
      "datadir.move.done"({ oldPathLeft }) {
        setMove({ kind: "done", oldPathLeft });
        setValidation(null);
        setPath("");
      },
      "datadir.move.error": ({ error }) => setMove({ kind: "error", message: error }),
    });
  }, [listen]);

  const envForced = settings?.source === "env";
  const trimmed = path.trim();
  const unchanged = trimmed === settings?.current;

  async function check() {
    if (checking || !trimmed) return;
    setChecking(true);
    setError(null);
    setValidation(null);
    try {
      setValidation(await validateDataDir(trimmed));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setChecking(false);
    }
  }

  function startMove(e: React.SubmitEvent) {
    e.preventDefault();
    if (move.kind === "moving" || !trimmed || unchanged) return;
    setError(null);
    showConfirmDialog({
      title: m.storage_move_here(),
      description: m.storage_move_confirm({ path: ltr(trimmed) }),
      confirmLabel: m.storage_move_here(),
      onCancel: "close",
      onConfirm: async () => {
        setMove({ kind: "moving", phase: "preparing", copied: 0, total: validation && "treeBytes" in validation ? validation.treeBytes : 0 });
        try {
          await moveDataDir(trimmed);
        } catch (err) {
          setMove({ kind: "idle" });
          throw err;
        }
      },
    });
  }

  return (
    <>
      <h2>{m.settings_page_storage()}</h2>
      <p className="settings-sub mt-0 mx-0 mb-4.5 text-sm leading-relaxed text-subtext">
        {m.settings_storage_description()}
      </p>
      {loadError ? (
        <div className={SETTINGS_CARD_CLASS_NAME}>
          <div className="error">{loadError}</div>
        </div>
      ) : !settings ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading()}
        </LoadingRow>
      ) : (
        <div className={SETTINGS_CARD_CLASS_NAME}>
          <div className="settings-card-head mb-3">
            <h3>{m.settings_page_data_directory()}</h3>
          </div>
          <div className={KV_CLASS_NAME}>
            <span className="k">{m.settings_page_current()}</span>
            <span className="v">{settings.current}</span>
            <span className="k">{m.settings_page_source()}</span>
            <span className="v">{DATA_DIR_SOURCE_LABEL[settings.source]()}</span>
          </div>

          {!envForced && (
            <form className={FORM_CLASS_NAME} onSubmit={startMove}>
              <label>
                {m.settings_page_new_location()}
                <input
                  className="text-sm"
                  type="text"
                  value={path}
                  onChange={(e) => {
                    setPath(e.target.value);
                    setValidation(null);
                  }}
                  placeholder="/absolute/path/to/openresearch"
                  autoComplete="off"
                  spellCheck={false}
                  disabled={move.kind === "moving"}
                />
              </label>

              {validation && "treeBytes" in validation && validation.ok && (
                <p className={SETTINGS_NOTE_CLASS_NAME}>
                  {m.settings_page_ready_to_move()} {fmtBytes(validation.treeBytes)}
                  {validation.freeBytes != null && ` — ${m.storage_free_at_target({ size: ltr(fmtBytes(validation.freeBytes)) })}`}
                  {validation.sameFilesystem ? m.storage_same_disk() : ""}.
                </p>
              )}
              {validation && ! validation.ok && "error" in validation && (
                <div className="error">{validation.error}</div>
              )}
              {error && <div className="error">{error}</div>}

              {move.kind === "moving" && (
                <ProgressBar
                  value={move.copied}
                  max={move.total}
                  label={movePhaseLabel(move.phase)}
                  caption={
                    move.total > 0 ? (
                      <span className="text-sm">
                        {fmtBytes(move.copied)} / {fmtBytes(move.total)}
                      </span>
                    ) : undefined
                  }
                />
              )}
              {move.kind === "done" && (
                <p className={SETTINGS_NOTE_CLASS_NAME}>
                  {m.settings_page_moved_orx_is_now_using_the_new_location()}
                  {move.oldPathLeft && (
                    <>
                      {" "}
                      {m.settings_old_copy_left({ path: ltr(move.oldPathLeft) })}
                    </>
                  )}
                </p>
              )}
              {move.kind === "error" && <div className="error">{m.settings_page_move_failed()} {move.message}</div>}

              <div className="actions">
                <Button
                  type="button"

                  onClick={() => void check()}
                  disabled={checking || !trimmed || unchanged || move.kind === "moving"}
                >
                  {checking ? m.common_checking() : m.settings_check()}
                </Button>
                <Button variant="primary"
                  type="submit"

                  disabled={!trimmed || unchanged || move.kind === "moving"}
                >
                  {move.kind === "moving" ? m.storage_moving() : m.storage_move_here()}
                </Button>
              </div>
            </form>
          )}
        </div>
      )}
    </>
  );
}


function runtimeLabel(inst: Run): string {
  if (runActive(inst.status)) return fmtDuration(Date.now() - inst.createdAt);
  if (inst.endedAt) return fmtDuration(inst.endedAt - inst.createdAt);
  return "—";
}

function InstancesTable({ instances, emptyLabel }: { instances: Run[]; emptyLabel: string }) {
  if (instances.length === 0) {
    return <p className="instances-empty m-0 rounded-lg border border-border bg-background py-3.5 px-4 text-base text-subtext">{emptyLabel}</p>;
  }
  return (
    <div className="instances-table-wrap overflow-x-auto">
      <table className="runs-table w-full border-collapse bg-background text-base [&_th]:text-start [&_th]:text-text [&_th]:text-sm [&_th]:font-medium [&_th]:py-2 [&_th]:px-3 [&_th]:border-b [&_th]:border-b-border [&_th]:sticky [&_th]:top-0 [&_th]:bg-background [&_th]:z-1 [&_td]:py-2 [&_td]:px-3 [&_td]:border-b [&_td]:border-b-divider-faint [&_td]:whitespace-nowrap [&_tr:last-child_td]:border-b-0 [&_tr.clickable]:cursor-pointer [&_tr.clickable:hover_td]:bg-surface">
        <thead>
          <tr>
            <th>{m.settings_page_backend()}</th>
            <th>{m.settings_page_status()}</th>
            <th>{m.settings_page_started()}</th>
            <th>{m.settings_page_runtime()}</th>
          </tr>
        </thead>
        <tbody>
          {instances.map((inst) => {
            const url = typeof inst.backend?.url === "string" ? inst.backend.url : undefined;
            return (
              <tr key={inst.id}>
                <td>
                  <span className="backend-cell inline-flex items-center gap-0.5">
                    <BackendBadge backend={inst.backend} />
                    {url && (
                      <Tooltip interactive content={m.settings_page_open_job_page()}>
                        <IconButtonLink size="small"
                          href={url}
                          target="_blank"
                          rel="noreferrer"
                          aria-label={m.settings_page_open_job_page()}
                          onClick={(e) => e.stopPropagation()}
                        >
                          <ExternalLink size={12} />
                        </IconButtonLink>
                      </Tooltip>
                    )}
                  </span>
                </td>
                <td>
                  <StatusBadge {...runDisplay(inst)} className="flex" />
                </td>
                <td>{timeAgo(inst.createdAt)}</td>
                <td>{runtimeLabel(inst)}</td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function ComputeActivity({ projectId, onViewHistory }: { projectId?: string; onViewHistory: () => void }) {
  const { listRunsQuery } = useWorkspace().queries;

  const query = useQuery({ ...listRunsQuery(projectId ?? ""), enabled: Boolean(projectId), subscribed: Boolean(projectId) });
  const instances = projectId ? query.data ?? (query.error ? [] : null) : [];
  const error = query.error?.message;
  const refreshing = query.isFetching;

  const [, setTick] = useState(0);
  useEffect(() => {
    const t = setInterval(() => setTick((n) => n + 1), 30_000);
    return () => clearInterval(t);
  }, []);

  const load = () => { if (projectId) void query.refetch(); };

  const byRecent = (a: Run, b: Run) => b.createdAt - a.createdAt;
  const running = instances?.filter((i) => runActive(i.status)).sort(byRecent);
  const past = instances?.filter((i) => !runActive(i.status)).sort(byRecent);

  return (
    <section className="compute-activity [&_.count-badge]:inline-flex [&_.count-badge]:items-center [&_.count-badge]:justify-center [&_.count-badge]:min-w-4.5 [&_.count-badge]:h-4.5 [&_.count-badge]:py-0 [&_.count-badge]:px-1 [&_.count-badge]:rounded-md [&_.count-badge]:bg-surface [&_.count-badge]:border [&_.count-badge]:border-border [&_.count-badge]:text-xs [&_.count-badge]:font-medium [&_.count-badge]:text-text mt-5.5 mx-0 mb-8">
      <div className="compute-activity-head flex flex-wrap items-start justify-between gap-x-5 gap-y-2 mb-3.5 [&_h2]:flex [&_h2]:items-center [&_h2]:gap-2 [&_h2]:m-0 [&_h2]:text-lg [@media((max-width:_640px))]:items-stretch [@media((max-width:_640px))]:flex-col">
        <div>
          <h2>
            {m.settings_page_running_instances()}
            {running && running.length > 0 && <span className="count-badge">{running.length}</span>}
          </h2>
        </div>
        <div className="compute-activity-actions flex gap-2 flex-none [@media((max-width:_640px))]:justify-start">
          <Button size="small" onClick={load} disabled={refreshing}>
            <RefreshCw size={12} className={refreshing ? "animate-[spin_0.9s_linear_infinite]" : ""} /> {m.settings_page_refresh()}
          </Button>
          <Button size="small" onClick={onViewHistory}>
            {past?.length ? m.instances_view_history_count({ count: fmtNumber(past.length) }) : m.instances_view_history()}
          </Button>
        </div>
      </div>
      {error && <div className="error">{error}</div>}
      {!running || !past ? (
        <LoadingRow>
          <Spinner /> {m.settings_page_loading()}
        </LoadingRow>
      ) : <InstancesTable instances={running} emptyLabel={projectId ? m.instances_nothing_running() : m.instances_select_project_runs()} />}
    </section>
  );
}

function InstanceHistory({ projectId, onBack }: { projectId?: string; onBack: () => void }) {
  const { listRunsQuery } = useWorkspace().queries;

  const query = useQuery({ ...listRunsQuery(projectId ?? ""), enabled: Boolean(projectId), subscribed: Boolean(projectId) });
  const instances = projectId ? query.data ?? (query.error ? [] : null) : [];
  const error = query.error?.message;
  const refreshing = query.isFetching;
  const [, setTick] = useState(0);

  useEffect(() => {
    const timer = setInterval(() => setTick((tick) => tick + 1), 30_000);
    return () => clearInterval(timer);
  }, []);

  const load = () => { if (projectId) void query.refetch(); };

  return (
    <>
      <button type="button" className="settings-back inline-flex items-center gap-1.5 mt-0 mx-0 mb-4.5 text-subtext text-sm font-medium [&:hover]:text-text" onClick={onBack}>
        <ArrowLeft size={14} /> {m.settings_page_back_to_compute()}
      </button>
      <div className="settings-head-row flex items-center justify-between gap-2.5 [&_h2]:m-0">
        <h2>{m.settings_page_instance_history()}</h2>
        <Button size="small" onClick={load} disabled={refreshing}>
          <RefreshCw size={12} className={refreshing ? "animate-[spin_0.9s_linear_infinite]" : ""} /> {m.settings_page_refresh()}
        </Button>
      </div>
      {error && <div className="error">{error}</div>}
      {!instances ? (
        <LoadingRow><Spinner /> {m.settings_page_loading()}</LoadingRow>
      ) : (
        <InstancesTable instances={[...instances].sort((a, b) => b.createdAt - a.createdAt)} emptyLabel={projectId ? m.instances_none_yet() : m.instances_select_project_history()} />
      )}
    </>
  );
}

type SettingsTabItem = {
  id: Tab;
  label: () => string;
  activeTabs: Tab[];
  scope: "app" | "machine";
};

const SETTINGS_TABS: SettingsTabItem[] = [
  { id: "general", label: m.settings_page_general, activeTabs: ["general", "settings", "storage"], scope: "app" },
  { id: "appearance", label: m.settings_appearance_heading, activeTabs: ["appearance"], scope: "app" },
  { id: "agents", label: m.settings_page_harnesses, activeTabs: ["agents"], scope: "machine" },
  { id: "compute", label: m.settings_page_compute, activeTabs: ["compute", "openresearch", "instances"], scope: "machine" },
  { id: "integrations", label: m.settings_page_integrations, activeTabs: ["integrations"], scope: "machine" },
  { id: "environment", label: m.settings_page_environment, activeTabs: ["environment"], scope: "machine" },
];

export function SettingsHeader({ active, onSelect, onPreload, leading }: { active: Tab; onSelect: (tab: Tab) => void; onPreload?: (tab: Tab) => void; leading: ReactNode }) {
  return (
    <header className="mx-auto flex w-full max-w-readable shrink-0 flex-col gap-2 px-8 pt-8">
      <div className="flex items-center gap-2">
        {leading}
        <h1 tabIndex={-1} className="m-0 text-3xl font-semibold text-text">{m.settings_page_settings()}</h1>
      </div>
      <div
        role="tablist"
        aria-label={m.settings_page_settings()}
        className="flex items-center gap-1 overflow-x-auto border-b border-border py-1 [scrollbar-width:none]"
        onKeyDown={navigateKeyboardRow}
      >
        {SETTINGS_TABS.map((item, index) => {
          const selected = item.activeTabs.includes(active);
          const startsMachineGroup = index > 0 && item.scope === "machine" && SETTINGS_TABS[index - 1].scope === "app";
          return (
            <div key={item.id} className="contents">
              {startsMachineGroup && <span aria-hidden="true" className="mx-1 h-4 w-px shrink-0 bg-border-variant" />}
              <button
                type="button"
                role="tab"
                aria-selected={selected}
                tabIndex={selected ? 0 : -1}
                data-keyboard-horizontal-item
                className={cn("relative inline-flex h-9 shrink-0 items-center whitespace-nowrap rounded-md px-3 text-sm hover:text-text focus-visible:outline-2 focus-visible:outline-focus focus-visible:-outline-offset-2", selected ? "font-medium text-text after:absolute after:inset-x-3 after:-bottom-1.25 after:h-0.5 after:bg-text" : "text-subtext")}
                onMouseEnter={() => onPreload?.(item.id)}
                onFocus={() => onPreload?.(item.id)}
                onClick={() => onSelect(item.id)}
              >
                {item.label()}
              </button>
            </div>
          );
        })}
      </div>
    </header>
  );
}

function DefaultedInput({ label, value, placeholder, onCommit }: { label: string; value: string; placeholder: string; onCommit: (value: string) => void }) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  const commit = () => {
    if (draft.trim() !== value) onCommit(draft.trim());
  };
  return (
    <label className="flex flex-col gap-1 text-sm text-subtext">
      {label}
      <Input
        value={draft}
        placeholder={placeholder}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={commit}
        onKeyDown={(event) => { if (event.key === "Enter") commit(); }}
        autoComplete="off"
        spellCheck={false}
      />
    </label>
  );
}

const SLURM_FIELDS = [
  { key: "account", label: m.settings_page_account },
  { key: "partition", label: m.settings_page_partition },
  { key: "qos", label: m.settings_slurm_qos },
] as const;

function ProjectClusterDefaults({ compute, settings, save }: { compute: ComputeSettings; settings: ProjectSettings; save: (edit: ProjectSettingsEdit) => void }) {
  const { getSlurmSettingsQuery, getK8sSettingsQuery } = useWorkspace().queries;
  const own = settings.slurm ?? {};
  const { backend } = (compute.projectDefault ?? machineDefault(compute));
  const showSlurm = backend === "slurm" || Object.keys(own).length > 0;
  const showK8s = backend === "k8s" || settings.k8sNamespace !== undefined;
  const slurm = useQuery({ ...getSlurmSettingsQuery(), enabled: showSlurm });
  const k8s = useQuery({ ...getK8sSettingsQuery(), enabled: showK8s });

  const machineSlurm = SLURM_FIELDS.flatMap(({ key, label }) => slurm.data?.[key] ? [`${label()} ${slurm.data[key]}`] : []);
  return (
    <>
      {showSlurm && slurm.data && (
        <ProjectSettingRow
          title={TARGET_LABELS.slurm()}
          own={Object.keys(own).length > 0}
          defaultValue={machineSlurm.length > 0 ? new Intl.ListFormat(getLocale(), { type: "unit" }).format(machineSlurm) : m.settings_page_cluster_default()}
          onReset={() => save({ slurm: {} })}
        >
          <div className="flex w-72 max-w-full flex-col gap-2">
            {SLURM_FIELDS.map(({ key, label }) => (
              <DefaultedInput
                key={key}
                label={label()}
                value={own[key] ?? ""}
                placeholder={slurm.data[key] ?? m.settings_page_cluster_default()}
                onCommit={(value) => save({ slurm: { ...own, [key]: value || undefined } })}
              />
            ))}
          </div>
        </ProjectSettingRow>
      )}
      {showK8s && k8s.data && (
        <ProjectSettingRow
          title={TARGET_LABELS.k8s()}
          own={settings.k8sNamespace !== undefined}
          defaultValue={k8s.data.namespace}
          onReset={() => save({ k8sNamespace: null })}
        >
          <div className="w-72 max-w-full">
            <DefaultedInput
              label={m.settings_page_namespace()}
              value={settings.k8sNamespace ?? ""}
              placeholder={k8s.data.namespace}
              onCommit={(value) => save({ k8sNamespace: value || null })}
            />
          </div>
        </ProjectSettingRow>
      )}
    </>
  );
}

function ProjectDefaults({ project, onOpenAgents }: { project: Project; onOpenAgents: () => void }) {
  const workspace = useWorkspace();
  const { getComputeSettingsQuery, getProjectSettingsQuery, getUiStateQuery, getHarnessesQuery } = workspace.queries;

  const compute = useQuery(getComputeSettingsQuery(project.id));
  const settings = useQuery(getProjectSettingsQuery(project.id));
  const { data: uiState } = useQuery(getUiStateQuery());
  const { data: harnesses = [] } = useQuery(getHarnessesQuery());
  const lit = useProjectLitSources(project.id);
  const failed = compute.error ?? settings.error ?? lit.error;
  if (!compute.data || !settings.data || !lit.sources) {
    return failed
      ? <div className="error">{failed.message}</div>
      : <LoadingRow><Spinner /> {m.settings_page_loading()}</LoadingRow>;
  }

  const agent = settings.data.agent ?? null;
  const shownAgent = agent ?? uiState?.preferredAgent ?? null;
  const agentHarness = selectionHarness(harnesses, shownAgent);
  const reasoning = reasoningFor(agentHarness, shownAgent?.model);
  const machineSources = LIT_SOURCES.filter((source) => !lit.sources.machineOff.includes(source)).map((source) => LIT_SOURCE_NAME[source]);
  const save = (edit: ProjectSettingsEdit) =>
    mutUpdateProjectSettings.runAsHeadlessPromise(workspace, project.id, edit, {}).catch(showSaveError);
  return (
    <>
      <ProjectComputeDefault settings={compute.data} project={project} title={m.workspace_default_compute()} />
      <ProjectClusterDefaults compute={compute.data} settings={settings.data} save={(edit) => void save(edit)} />
      <ProjectSettingRow
        title={m.project_settings_agent_title()}
        own={agent !== null}
        defaultValue={m.project_settings_agent_last_used()}
        onReset={() => void save({ agent: null })}
      >
        <ModelPicker
          value={shownAgent}
          onSelect={(selection) => void save({ agent: selection })}
          onOpenSettings={onOpenAgents}
          reasoningChoices={agentHarness?.agentReady ? reasoning.choices : []}
          defaultReasoningId={reasoning.defaultId}
          onSelectReasoning={(id) => { if (shownAgent) void save({ agent: { ...shownAgent, reasoningLevel: id } }); }}
        />
      </ProjectSettingRow>
      <ProjectSettingRow
        title={m.project_settings_lit_title()}
        own={lit.sources.own}
        defaultValue={machineSources.length > 0 ? new Intl.ListFormat(getLocale(), { type: "conjunction" }).format(machineSources) : m.project_settings_lit_none()}
        onReset={() => void save({ disabledLitSources: null })}
      >
        <div className="w-56 rounded-lg border border-border p-1">
          <LitSourcesList
            disabled={lit.sources.disabled}
            onToggle={(source) => {
              const next = lit.sources.disabled.includes(source) ? lit.sources.disabled.filter((off) => off !== source) : [...lit.sources.disabled, source];
              const followsDefault = next.length === lit.sources.machineOff.length && next.every((off) => lit.sources.machineOff.includes(off));
              void save({ disabledLitSources: followsDefault ? null : next });
            }}
          />
        </div>
      </ProjectSettingRow>
    </>
  );
}

function ProjectSettings({ project, onRemoved, onOpenAgents }: { project: Project; onRemoved: () => void; onOpenAgents: () => void }) {
  const workspace = useWorkspace();
  const revealLabel = useFileManagerLabel();
  const nameId = useId();
  const deleteRef = useRef<HTMLButtonElement>(null);

  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const name = draft ?? project.name;
  const trimmed = name.trim();
  const changed = trimmed !== "" && trimmed !== project.name;

  const rename = () => {
    if (!changed || saving) return;
    setSaving(true);
    setError(null);
    mutUpdateProject.runWithOptions(workspace, project.id, { name: trimmed }, {
      onSuccessUi: () => setDraft(null),
      onError: (err) => setError(err instanceof Error ? err.message : String(err)),
      onSettled: () => setSaving(false),
    });
  };
  const setIcon = (icon: ProjectIcon | null) => {
    setError(null);
    mutUpdateProject.runWithOptions(workspace, project.id, { icon }, {
      onError: (err) => setError(err instanceof Error ? err.message : String(err)),
    });
  };
  const reveal = () => {
    void workspace.api.revealFileInManager(project.id, ".").catch((err: unknown) => showAlert(err instanceof Error ? err.message : String(err), "error"));
  };

  return (
    <>
      <h1 tabIndex={-1}>{m.sidebar_project_settings()}</h1>
      <div className="settings-stack mt-4.5">
        <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
          <div className={SETTINGS_CARD_CLASS_NAME}>
            <form className={`${PROJECT_DEFAULT_ROW_CLASS_NAME} flex-wrap gap-y-2`} onSubmit={(event) => { event.preventDefault(); rename(); }}>
              <label htmlFor={nameId} className="project-default-title text-base font-medium">{m.new_project_form_project_name()}</label>
              <div className="flex min-w-0 flex-1 items-center justify-end gap-2">
                <ProjectIconButton project={project} name={name} onChange={setIcon} disabled={saving} />
                <Input id={nameId} value={name} disabled={saving} onChange={(event) => setDraft(event.target.value)} className="w-72 min-w-0" />
                <Button type="submit" disabled={!changed || saving}>{saving && <Spinner />}{m.common_save()}</Button>
              </div>
            </form>
            {error && <p role="alert" className="mt-2 mb-0 text-sm text-accent-red">{error}</p>}
            <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
              <div className="min-w-0">
                <div className="project-default-title text-base font-medium">{m.sidebar_source_folder()}</div>
                <p dir="auto" className="break-all">{project.repoPath}</p>
              </div>
              <Button type="button" className="shrink-0" onClick={reveal}>{revealLabel}</Button>
            </div>
          </div>
        </section>
        <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
          <h2>{m.project_settings_defaults_heading()}</h2>
          <p className="mt-0 mb-3 text-base leading-relaxed text-text">{m.project_settings_defaults_note()}</p>
          <div className={SETTINGS_CARD_CLASS_NAME}><ProjectDefaults project={project} onOpenAgents={onOpenAgents} /></div>
        </section>
        <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
          <h2>{m.settings_page_git_hub_publishing()}</h2>
          <div className={cn(SETTINGS_CARD_CLASS_NAME, "mt-3 [&>:first-child]:mt-0")}><GitTab project={project} /></div>
        </section>
        <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
          <div className={SETTINGS_CARD_CLASS_NAME}>
            <div className={PROJECT_DEFAULT_ROW_CLASS_NAME}>
              <div className="project-default-title text-base font-medium">{m.projects_home_delete_project_action()}</div>
              <Button type="button" variant="danger" ref={deleteRef} className="shrink-0" onClick={() => confirmDeleteProject(workspace, project, deleteRef, onRemoved)}>
                {m.projects_home_delete_project_action()}
              </Button>
            </div>
          </div>
        </section>
      </div>
    </>
  );
}

function ScopedSettingsWorkspace({ workspace: target, children }: { workspace: Workspace; children: ReactNode }) {
  const activeWorkspace = useWorkspace();
  const activeRuntime = useRuntime();
  const same = target === activeWorkspace;
  const targetRuntimeQuery = useQuery({ ...target.queries.getRuntimeQuery(), enabled: !same });
  const [dialogs] = useState(() => createDialogs());
  const scoped = useMemo(() => (same ? activeWorkspace : { ...target, dialogs }), [same, activeWorkspace, target, dialogs]);
  useEffect(() => {
    if (same) return undefined;
    const guard = target.compactionSettings;
    activeWorkspace.compactionSettingsGuards.add(guard);
    return () => { activeWorkspace.compactionSettingsGuards.delete(guard); };
  }, [same, activeWorkspace, target]);
  if (same) return <>{children}</>;
  const targetRuntime = targetRuntimeQuery.data ?? activeRuntime;
  const { DialogManager } = dialogs;
  return (
    <WorkspaceContext value={scoped}>
      <RuntimeContext value={targetRuntime}>
        {children}
        <DialogManager />
      </RuntimeContext>
    </WorkspaceContext>
  );
}

type SettingsScope = "agents" | "compute" | "integrations" | "environment";

const MACHINE_SLOT = "\u0000";
const PROJECTS_SLOT = "\u0001";

function SettingsScopeBanner({ scope, projects }: {
  scope: SettingsScope;
  projects?: { value: string | null; choices: Project[]; onChange: (id: string | null) => void };
}) {
  const machines = useMachines();
  const { dialogs } = useWorkspace();
  const { portalContainer } = useContext(WorkspaceDomContext);
  if (machines.oneMachine && scope !== "environment") return null;

  const options = [
    { key: "local", host: null, workspace: machines.owner, session: null, connected: true },
    ...machines.savedHosts.map((saved) => {
      const session = machines.sessions.find((entry) => entry.host === saved.host) ?? null;
      const machine = machines.machines.find((entry) => entry.id === session?.id) ?? null;
      return {
        key: saved.host,
        host: saved.host,
        workspace: machine?.workspace ?? null,
        session,
        connected: session !== null && usable(session.status),
      };
    }),
  ];
  const selected = options.find((option) => option.host === machines.settingsMachine) ?? options[0];
  const mark = (option: typeof selected) => {
    const fallback = option.host === null
      ? <machines.LocalIcon size={14} className="shrink-0 text-subtext" aria-hidden="true" />
      : <Server size={14} className="shrink-0 text-subtext" aria-hidden="true" />;
    return option.workspace
      ? <MachineIcon workspace={option.workspace} host={machines.machineName(option.key)} size="xs" fallback={fallback} />
      : fallback;
  };
  const menuPopup = cn(MENU_POPUP, "max-h-(--available-height) w-64 max-w-(--available-width)");
  const menuItem = <MenuItem size="compact" className="min-h-8 justify-start gap-2 text-sm data-highlighted:bg-surface" />;
  const chip = "max-w-72 gap-1.5 font-medium";

  const machinePicker = (
    <Menu.Root modal={false}>
      <Menu.Trigger
        render={<Button size="small" className={chip} aria-label={m.settings_machine_choose({ machine: autoDir(machines.machineName(selected.key)) })} />}
      >
        {mark(selected)}
        <span dir="auto" className="min-w-0 truncate">{machines.machineName(selected.key)}</span>
        {!selected.connected && <span className="shrink-0 text-xs font-normal text-muted">{machineStatus(selected.session).label}</span>}
        <ChevronDown size={12} className="shrink-0 text-subtext" aria-hidden="true" />
      </Menu.Trigger>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-50" side="bottom" align="start" sideOffset={6} collisionPadding={16}>
          <Menu.Popup className={menuPopup}>
            {options.map((option) => (
              <Menu.Item key={option.key} nativeButton render={menuItem} onClick={() => { void machines.setSettingsMachine(option.host); }}>
                {mark(option)}
                <span dir="auto" className="min-w-0 flex-1 truncate">{machines.machineName(option.key)}</span>
                {!option.connected && <span className="shrink-0 text-xs text-muted">{machineStatus(option.session).label}</span>}
                {option === selected && <Check size={14} className="shrink-0 text-subtext" aria-hidden="true" />}
              </Menu.Item>
            ))}
            <Menu.Separator className={MENU_SEPARATOR} />
            <Menu.Item
              nativeButton
              render={menuItem}
              onClick={() => showRemoteHostDialog(dialogs, { onConnected: (session) => { void machines.setSettingsMachine(session.host); } })}
            >
              <Plus size={14} className="shrink-0 text-subtext" aria-hidden="true" />
              <span className="min-w-0 flex-1 truncate">{m.settings_connect_more()}</span>
            </Menu.Item>
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );

  const chosenProject = projects?.choices.find((project) => project.id === projects.value) ?? null;
  const projectsLabel = chosenProject ? chosenProject.name : m.settings_compute_all_projects();
  const projectPicker = !projects ? (
    <Button size="small" className={chip} disabled>{projectsLabel}<ChevronDown size={12} className="shrink-0 text-subtext" aria-hidden="true" /></Button>
  ) : (
    <Menu.Root modal={false}>
      <Menu.Trigger render={<Button size="small" className={chip} aria-label={m.settings_env_choose_projects({ projects: autoDir(projectsLabel) })} />}>
        {chosenProject && <ProjectIconTile project={chosenProject} />}
        <span dir="auto" className="min-w-0 truncate">{projectsLabel}</span>
        <ChevronDown size={12} className="shrink-0 text-subtext" aria-hidden="true" />
      </Menu.Trigger>
      <Menu.Portal container={portalContainer}>
        <Menu.Positioner className="z-50" side="bottom" align="start" sideOffset={6} collisionPadding={16}>
          <Menu.Popup className={menuPopup}>
            <Menu.Item nativeButton render={menuItem} onClick={() => projects.onChange(null)}>
              <span className="min-w-0 flex-1 truncate">{m.settings_compute_all_projects()}</span>
              {!chosenProject && <Check size={14} className="shrink-0 text-subtext" aria-hidden="true" />}
            </Menu.Item>
            {projects.choices.length > 0 && <Menu.Separator className={MENU_SEPARATOR} />}
            {projects.choices.map((project) => (
              <Menu.Item key={project.id} nativeButton render={menuItem} onClick={() => projects.onChange(project.id)}>
                <ProjectIconTile project={project} />
                <span dir="auto" className="min-w-0 flex-1 truncate">{project.name}</span>
                {project === chosenProject && <Check size={14} className="shrink-0 text-subtext" aria-hidden="true" />}
              </Menu.Item>
            ))}
          </Menu.Popup>
        </Menu.Positioner>
      </Menu.Portal>
    </Menu.Root>
  );

  const sentence = machines.oneMachine
    ? m.settings_scope_environment_projects({ projects: PROJECTS_SLOT })
    : scope === "environment"
      ? m.settings_scope_environment({ machine: MACHINE_SLOT, projects: PROJECTS_SLOT })
      : scope === "agents"
        ? m.settings_scope_agents({ machine: MACHINE_SLOT })
        : scope === "compute"
          ? m.settings_scope_compute({ machine: MACHINE_SLOT })
          : m.settings_scope_integrations({ machine: MACHINE_SLOT });
  const parts: ReactNode[] = [];
  let text = "";
  for (const char of sentence) {
    const slot = char === MACHINE_SLOT ? machinePicker : char === PROJECTS_SLOT ? projectPicker : null;
    if (slot === null) {
      text += char;
      continue;
    }
    parts.push(text, slot);
    text = "";
  }
  parts.push(text);

  return (
    <div className="mb-6 flex flex-wrap items-center gap-x-2 gap-y-1 rounded-lg border border-border bg-surface px-4 py-2.5 text-base text-text">
      {parts.map((part, index) => <Fragment key={index}>{part}</Fragment>)}
    </div>
  );
}

function DisconnectedMachineSettings({ host }: { host: string }) {
  const machines = useMachines();
  const workspace = useWorkspace();
  const session = machines.sessions.find((entry) => entry.host === host) ?? null;
  const [connecting, setConnecting] = useState(false);
  const status = machineStatus(session, connecting);

  const handleConnect = async () => {
    if (connecting) return;
    if (status.action) {
      showRemoteHostDialog(workspace.dialogs, { shown: session });
      return;
    }
    setConnecting(true);
    try {
      const shown = await machines.connectBackground(host);
      if (machineStatus(shown).action) showRemoteHostDialog(workspace.dialogs, { shown });
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    } finally {
      setConnecting(false);
    }
  };

  return (
    <div className={SETTINGS_CARD_CLASS_NAME}>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 items-center gap-3">
          <span className="grid size-9 shrink-0 place-items-center rounded-md border border-border bg-surface text-subtext">
            <Server size={16} aria-hidden="true" />
          </span>
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              <span dir="auto" className="truncate text-base font-medium text-text">{machines.machineName(host)}</span>
              <MachineStatus status={status} className="font-medium" />
            </div>
            <p className="mt-0.5 mb-0 text-sm text-subtext">
              {m.settings_machine_connect_description({ host: autoDir(machines.machineName(host)) })}
            </p>
          </div>
        </div>
        <Button type="button" variant="primary" disabled={connecting} onClick={() => void handleConnect()}>
          {connecting ? <Spinner /> : !status.action && <Plug size={14} aria-hidden="true" />}
          {status.action ?? m.settings_connect()}
        </Button>
      </div>
    </div>
  );
}

export function SettingsView({
  tab,
  project,
  onSelectTab,
  onProjectRemoved,
  remote = false,
}: {
  tab: Tab;
  project: Project | null;
  onSelectTab: (tab: Tab) => void;
  onProjectRemoved: () => void;
  remote?: boolean;
}) {
  const machines = useMachines();
  const activeWorkspace = useWorkspace();
  const showsGeneral = tab === "general" || tab === "settings" || tab === "storage";
  const showsAppearance = tab === "appearance";
  const isFunctional = tab === "agents" || tab === "compute" || tab === "openresearch" || tab === "instances" || tab === "integrations" || tab === "environment";
  const sectionRef = useRef<HTMLElement>(null);
  const [envProjectId, setEnvProjectId] = useState<string | null>(null);
  useLayoutEffect(() => {
    const section = sectionRef.current;
    const stack = section?.parentElement;
    if (!section || !stack) return undefined;
    const reveal = () => section.scrollIntoView({ block: "start" });
    const observer = new ResizeObserver(reveal);
    observer.observe(stack);
    reveal();
    const stop = () => observer.disconnect();
    const events = ["wheel", "touchstart", "pointerdown", "keydown"];
    for (const event of events) window.addEventListener(event, stop, { passive: true });
    return () => {
      stop();
      for (const event of events) window.removeEventListener(event, stop);
    };
  }, [tab, project?.id]);

  const ownerIsRemote = machines.oneMachine && remote;

  const targetHost = !machines.oneMachine ? machines.settingsMachine : null;
  const targetSession = targetHost ? machines.sessions.find((entry) => entry.host === targetHost) ?? null : null;
  const targetMachine = targetHost
    ? machines.machines.find((entry) => entry.id === targetSession?.id) ?? null
    : machines.machines.find((entry) => entry.id === "local") ?? null;
  const targetConnected = targetHost === null || Boolean(targetSession && targetMachine && usable(targetSession.status));
  const targetWorkspace = targetHost === null
    ? (!machines.oneMachine ? machines.owner : activeWorkspace)
    : targetMachine?.workspace ?? null;
  const targetRemote = targetHost !== null || ownerIsRemote;
  const targetProject = targetWorkspace === activeWorkspace ? project : null;

  const projectsWorkspace = (targetConnected ? targetWorkspace : null) ?? activeWorkspace;
  const listedProjects = useQuery(
    { ...projectsWorkspace.queries.listProjectsQuery(), enabled: tab === "environment" && targetConnected && targetWorkspace !== null },
    projectsWorkspace.queryClient,
  ).data;
  const envProjects = targetConnected && listedProjects
    ? listedProjects.filter((entry) => !entry.unnamed).sort((a, b) => a.name.localeCompare(b.name, getLocale()))
    : null;
  const envProject = envProjects?.find((entry) => entry.id === envProjectId) ?? null;
  const scope: SettingsScope = tab === "agents" || tab === "integrations" || tab === "environment" ? tab : "compute";

  return (
    <div className="settings-view max-w-readable my-0 mx-auto pt-4 px-8 pb-15 [&_h1]:mt-0 [&_h1]:mx-0 [&_h1]:mb-1.5 [&_h1]:text-3xl [&_>_.error]:text-accent-red [&_>_.error]:text-base [&_>_.error]:whitespace-pre-wrap [&_>_.error]:mt-0 [&_>_.error]:mx-0 [&_>_.error]:mb-3">
      {showsGeneral && (
        <ScopedSettingsWorkspace workspace={!machines.oneMachine ? machines.owner : activeWorkspace}>
          <div className="settings-stack">
            {!ownerIsRemote && (
              <section ref={tab === "storage" ? sectionRef : undefined} className={SETTINGS_STACK_SECTION_CLASS_NAME}>
                <StorageTab />
              </section>
            )}
            <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
              <TelemetryTab />
            </section>
            {!ownerIsRemote && (
              <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
                <UpdatesTab />
              </section>
            )}
          </div>
        </ScopedSettingsWorkspace>
      )}
      {showsAppearance && <AppearanceTab />}
      {tab === "project" && project && <ProjectSettings key={project.id} project={project} onRemoved={onProjectRemoved} onOpenAgents={() => onSelectTab("agents")} />}
      {isFunctional && (
        <>
          <SettingsScopeBanner
            scope={scope}
            projects={envProjects ? { value: envProject?.id ?? null, choices: envProjects, onChange: setEnvProjectId } : undefined}
          />
          {!targetConnected || !targetWorkspace ? (
            targetHost && <DisconnectedMachineSettings host={targetHost} />
          ) : (
            <ScopedSettingsWorkspace key={targetWorkspace.identity} workspace={targetWorkspace}>
              {tab === "agents" && (
                <>
                  <p className="mt-0 mx-0 mb-5 text-base leading-relaxed text-text">{m.settings_agents_intro()}</p>
                  <div className="settings-stack mt-4.5">
                    <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
                      <AgentsTab remote={targetRemote} />
                    </section>
                    <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
                      <h2>{m.skills_tab_customize()}</h2>
                      <p className="mt-0 mx-0 mb-5 text-base leading-relaxed text-text">{m.skills_overview_description()}</p>
                      <SkillsTab />
                    </section>
                  </div>
                </>
              )}
              {tab === "integrations" && (
                <>
                  <p className="mt-0 mx-0 mb-5 text-base leading-relaxed text-text">{m.settings_integrations_intro()}</p>
                  <div className="settings-stack mt-4.5">
                    <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
                      <GithubSettings remote={targetRemote} />
                    </section>
                    <section className={SETTINGS_STACK_SECTION_CLASS_NAME}>
                      <OverleafCard />
                    </section>
                  </div>
                </>
              )}
              {tab === "compute" && (
                <ComputeTab
                  project={targetProject}
                  onViewHistory={() => onSelectTab("instances")}
                  onOpenEnvironment={() => onSelectTab("environment")}
                  remote={targetRemote}
                />
              )}
              {tab === "openresearch" && (
                <>
                  <button type="button" className="settings-back mb-6 inline-flex items-center gap-2 text-sm font-medium text-subtext hover:text-text" onClick={() => onSelectTab("compute")}><ArrowLeft size={16} /> {m.settings_page_back_to_compute()}</button>
                  <h2>OpenResearch</h2>
                  <div className="mt-6 font-sans text-base text-text"><OpenResearchSection remote={targetRemote} /></div>
                </>
              )}
              {tab === "instances" && (
                <InstanceHistory projectId={targetProject?.id} onBack={() => onSelectTab("compute")} />
              )}
              {tab === "environment" && <EnvVarsSection key={envProject?.id} project={envProject} remote={targetRemote} />}
            </ScopedSettingsWorkspace>
          )}
        </>
      )}
    </div>
  );
}
