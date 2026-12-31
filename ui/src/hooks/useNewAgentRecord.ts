import { useState } from "react";
import type { AgentIcon, Harness, LocalModelConnection, OpenCodeProvider } from "@/api/api";
import type { Connect } from "@/api/api.gen";
import { useAction } from "@/hooks/useAction";
import { useWorkspace } from "@/hooks/useWorkspace";
import type { KeySignIn } from "@/utils/agentProviders";

type Saved =
  | { kind: "profile"; id: string; name: string }
  | { kind: "own"; name: string }
  | { kind: "provider"; id: string; name: string; replaced?: boolean }
  | { kind: "endpoint"; id: string; model: string; name: string; replaced: boolean };

export type EnvAgentSeed = { provider: string; envKey: string; projectId?: string };

export function useNewAgentRecord({ harnesses, providers = [], endpoints = [], fromEnv }: {
  harnesses: Harness[];
  providers?: OpenCodeProvider[];
  endpoints?: LocalModelConnection[];
  fromEnv?: EnvAgentSeed;
}) {
  const { call } = useWorkspace();
  const [saved, setSaved] = useState<Saved | null>(null);
  const [name, setName] = useState("");
  const [icon, setIcon] = useState<AgentIcon | null>(null);
  const [pinnedLogo, setPinnedLogo] = useState<string | null>(null);
  const { busy, error, setError, run } = useAction();

  const freeName = (base: string, except?: string) => {
    const taken = new Set([
      ...harnesses.flatMap((h) => h.profile ? [h.profile.name] : (h.id === "claude-code" || h.id === "codex") && (h.agentReady || h.authenticated || h.catalogPending) ? [h.label?.name ?? h.name] : []),
      ...providers.filter((provider) => provider.id !== except).map((provider) => provider.name),
      ...endpoints.filter((connection) => connection.id !== except).map((connection) => connection.name),
    ].map((name) => name.toLowerCase()));
    let name = base;
    for (let n = 2; taken.has(name.toLowerCase()); n++) name = `${base} ${n}`;
    return name;
  };

  const show = (record: Saved, shownName = record.name) => {
    setSaved(record);
    setName(shownName);
  };

  const addProfile = async (harness: "claude-code" | "codex", fallbackName: string) => {
    const profileName = freeName(harnesses.find((h) => h.id === harness && !h.profile)?.name ?? fallbackName);
    const { id } = await call("agentProfiles.create", null, { harness, name: profileName });
    show({ kind: "profile", id, name: profileName });
    return id;
  };

  const saveKey = (signIn: KeySignIn, key: string, baseName: string, onSaved: () => void) => run("key", async () => {
    if (!signIn.harness && saved?.kind === "profile") {
      await call("agentProfiles.delete", { id: saved.id }, null);
      setSaved(null);
    }
    const envSource = fromEnv && { envKey: fromEnv.envKey, projectId: fromEnv.projectId };
    if (signIn.harness) {
      const id = saved?.kind === "profile" ? saved.id : await addProfile(signIn.harness, baseName);
      await (envSource ? call("agentProfiles.setKeyFromEnv", { id }, envSource) : call("agentProfiles.setKey", { id }, { apiKey: key.trim() }));
    } else if (saved?.kind === "provider") await call("opencode.providers.replaceKey", { id: saved.id }, { apiKey: key.trim() });
    else {
      const recordName = freeName(baseName);
      const { id } = await (envSource
        ? call("opencode.providers.addFromEnv", null, { provider: signIn.id, ...envSource, name: recordName })
        : call("opencode.providers.add", null, { provider: signIn.id, apiKey: key.trim(), name: recordName }));
      show({ kind: "provider", id, name: recordName });
    }
    onSaved();
  });

  const connectEndpoint = (request: Connect, onSaved: () => void) => run("endpoint", async () => {
    const { model, created } = await call("localModels.connect", null, request);
    const id = model.slice(0, model.indexOf("/"));
    const previous = saved?.kind === "endpoint" ? saved : null;
    const same = previous?.id === id && previous.model === request.model;
    if (previous && !same && !previous.replaced) await call("localModels.remove", { id: previous.id }, { model: previous.model });
    const connectionName = endpoints.find((connection) => connection.id === id)?.name ?? request.name;
    const replaced = previous && same ? previous.replaced : !created;
    show({ kind: "endpoint", id, model: request.model, name: connectionName, replaced }, previous?.id === id ? name : freeName(connectionName, id));
    onSaved();
  });

  const saveLabel = async (ownHarness: string) => {
    const trimmed = name.trim();
    if (!saved || (trimmed === saved.name && !icon && !pinnedLogo)) return;
    const changes = { ...(trimmed !== saved.name ? { name: trimmed } : {}), ...(icon ? { icon } : {}), ...(pinnedLogo ? { logo: pinnedLogo } : {}) };
    await call("agents.edit", { key: saved.kind === "profile" ? saved.id : saved.kind === "own" ? ownHarness : `opencode:${saved.id}` }, changes);
  };

  const discard = async () => {
    if (saved?.kind === "profile") await call("agentProfiles.delete", { id: saved.id }, null);
    if (saved?.kind === "provider" && !saved.replaced) await call("opencode.providers.remove", { id: saved.id }, null);
    if (saved?.kind === "endpoint" && !saved.replaced) await call("localModels.remove", { id: saved.id }, { model: saved.model });
    setSaved(null);
    setIcon(null);
    setPinnedLogo(null);
  };

  return { saved, show, name, setName, icon, setIcon, pinnedLogo, setPinnedLogo, busy: busy !== null, error, setError, run, freeName, addProfile, saveKey, connectEndpoint, saveLabel, discard };
}
