import { useWorkspace } from "@/hooks/useWorkspace";
import { useEffect, useRef } from "react";
import type { QueryClient } from "@tanstack/react-query";
import { TriangleAlert } from "lucide-react";
import type { DialogContentProps } from "@/components/ui/dialogs";
import { ltr } from "@/utils/i18n";
import { m } from "@/paraglide/messages.js";
import { Button, DialogContent, DialogTitle } from "@/components/ui";

const warnedHosts = new WeakMap<QueryClient, Set<string>>();

export function useDatacenterWarning(host: string | undefined) {
  const { queryClient, queries, dialogs } = useWorkspace();
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  return async (proceed: () => unknown, back: () => void) => {
    const warned = warnedHosts.get(queryClient) ?? new Set<string>();
    warnedHosts.set(queryClient, warned);
    if (!host || warned.has(host)) return proceed();
    const network = await queryClient.query(queries.getPublicNetworkQuery()).catch(() => null);
    if (!mounted.current) return undefined;
    warned.add(host);
    if (!network?.isDatacenter) return proceed();
    dialogs.showCustomDialog({ component: ClaudeDatacenterWarning, props: { host, ip: network.ip }, onConfirm: async () => { await proceed(); }, onCancel: back });
    return undefined;
  };
}

function ClaudeDatacenterWarning({ host, ip, confirm, cancel }: DialogContentProps<void> & { host: string; ip: string }) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  return <DialogContent role="alertdialog" initialFocus={cancelRef} className="w-140 max-w-full p-6">
    <TriangleAlert size={36} className="mb-4 text-accent-amber" aria-hidden="true" />
    <DialogTitle className="mb-3 text-2xl text-accent-amber">{m.remote_claude_datacenter_title()}</DialogTitle>
    <p className="mb-5 text-base text-text">{m.remote_claude_datacenter_description({ host: ltr(host), ip: ltr(ip) })}</p>
    <div className="flex justify-end gap-2">
      <Button ref={cancelRef} variant="primary" onClick={cancel}>{m.common_cancel()}</Button>
      <Button onClick={() => confirm()}>{m.remote_claude_datacenter_continue()}</Button>
    </div>
  </DialogContent>;
}
