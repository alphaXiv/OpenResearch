import type { SettingsSection } from "./workspaceState";

function createRequest<T>() {
  let pending: T | null = null;
  const listeners = new Set<() => void>();

  return {
    send(request: T) {
      pending = request;
      listeners.forEach((fn) => fn());
    },
    peek: () => pending,
    take() {
      const request = pending;
      pending = null;
      return request;
    },
    onSent(fn: () => void): () => void {
      listeners.add(fn);
      return () => {
        listeners.delete(fn);
      };
    },
  };
}

export const createAppRequests = () => ({
  hostConnect: createRequest<string>(),
  settingsView: createRequest<SettingsSection>(),
  newChat: createRequest<{ projectId: string; newProject: boolean }>(),
});
