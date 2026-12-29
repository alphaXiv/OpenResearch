import { useEffect } from "react";
import { useWorkspace } from "./useWorkspace";
import { reportLocale } from "@/mutations/settings";
import { useLocale } from "@/utils/locale";

export function useReportLocale(connected: boolean) {
  const workspace = useWorkspace();
  const locale = useLocale();
  useEffect(() => {
    const report = new AbortController();
    if (connected) void reportLocale(workspace, locale, report.signal);
    return () => report.abort();
  }, [workspace, locale, connected]);
}
