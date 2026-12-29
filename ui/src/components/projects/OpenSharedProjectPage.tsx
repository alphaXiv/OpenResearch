import { useNavigate } from "@tanstack/react-router";
import { useEffect, useRef } from "react";

import type { SharedSource } from "@/api/api";
import { useRuntime } from "@/components/layout/RemoteRuntime";
import { RoutePending } from "@/components/layout/routePages";
import { useWorkspace } from "@/hooks/useWorkspace";
import { NewProjectDialog } from "./ProjectsHome";

export function OpenSharedProjectPage({ file, shared }: { file: string | null; shared: string | null }) {
  const { showCustomDialog } = useWorkspace().dialogs;
  const runtime = useRuntime();
  const navigate = useNavigate();
  const shown = useRef<string | null>(null);
  useEffect(() => {
    const source: SharedSource | null = file ?? (shared ? { link: shared } : null);
    if (!source) {
      void navigate({ to: "/", replace: true });
      return;
    }
    const key = file ?? `link:${shared}`;
    if (shown.current === key) return;
    shown.current = key;
    showCustomDialog({
      component: NewProjectDialog,
      props: {
        remote: runtime.kind === "ssh",
        preferredAgent: null,
        initialShared: source,
        onCreated: (project) => {
          void navigate({ href: `/projects/${encodeURIComponent(project.id)}`, replace: true });
        },
      },
      onConfirm: () => {},
      onCancel: () => { void navigate({ to: "/", replace: true }); },
    });
  }, [file, shared, runtime.kind, navigate, showCustomDialog]);
  return file || shared ? <div className="app flex flex-col h-full bg-background" /> : <RoutePending />;
}
