import { useWorkspace } from "@/hooks/useWorkspace";
import { useQuery } from "@tanstack/react-query";
import { useRef } from "react";
import { Save } from "lucide-react";
import { Menu } from "@base-ui/react/menu";

import { m } from "@/paraglide/messages.js";
import { mutSetChatLitSources, mutSetLitSources, mutUpdateProjectSettings } from "@/mutations/settings";

import { LitSourceLogo, LIT_SOURCE_NAME, type LitSource } from "@/components/projects/LitSourceLogo";
import { IconButton, MenuItem, SwitchIndicator, Tooltip } from "@/components/ui";
import { showAlert } from "@/utils/showAlert";

export const LIT_SOURCES: LitSource[] = ["alphaxiv", "openalex", "biorxiv", "pubmed", "gigalean"];

const showError = (error: unknown) => showAlert(error instanceof Error ? error.message : String(error), "error");

const sameSources = (a: readonly string[], b: readonly string[]) =>
  a.length === b.length && a.every((source) => b.includes(source));

const toggled = (disabled: readonly string[], source: LitSource) =>
  disabled.includes(source) ? disabled.filter((off) => off !== source) : [...disabled, source];

export function useProjectLitSources(projectId: string) {
  const { getLitSourcesQuery, getProjectSettingsQuery } = useWorkspace().queries;

  const machine = useQuery(getLitSourcesQuery());
  const project = useQuery(getProjectSettingsQuery(projectId));
  if (!machine.data || !project.data) return { error: machine.error ?? project.error ?? null, sources: null };

  const machineOff: string[] = LIT_SOURCES.filter((source) => !machine.data[source]);
  const own = project.data.disabledLitSources ?? null;
  return { error: null, sources: { disabled: own ?? machineOff, own: own !== null, machineOff } };
}

export function useChatLitSources(
  projectId: string,
  sessionId: string | null,
  parentSessionId: string | null,
  draft: string[] | null,
  setDraft: (disabled: string[] | null) => void,
) {
  const workspace = useWorkspace();
  const { getChatLitSourcesQuery } = workspace.queries;
  const project = useProjectLitSources(projectId);
  const chat = useQuery({ ...getChatLitSourcesQuery(sessionId ?? ""), enabled: sessionId !== null });
  const parentId = sessionId ? null : parentSessionId;
  const parent = useQuery({ ...getChatLitSourcesQuery(parentId ?? ""), enabled: parentId !== null });
  const own = sessionId ? chat.data?.disabledLitSources ?? null : draft;
  if (!project.sources || (sessionId && !chat.data) || (parentId && !parent.data)) {
    return { error: project.error ?? chat.error ?? parent.error ?? null, sources: null };
  }

  const inherited = parent.data?.disabledLitSources ?? project.sources.disabled;
  const setOwn = (disabled: string[] | null) => {
    if (sessionId) mutSetChatLitSources.run(workspace, sessionId, disabled);
    else setDraft(disabled);
  };
  return {
    error: null,
    sources: {
      disabled: own ?? inherited,
      differs: own !== null,
      toggle: (source: LitSource) => {
        const next = toggled(own ?? inherited, source);
        setOwn(sameSources(next, inherited) ? null : next);
      },
      revert: () => setOwn(null),
      saveForProject: () => void mutUpdateProjectSettings
        .runAsHeadlessPromise(workspace, projectId, { disabledLitSources: own }, {})
        .then(() => setOwn(null), showError),
      saveForAll: () => {
        const disabled = own ?? inherited;
        const enabled = (source: LitSource) => !disabled.includes(source);
        const sources = { alphaxiv: enabled("alphaxiv"), openalex: enabled("openalex"), biorxiv: enabled("biorxiv"), pubmed: enabled("pubmed"), gigalean: enabled("gigalean") };
        void mutSetLitSources.runAsHeadlessPromise(workspace, sources, {})
          .then(() => project.sources.own ? mutUpdateProjectSettings.runAsHeadlessPromise(workspace, projectId, { disabledLitSources: null }, {}) : undefined)
          .then(() => setOwn(null), showError);
      },
    },
  };
}

export function LitSourcesList({ disabled, onToggle }: { disabled: readonly string[]; onToggle: (source: LitSource) => void }) {
  return (
    <div className="flex flex-col">
      {LIT_SOURCES.map((key) => {
        const on = !disabled.includes(key);
        return (
          <MenuItem key={key} type="button" role="switch" aria-checked={on} onClick={() => onToggle(key)}>
            <span className="inline-flex items-center gap-2">
              <LitSourceLogo source={key} size={16} decorative />
              {LIT_SOURCE_NAME[key]}
            </span>
            <SwitchIndicator checked={on} aria-hidden="true" />
          </MenuItem>
        );
      })}
    </div>
  );
}

export function ChatLitSources({ sources, error }: ReturnType<typeof useChatLitSources>) {
  const menuHost = useRef<HTMLDivElement>(null);
  return (
    <>
      <div className="flex min-h-7 items-center justify-between gap-2 ps-1">
        <span className="text-sm font-medium text-muted">{m.chat_panel_data_sources()}</span>
        {sources?.differs && (
          <Menu.Root modal={false}>
            <Tooltip interactive content={m.lit_sources_save_title()}>
              <Menu.Trigger render={<IconButton type="button" size="small" aria-label={m.lit_sources_save_title()} />}>
                <Save size={14} />
              </Menu.Trigger>
            </Tooltip>
            <Menu.Portal container={menuHost}>
              <Menu.Positioner positionMethod="fixed" side="bottom" align="end" sideOffset={4} collisionPadding={8} className="z-60">
                <Menu.Popup className="flex min-w-52 flex-col rounded-lg border border-border bg-background p-1 shadow-dropdown">
                  <Menu.Item render={<MenuItem type="button" />} onClick={sources.saveForProject}>{m.lit_sources_save_project()}</Menu.Item>
                  <Menu.Item render={<MenuItem type="button" />} onClick={sources.saveForAll}>{m.lit_sources_save_all()}</Menu.Item>
                  <Menu.Item render={<MenuItem type="button" className="text-subtext" />} onClick={sources.revert}>{m.lit_sources_revert()}</Menu.Item>
                </Menu.Popup>
              </Menu.Positioner>
            </Menu.Portal>
          </Menu.Root>
        )}
      </div>
      {sources
        ? <LitSourcesList disabled={sources.disabled} onToggle={sources.toggle} />
        : <div role={error ? "alert" : undefined} className="py-1.5 px-2 text-muted text-sm">{error ? error.message : m.lit_sources_picker_loading()}</div>}
      <div ref={menuHost} />
    </>
  );
}
