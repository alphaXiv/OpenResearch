import type { ArtifactEntry, ChatSession, Experiment, ProjectArtifacts, Run, Swarm } from "./api";

export function mainChatId(sessions: ReadonlyMap<string, ChatSession>, id: string): string | null {
  const visited = new Set<string>();
  let current = sessions.get(id);
  while (current && !visited.has(current.id)) {
    if (!current.sideParentSessionId) return current.id;
    visited.add(current.id);
    current = sessions.get(current.sideParentSessionId);
  }
  return null;
}

export function chatFamily(sessions: ReadonlyMap<string, ChatSession>, id: string | null, swarm: Swarm | null): Set<string> {
  const ids = new Set<string>();
  if (!id) return ids;
  ids.add(id);
  if (swarm) {
    ids.add(swarm.sessionId);
    if (swarm.companionSessionId) ids.add(swarm.companionSessionId);
    for (const session of sessions.values()) {
      if (session.swarmId === swarm.id) ids.add(session.id);
    }
  }
  for (const session of sessions.values()) {
    if (!session.sideParentSessionId) continue;
    const root = mainChatId(sessions, session.id);
    if (root && ids.has(root)) ids.add(session.id);
  }
  return ids;
}

export function chatEvidence(experiments: Experiment[], runs: Run[], ids: ReadonlySet<string>) {
  const chatRuns = runs.filter((run) => run.chatSessionId && ids.has(run.chatSessionId));
  const withChatRuns = new Set(chatRuns.map((run) => run.experimentId));
  return {
    runs: chatRuns,
    experiments: experiments.filter((exp) => withChatRuns.has(exp.id) || (exp.chatSessionId && ids.has(exp.chatSessionId))),
  };
}

export function artifactOwners(artifacts: ProjectArtifacts | null, runs: Run[]): Map<string, string> {
  const owners = new Map<string, string>();
  const runOwners = new Map(runs.map((run) => [run.id, run.chatSessionId]));
  const add = (entries: ArtifactEntry[]) => {
    for (const entry of entries) {
      const owner = entry.origin?.kind === "chat" ? entry.origin.id
        : entry.origin?.kind === "run" ? runOwners.get(entry.origin.id) : undefined;
      if (owner) owners.set(entry.path, owner);
      if (entry.children) add(entry.children);
    }
  };
  if (artifacts) add(artifacts.entries);
  return owners;
}

export function chatArtifacts(
  artifacts: ProjectArtifacts,
  owners: ReadonlyMap<string, string>,
  ids: ReadonlySet<string>,
): ProjectArtifacts {
  const keep = (entries: ArtifactEntry[]): ArtifactEntry[] => entries.flatMap((entry) => {
    if (entry.isDir) {
      const children = keep(entry.children ?? []);
      return children.length ? [{ ...entry, children }] : [];
    }
    const owner = owners.get(entry.path);
    return owner && ids.has(owner) ? [entry] : [];
  });
  return { ...artifacts, entries: keep(artifacts.entries) };
}
