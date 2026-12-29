import { useState } from "react";
import type { InstalledCli } from "@/api/api.gen";
import type { UpdateActionRunner } from "@/hooks/useUpdateActions";
import { useWorkspace } from "@/hooks/useWorkspace";
import { mutInstallCli } from "@/mutations/settings";

export function useCliInstall(run: UpdateActionRunner) {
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

  return { result, needsForce, install };
}
