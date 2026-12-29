import { useMemo, useState } from "react";
import type { ChatMessage } from "@/api/api";

export interface ChatLaunch {
  projectId: string;
  sessionId: string | null;
  reached?: boolean;
  left?: boolean;
  message: ChatMessage;
}

export function useChatLaunch({ projectId, activeId, mainView }: {
  projectId: string;
  activeId: string | null;
  mainView: string;
}) {
  const [launch, setLaunch] = useState<ChatLaunch | null>(null);
  const launchHere = mainView === "chat" && launch?.projectId === projectId
    && (activeId === launch.sessionId || (activeId === null && !launch.reached));
  if (launch && !launch.left && !launchHere) setLaunch({ ...launch, left: true });
  else if (launch?.sessionId && !launch.reached && activeId === launch.sessionId) setLaunch({ ...launch, reached: true });
  const launching = launch && !launch.left && launchHere ? launch : null;
  const launchingMessage = launching?.message;
  const launchMessages = useMemo(() => launchingMessage ? [launchingMessage] : null, [launchingMessage]);
  return { launching, launchMessages, setLaunch };
}
