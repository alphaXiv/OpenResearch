import { useContext, useRef, useState } from "react";
import { DirectionProvider } from "@base-ui/react/direction-provider";
import { Popover } from "@base-ui/react/popover";
import { Check, FlaskConical, Layers, ListFilter, Search } from "lucide-react";
import type { Project } from "@/api/api";
import type { ProjectActivity } from "@/api/api.gen";
import { autoDir, fmtNumber } from "@/utils/i18n";
import { isImeKey } from "@/utils/imeKey";
import { m } from "@/paraglide/messages.js";
import { WorkspaceDomContext } from "@/components/ui/WorkspaceDom";
import { ProjectIconTile } from "@/components/projects/ProjectIcon";
import { pluralMessage } from "@/components/chat/ResearchCards";
import { IconButton, MENU_SEPARATOR, MenuItem, Tooltip } from "@/components/ui";

function ProjectActivityBadges({
  activeChats,
  runningExperiments,
}: {
  activeChats: number;
  runningExperiments: number;
}) {
  if (!activeChats && !runningExperiments) return null;

  const runningLabel = runningExperiments > 0
    ? pluralMessage(runningExperiments, m.sidebar_project_running_experiments_one, m.sidebar_project_running_experiments_other)({ count: fmtNumber(runningExperiments) })
    : null;
  const chatsLabel = activeChats > 0
    ? pluralMessage(activeChats, m.sidebar_project_active_chats_one, m.sidebar_project_active_chats_other)({ count: fmtNumber(activeChats) })
    : null;

  return (
    <span className="flex shrink-0 items-center gap-1">
      {runningLabel && (
        <span className="inline-flex items-center gap-1 rounded-full bg-accent-green-subtle px-1.5 py-0.5 text-xs font-medium leading-none tabular-nums text-ink-green">
          <FlaskConical size={11} aria-hidden="true" className="shrink-0 motion-safe:animate-[or-experiment-pulse_3s_ease-in-out_infinite]" />
          <span aria-hidden="true">{fmtNumber(runningExperiments)}</span>
          <span className="sr-only">{runningLabel}</span>
        </span>
      )}
      {chatsLabel && (
        <span className="inline-flex items-center gap-1 rounded-full bg-accent-blue-subtle px-1.5 py-0.5 text-xs font-medium leading-none tabular-nums text-ink-teal">
          <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-accent-teal motion-safe:animate-[or-pulse_1.2s_ease-in-out_infinite]" />
          <span aria-hidden="true">{fmtNumber(activeChats)}</span>
          <span className="sr-only">{chatsLabel}</span>
        </span>
      )}
    </span>
  );
}

export function SidebarProjectFilter({
  projects,
  activity,
  selected,
  onSelect,
}: {
  projects: Project[];
  activity: ProjectActivity[];
  selected: Project | null;
  onSelect: (projectId: string | null) => void;
}) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const searchRef = useRef<HTMLInputElement>(null);
  const [open, setOpen] = useState(false);
  const [filter, setFilter] = useState("");

  const activityByProject = new Map(activity.map((row) => [row.projectId, row]));
  const query = filter.trim().toLowerCase();
  const matches = query ? projects.filter((project) => project.name.toLowerCase().includes(query)) : projects;

  const triggerLabel = selected
    ? m.sidebar_filtered_by_project({ name: autoDir(selected.name) })
    : m.sidebar_filter_by_project();

  const choose = (projectId: string | null) => {
    setOpen(false);
    onSelect(projectId);
  };

  const moveFocus = (event: React.KeyboardEvent<HTMLElement>) => {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    event.preventDefault();
    const stops = Array.from(event.currentTarget.querySelectorAll<HTMLElement>("input, [data-nav]"));
    const step = event.key === "ArrowDown" ? 1 : -1;
    stops[(stops.findIndex((stop) => stop === document.activeElement) + step + stops.length) % stops.length]?.focus();
  };

  return (
    <DirectionProvider direction={typeof document !== "undefined" && document.documentElement.dir === "rtl" ? "rtl" : "ltr"}>
      <Popover.Root open={open} onOpenChange={(next) => { setOpen(next); setFilter(""); }}>
        <Tooltip interactive content={triggerLabel} className="rounded-sm">
          <Popover.Trigger
            render={
              <IconButton
                size="small"
                active={Boolean(selected)}
                className="text-subtext"
                aria-label={triggerLabel}
              />
            }
          >
            {selected ? <ProjectIconTile project={selected} size="xs" /> : <ListFilter size={16} aria-hidden="true" />}
          </Popover.Trigger>
        </Tooltip>
        <Popover.Portal container={portalContainer}>
          <Popover.Positioner className="z-100" positionMethod="fixed" side="bottom" align="end" sideOffset={6} collisionPadding={12}>
            <Popover.Popup
              initialFocus={searchRef}
              onKeyDown={moveFocus}
              aria-label={m.sidebar_filter_by_project()}
              className="flex max-h-(--available-height) w-76 max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-lg border border-border bg-background shadow-dropdown outline-none"
            >
              <div className="flex shrink-0 items-center gap-2 border-b border-border-variant px-3">
                <Search size={14} aria-hidden="true" className="shrink-0 text-muted" />
                <input
                  ref={searchRef}
                  type="text"
                  value={filter}
                  aria-label={m.project_picker_search()}
                  placeholder={m.project_picker_search()}
                  autoComplete="off"
                  spellCheck={false}
                  className="min-w-0 flex-1 border-0 bg-transparent px-0 py-2 text-sm outline-none placeholder:text-muted"
                  onChange={(event) => setFilter(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key !== "Enter" || isImeKey(event.nativeEvent)) return;
                    if (!query) {
                      event.preventDefault();
                      choose(null);
                      return;
                    }
                    if (!matches[0]) return;
                    event.preventDefault();
                    choose(matches[0].id);
                  }}
                />
              </div>
              <div className="min-h-0 flex-1 overflow-y-auto p-1">
                {!query && (
                  <>
                    <MenuItem
                      data-nav
                      size="compact"
                      active={!selected}
                      aria-current={!selected || undefined}
                      className="min-h-8 justify-start gap-2 text-sm"
                      onClick={() => choose(null)}
                    >
                      <span className="inline-flex size-5 shrink-0 items-center justify-center text-subtext">
                        <Layers size={14} aria-hidden="true" />
                      </span>
                      <span className={`min-w-0 flex-1 truncate ${!selected ? "font-medium text-text" : ""}`}>
                        {m.header_all_projects()}
                      </span>
                      <span className="flex w-3.5 shrink-0 items-center justify-center">
                        {!selected && <Check size={14} aria-hidden="true" className="text-text" />}
                      </span>
                    </MenuItem>
                    {matches.length > 0 && <div className={MENU_SEPARATOR} />}
                  </>
                )}
                {matches.map((project) => {
                  const rowActivity = activityByProject.get(project.id);
                  const isSelected = project.id === selected?.id;
                  return (
                    <MenuItem
                      key={project.id}
                      data-nav
                      size="compact"
                      active={isSelected}
                      aria-current={isSelected || undefined}
                      className="min-h-8 justify-start gap-2 text-sm"
                      onClick={() => choose(project.id)}
                    >
                      <ProjectIconTile project={project} size="xs" />
                      <span dir="auto" className={`min-w-0 flex-1 truncate ${isSelected ? "font-medium text-text" : ""}`}>
                        {project.name}
                      </span>
                      <ProjectActivityBadges
                        activeChats={rowActivity?.activeAgents ?? 0}
                        runningExperiments={rowActivity?.runningExperiments ?? 0}
                      />
                      <span className="flex w-3.5 shrink-0 items-center justify-center">
                        {isSelected && <Check size={14} aria-hidden="true" className="text-text" />}
                      </span>
                    </MenuItem>
                  );
                })}
                {matches.length === 0 && (
                  <div role="status" className="px-2 py-3 text-sm text-muted">
                    {m.project_picker_no_matches()}
                  </div>
                )}
              </div>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
    </DirectionProvider>
  );
}
