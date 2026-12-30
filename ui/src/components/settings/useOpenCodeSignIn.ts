import { defaultAnswers, OpenCodeSignInDialog } from "./AddAgentDialog";
import { useWorkspace } from "@/hooks/useWorkspace";
import { useQueryClient } from "@tanstack/react-query";
import { showAlert } from "@/utils/showAlert";
import type { OpenCodeAnswer, OpenCodeProvider } from "@/api/api";
import { m } from "@/paraglide/messages.js";

export function useOpenCodeSignIn() {
  const { api, dialogs, queries } = useWorkspace();
  const queryClient = useQueryClient();
  return async (provider: Pick<OpenCodeProvider, "id" | "name"> & Partial<Pick<OpenCodeProvider, "icon">>, onSignedIn?: () => void) => {
    try {
      const integration = (await api.getOpenCodeIntegrations()).find((item) => item.id === provider.id);
      const methods = (integration?.methods ?? []).flatMap((item) => item.type === "oauth" && item.id ? [{ id: item.id, label: item.label, fields: item.form ?? [] }] : []);
      const method = methods.find((item) => !item.label?.endsWith("(legacy)")) ?? methods.at(0);
      if (!method) throw new Error(m.add_agent_oauth_unavailable({ name: provider.name }));
      const { id, fields } = method;
      const start = (answer: Record<string, OpenCodeAnswer>) =>
        api.startOpenCodeSignIn({ integration: provider.id, method: id, name: provider.name, ...(provider.icon ? { icon: provider.icon } : {}), answer });
      const first = fields.some((field) => !field.hidden) ? null : await start(defaultAnswers(fields));
      dialogs.showCustomDialog({
        component: OpenCodeSignInDialog,
        props: { name: provider.name, fields, first, start },
        onConfirm: () => {
          void queryClient.invalidateQueries({ queryKey: queries.getOpenCodeProvidersQuery().queryKey });
          void queries.refreshHarness("opencode").catch(() => {});
          onSignedIn?.();
        },
        onCancel: "disable",
      });
    } catch (error) {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    }
  };
}
