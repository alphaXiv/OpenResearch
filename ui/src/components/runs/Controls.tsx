import { useMutate } from "@clo/react-mutation";
import { ChevronDown, ChevronUp, CircleStop, X } from "lucide-react";
import { m } from "@/paraglide/messages.js";
import { mutCancelRun, mutDismissShownRun } from "@/queries/projects";
import type { RunModel } from "@/utils/runs/monitor/model";
import { useWorkspace } from "@/hooks/useWorkspace";
import { IconButton, Tooltip } from "@/components/ui";
import { confirmStop } from "@/utils/runs/confirmStop";

export function Controls({ model, expanded, onToggle, expandable = true }: { model: RunModel; expandable?: boolean; expanded: boolean; onToggle: () => void }) {
  const workspace = useWorkspace();
  const dismiss = useMutate(mutDismissShownRun);
  const toggle = expanded ? m.run_show_less() : m.run_show_more();
  const stop = () => confirmStop(workspace.dialogs, model.name, () => mutCancelRun.runAsHeadlessPromise(workspace, model.run, {}));
  const unconfirmed = model.notice?.kind === "cancelled_unconfirmed";
  const dismissRun = () => {
    if (!unconfirmed) {
      dismiss.run(workspace, model.sessionId, model.run.id);
      return;
    }
    workspace.dialogs.showConfirmDialog({
      title: m.run_dismiss_title(),
      description: m.run_dismiss_warning(),
      confirmLabel: m.run_dismiss_anyway(),
      destructive: true,
      onConfirm: async () => {
        await mutDismissShownRun.runAsHeadlessPromise(workspace, model.sessionId, model.run.id, true, {});
      },
      onCancel: "close",
    });
  };
  return (
    <div className="flex shrink-0 items-center">
      {model.canStop && (
        <Tooltip interactive content={m.run_stop()}>
          <IconButton size="small" aria-haspopup="dialog" aria-label={m.run_stop()} onClick={stop}>
            <CircleStop size={14} />
          </IconButton>
        </Tooltip>
      )}
      {model.canDismiss && (
        <Tooltip interactive content={m.run_dismiss()}>
          <IconButton size="small" aria-label={m.run_dismiss()} aria-haspopup={unconfirmed ? "dialog" : undefined} onClick={dismissRun}>
            <X size={14} />
          </IconButton>
        </Tooltip>
      )}
      {expandable && <Tooltip interactive content={toggle}>
        <IconButton size="small" aria-label={toggle} aria-expanded={expanded} data-run-toggle={model.run.id} onClick={onToggle}>
          {expanded ? <ChevronDown size={14} /> : <ChevronUp size={14} />}
        </IconButton>
      </Tooltip>}
    </div>
  );
}
