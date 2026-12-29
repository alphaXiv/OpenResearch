import { useEffect } from "react";

export function useDocumentTitle(chatTitle: string | null) {
  useEffect(() => {
    document.title = chatTitle ?? "OpenResearch";
    return () => { document.title = "OpenResearch"; };
  }, [chatTitle]);
}
