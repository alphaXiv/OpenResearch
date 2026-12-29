import { localMachineSummary } from "@/utils/localMachine";
import { useContext, useCallback, useEffect, useState } from "react";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { useWorkspace } from "@/hooks/useWorkspace";
import { cn } from "@/components/ui/cn";
import type { DialogContentProps } from "@/components/ui/dialogs";
import { DialogContent, DialogTitle, Badge, Button, DialogActionsSlot, IconButton, LoadingRow, Spinner } from "@/components/ui";
import { TARGET_LABELS, machineDefault } from "@/utils/computeTargets";
import { AgentIconTile, BRAND_ICON } from "./AgentIcon";
import { useQuery } from "@tanstack/react-query";
import { worstPerAlias } from "@/queries/engineHosts";
import { ArrowLeft, ChevronRight, Plus, X } from "lucide-react";
import { fmtNumber, type ComputeTargetId, type ComputeTargetSummary, type Project } from "@/api/api";
import { showRemoteHostDialog } from "./RemoteHostDialog";
import { ComputeFleetSection } from "./MachineViews";
import { useAgentMachines } from "@/utils/usage";
import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { AGENT_ROW_CLASS_NAME, AGENT_CARD_CLASS_NAME } from "./settingsClassNames";
import { K8sSection, SlurmSection, RaySection } from "./ClusterSections";
import { ModalSection, VercelSection, OpenResearchSection, TinkerSection, HfSection } from "./CloudSections";
import { SshSection } from "./SshSection";
import { useTargetLabel, TargetLogo } from "./TargetLogo";
import { DefaultComputeSection } from "./ComputeDefaults";
import { ComputeActivity } from "./ComputeActivity";
import { ChoiceGrid } from "./AgentTiles";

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

const QUICK_SETUP_TARGETS: ComputeTargetId[] = ["tinker", "hf", "modal", "ray", "k8s", "vercel"];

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

export function ComputeTab({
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
