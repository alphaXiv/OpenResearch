import { createFileRoute, notFound } from "@tanstack/react-router";
import { ArrowLeft } from "lucide-react";
import { SidebarToggle } from "@/components/layout/Header";
import { useRuntime } from "@/components/layout/RemoteRuntime";
import { SettingsHeader, SettingsView, type SettingsTab } from "@/components/settings/SettingsPage";
import { useShell } from "@/components/sidebar/Shell";
import { IconButton, Tooltip } from "@/components/ui";
import { m } from "@/paraglide/messages.js";
import { isSettingsSection } from "@/utils/workspaceState";

export const Route = createFileRoute("/settings/$tab")({
  loader: ({ params: { tab } }) => {
    if (!isSettingsSection(tab) || tab === "project") throw notFound();
    return tab;
  },
  component: WorkspaceSettings,
});

function WorkspaceSettings() {
  const tab = Route.useLoaderData();
  const navigate = Route.useNavigate();
  const { railDocked, showRail } = useShell();
  const runtime = useRuntime();
  const selectTab = (next: SettingsTab) => void navigate({ to: "/settings/$tab", params: { tab: next } });
  const back = () => void navigate({ to: "/projects" });

  return (
    <section className="flex h-full min-h-0 flex-col bg-background mac-titlebar:pt-titlebar">
      <SettingsHeader active={tab} onSelect={selectTab} leading={
        <>
          {!railDocked && <SidebarToggle open={false} onClick={showRail} className="mac-titlebar:hidden" />}
          <Tooltip interactive content={m.projects_home_projects()}>
            <IconButton aria-label={m.projects_home_projects()} onClick={back}><ArrowLeft size={18} className="rtl:rotate-180" /></IconButton>
          </Tooltip>
        </>
      } />
      <div key={tab} className="settings-view-scroll flex-1 overflow-y-auto [scrollbar-gutter:stable_both-edges] max-md:[scrollbar-gutter:auto]">
        <SettingsView tab={tab} project={null} onSelectTab={selectTab} onProjectRemoved={back} remote={runtime.kind === "ssh"} />
      </div>
    </section>
  );
}
