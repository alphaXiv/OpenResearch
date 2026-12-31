import { useState } from "react";

export type CommandRun = { command: string; path: string; attempt: number; owner?: string };

export function useCommandRun() {
  const [run, setRun] = useState<CommandRun | null>(null);
  const start = (command: string, path: string, owner?: string) =>
    setRun((current) => ({ command, path, owner, attempt: (current?.attempt ?? 0) + 1 }));
  return { run, start, clear: () => setRun(null) };
}
