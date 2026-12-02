import { useMutation, useQuery } from "@tanstack/react-query";
import { Megaphone, X } from "lucide-react";
import { useEffect } from "react";
import { dayPassed } from "../modelLines";
import { m } from "../paraglide/messages.js";
import { useWorkspace } from "../workspace";

import { ButtonLink, IconButton, Tooltip } from "./ui";

/** The announcements reported shown since the app loaded: the banner mounts again on each page. */
const reportedShown = new Set<string>();

/** openresearch.sh's banner to every orx user. Dismissing it, or opening its link, hides it on this machine for good. */
export function AnnouncementBanner({ hasSidebar = false }: { hasSidebar?: boolean }) {
  const workspace = useWorkspace();
  const { api, queryClient } = workspace;
  const query = workspace.queries.getAnnouncementQuery();
  const { data } = useQuery(query);
  const dismiss = useMutation({
    mutationFn: ({ id }: { id: string; action: "clicked" | "dismissed" }) => api.dismissAnnouncement(id),
    // A refetch already on its way would otherwise bring the banner back.
    onMutate: () => queryClient.cancelQueries({ queryKey: query.queryKey }),
    onSuccess: async (_, { id, action }) => {
      if (action === "dismissed") api.captureUiEvent({ name: "announcement", announcement: id, action });
      await queryClient.cancelQueries({ queryKey: query.queryKey });
      queryClient.setQueryData(query.queryKey, null);
    },
  });
  const live = data && !(data.until && dayPassed(data.until)) ? data : null;
  const shown = live && !(dismiss.isPending && dismiss.variables.id === live.id) ? live : null;
  const id = shown?.id;

  useEffect(() => {
    if (!id || reportedShown.has(id)) return;
    reportedShown.add(id);
    api.captureUiEvent({ name: "announcement", announcement: id, action: "shown" });
  }, [id, api]);

  const open = () => {
    if (!shown) return;
    api.captureUiEvent({ name: "announcement", announcement: shown.id, action: "clicked" });
    dismiss.mutate({ id: shown.id, action: "clicked" });
  };

  return (
    <>
      {/* Mounted whatever the state, because a live region inserted together with its text is missed by VoiceOver and NVDA. */}
      <span className="sr-only" role="status" aria-live="polite">{shown?.message ?? ""}</span>
      {shown && (
        <div className={`announcement-banner titlebar-banner flex items-center gap-2 shrink-0 min-h-11 py-1.5 px-3.5 ${hasSidebar ? "mac-titlebar:ps-titlebar-sidebar-controls" : "mac-titlebar:ps-titlebar-controls"} mac-titlebar:min-h-titlebar win-titlebar:pe-win-controls text-sm text-text bg-accent-blue-subtle border-b border-b-accent-blue-border`}>
          <Megaphone size={14} className="shrink-0 text-accent-blue-strong" />
          <span className="min-w-0">
            <span dir="auto">{shown.message}</span>
            {dismiss.isError && <span role="alert" className="block text-accent-red">{m.announcement_banner_dismiss_failed({ error: dismiss.error.message })}</span>}
          </span>
          <div className="ms-auto flex shrink-0 items-center gap-2">
            {shown.link && (
              <ButtonLink
                size="small"
                href={shown.link.url}
                target="_blank"
                rel="noreferrer"
                dir="auto"
                onClick={open}
                onAuxClick={(event) => { if (event.button === 1) open(); }}
              >
                {shown.link.label}
              </ButtonLink>
            )}
            <Tooltip interactive content={m.announcement_banner_dismiss()}>
              <IconButton type="button" size="small" aria-label={m.announcement_banner_dismiss()} onClick={() => dismiss.mutate({ id: shown.id, action: "dismissed" })}>
                <X size={14} />
              </IconButton>
            </Tooltip>
          </div>
        </div>
      )}
    </>
  );
}
