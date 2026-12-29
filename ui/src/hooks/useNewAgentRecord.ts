import { useState } from "react";
import type { AgentIcon, Harness, LocalModelConnection, OpenCodeProvider } from "@/api/api";
import type { Connect } from "@/api/api.gen";
import { useWorkspace } from "@/hooks/useWorkspace";
import type { KeySignIn } from "@/utils/agentProviders";
import { errorText } from "@/utils/errorText";

type Saved =
  | { kind: "profile"; id: string; name: string }
  | { kind: "own"; name: string }
  | { kind: "provider"; id: string; name: string; replaced?: boolean }
  | { kind: "endpoint"; id: string; model: string; name: string; replaced: boolean };

export type EnvAgentSeed = { provider: string; envKey: string; projectId?: string };

function freeName(base: string, taken: string[]) {
  const names = new Set(taken.map((name) => name.toLowerCase()));
  let name = base;
  for (let n = 2; names.has(name.toLowerCase()); n++) name = `${base} ${n}`;
  return name;
}

export function useNewAgentRecord({ harnesses, providers, endpoints, fromEnv }: {
  harnesses: Harness[];
  providers: OpenCodeProvider[] | undefined;
  endpoints: LocalModelConnection[] | undefined;
  fromEnv: EnvAgentSeed | undefined;
}) {
  const { api } = useWorkspace();
  const [saved, setSaved] = useState<Saved | null>(null);
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const freeNameFor = (base: string, except?: string) => freeName(base, [
    ...harnesses.flatMap((h) => h.profile ? [h.profile.name] : (h.id === "claude-code" || h.id === "codex") && (h.agentReady || h.authenticated || h.catalogPending) ? [h.label?.name ?? h.name] : []),
    ...(providers ?? []).filter((provider) => provider.id !== except).map((provider) => provider.name),
    ...(endpoints ?? []).filter((connection) => connection.id !== except).map((connection) => connection.name),
  ]);

  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try { await action(); }
    catch (cause) {
      setError(errorText(cause));
    }
    finally { setBusy(false); }
  };

  const addProfile = async (harness: "claude-code" | "codex", fallbackName: string) => {
    const agentName = harnesses.find((h) => h.id === harness && !h.profile)?.name ?? fallbackName;
    const profileName = freeNameFor(agentName);
    const { id } = await api.createAgentProfile({ harness, name: profileName });
    setSaved({ kind: "profile", id, name: profileName });
    setName(profileName);
    return id;
  };
  const createProfile = (harness: "claude-code" | "codex", fallbackName: string) => run(async () => { await addProfile(harness, fallbackName); });

  const saveKey = (signIn: KeySignIn, key: string, baseName: string, onSaved: () => void) => run(async () => {
    if (!signIn.harness && saved?.kind === "profile") {
      await api.removeAgentProfile(saved.id);
      setSaved(null);
    }
    const envSource = fromEnv && { envKey: fromEnv.envKey, projectId: fromEnv.projectId };
    if (signIn.harness) {
      const id = saved?.kind === "profile" ? saved.id : await addProfile(signIn.harness, baseName);
      await (envSource ? api.setAgentProfileKeyFromEnv(id, envSource) : api.setAgentProfileKey(id, key.trim()));
    } else if (saved?.kind === "provider") await api.replaceOpenCodeProviderKey(saved.id, key.trim());
    else {
      const recordName = freeNameFor(baseName);
      const { id } = await (envSource
        ? api.addOpenCodeProviderFromEnv({ provider: signIn.id, ...envSource, name: recordName })
        : api.addOpenCodeProvider({ provider: signIn.id, apiKey: key.trim(), name: recordName }));
      setSaved({ kind: "provider", id, name: recordName });
      setName(recordName);
    }
    onSaved();
  });

  const connectEndpoint = (request: Connect, onSaved: () => void) => run(async () => {
    const { model, created } = await api.connectLocalModel(request);
    const id = model.slice(0, model.indexOf("/"));
    const previous = saved?.kind === "endpoint" ? saved : null;
    const same = previous?.id === id && previous.model === request.model;
    if (previous && !same && !previous.replaced) await api.removeLocalModel(previous.id, previous.model);
    const connectionName = endpoints?.find((connection) => connection.id === id)?.name ?? request.name;
    const recordName = previous?.id === id ? name : freeNameFor(connectionName, id);
    setSaved({ kind: "endpoint", id, model: request.model, name: connectionName, replaced: previous && same ? previous.replaced : !created });
    setName(recordName);
    onSaved();
  });

  const saveLabel = async (ownHarness: string, look: { icon: AgentIcon | null; logo: string | null }) => {
    const trimmed = name.trim();
    if (saved && (trimmed !== saved.name || look.icon || look.logo)) {
      const changes = { ...(trimmed !== saved.name ? { name: trimmed } : {}), ...(look.icon ? { icon: look.icon } : {}), ...(look.logo ? { logo: look.logo } : {}) };
      await api.updateAgent(saved.kind === "profile" ? saved.id : saved.kind === "own" ? ownHarness : `opencode:${saved.id}`, changes);
    }
  };

  const remove = async () => {
    if (saved?.kind === "profile") await api.removeAgentProfile(saved.id);
    if (saved?.kind === "provider" && !saved.replaced) await api.removeOpenCodeProvider(saved.id);
    if (saved?.kind === "endpoint" && !saved.replaced) await api.removeLocalModel(saved.id, saved.model);
    setSaved(null);
  };

  return { saved, setSaved, name, setName, busy, error, setError, run, freeNameFor, createProfile, saveKey, connectEndpoint, saveLabel, remove };
}
