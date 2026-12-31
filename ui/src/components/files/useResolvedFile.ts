import { useCallback, useMemo, useRef } from "react";
import { useQuery } from "@tanstack/react-query";
import type { AbsoluteFile, CheckoutRoot, ProjectFile } from "@/api/api";
import { isCommit } from "@/queries/invalidation";
import { useWorkspace } from "@/hooks/useWorkspace";

type ArtifactFile = Omit<ProjectFile, "root">;
export type LoadedFile =
  | { source: "checkout"; file: ProjectFile }
  | { source: "artifact"; file: ArtifactFile; checkoutRoot?: CheckoutRoot }
  | { source: "absolute"; file: AbsoluteFile };

export interface FileTarget {
  projectId: string;
  path: string;
  source: "repo" | "artifacts" | "abs";
  sessionId?: string;
  gitRef?: string;
}

function useArtifactFile(projectId: string, path: string, wanted: boolean, enabled: boolean) {
  const { getArtifactFileMetadataQuery, getArtifactFileTextQuery } = useWorkspace().queries;
  const metadata = useQuery({ ...getArtifactFileMetadataQuery(projectId, path), staleTime: 0, enabled: enabled && wanted });
  const presentation = metadata.data?.presentation;
  const wantsText = wanted && (presentation === "text" || presentation === "unknown");
  const text = useQuery({ ...getArtifactFileTextQuery(projectId, path), staleTime: 0, enabled: enabled && wantsText });
  const missing = metadata.data === null || (wantsText && text.data === null);
  const body = wantsText ? text.data : undefined;
  const file = useMemo((): ArtifactFile | undefined => {
    if (missing) return { path, content: "", truncated: false, binary: false, notFound: true, presentation: "download" };
    if (body) return { path, ...body, notFound: false, presentation: body.binary ? "download" : "text" };
    if (!presentation || wantsText) return undefined;
    return { path, content: "", truncated: false, binary: presentation === "download", notFound: false, presentation };
  }, [path, missing, body, presentation, wantsText]);
  return { file: wanted ? file : undefined, reads: wantsText ? [metadata, text] : wanted ? [metadata] : [] };
}

export function useResolvedFile({ projectId, path, source, sessionId, gitRef }: FileTarget, enabled: boolean) {
  const { queryClient, queries } = useWorkspace();
  const { getProjectFileQuery, getAbsoluteFileQuery, getArtifactFileMetadataQuery, getArtifactFileTextQuery } = queries;
  const inRepo = source === "repo";
  const inArtifacts = source === "artifacts";

  const absolute = useQuery({ ...getAbsoluteFileQuery(path), enabled: enabled && source === "abs" });
  const checkout = useQuery({ ...getProjectFileQuery(projectId, path, { sessionId, ref: gitRef }), enabled: enabled && inRepo });
  const checkoutMissing = inRepo && !gitRef && checkout.data?.notFound === true;
  const artifact = useArtifactFile(projectId, path, inArtifacts || checkoutMissing, enabled);

  const artifactMissing = inArtifacts && artifact.file?.notFound === true;
  const nested = useQuery({ ...getProjectFileQuery(projectId, `artifacts/${path}`, { sessionId }), staleTime: 0, enabled: enabled && artifactMissing });
  const nestedMissing = artifactMissing && (nested.isError || nested.data?.notFound === true);
  const root = useQuery({ ...getProjectFileQuery(projectId, path, { sessionId }), staleTime: 0, enabled: enabled && nestedMissing });
  const rootMissing = nestedMissing && (root.isError || root.data?.notFound === true);

  const required = source === "abs" ? [absolute] : inRepo ? [checkout, ...artifact.reads] : artifact.reads;
  const fallbacks = nestedMissing ? [nested, root] : artifactMissing ? [nested] : [];
  const isFetching = [...required, ...fallbacks].some((read) => read.isFetching);
  const error = required.find((read) => read.error)?.error ?? null;

  const found = useMemo((): LoadedFile | null => {
    if (source === "abs") return absolute.data ? { source: "absolute", file: absolute.data } : null;
    if (source === "repo") {
      if (!checkout.data) return null;
      if (!checkoutMissing) return { source: "checkout", file: checkout.data };
      if (!artifact.file) return null;
      return artifact.file.notFound
        ? { source: "checkout", file: checkout.data }
        : { source: "artifact", file: artifact.file, checkoutRoot: checkout.data.root };
    }
    if (!artifact.file) return null;
    if (!artifactMissing || rootMissing) return { source: "artifact", file: artifact.file };
    const file = nestedMissing ? root.data : nested.data;
    return file ? { source: "checkout", file } : null;
  }, [source, absolute.data, checkout.data, checkoutMissing, artifact.file, artifactMissing, nested.data, nestedMissing, root.data, rootMissing]);

  const target = JSON.stringify([projectId, path, source, sessionId, gitRef]);
  const settled = useRef<{ target: string; loaded: LoadedFile } | null>(null);
  if (found && !(found.file.notFound && isFetching)) settled.current = { target, loaded: found };
  const loaded = settled.current?.target === target ? settled.current.loaded : null;

  const queryKeys = useMemo(() => source === "abs" ? [getAbsoluteFileQuery(path).queryKey] : [
    getProjectFileQuery(projectId, path, { sessionId, ref: gitRef }).queryKey,
    ...(gitRef ? [] : [
      ...(inArtifacts ? [getProjectFileQuery(projectId, `artifacts/${path}`, { sessionId }).queryKey] : []),
      getArtifactFileMetadataQuery(projectId, path).queryKey,
      getArtifactFileTextQuery(projectId, path).queryKey,
    ]),
  ], [source, inArtifacts, projectId, path, sessionId, gitRef, getAbsoluteFileQuery, getProjectFileQuery, getArtifactFileMetadataQuery, getArtifactFileTextQuery]);
  const cancelRereads = useCallback(
    () => Promise.all(queryKeys.map((queryKey) => queryClient.cancelQueries({
      queryKey, exact: true, predicate: (query) => query.state.data !== undefined,
    }))),
    [queryKeys, queryClient],
  );
  const refresh = useCallback(async () => {
    if (isCommit(gitRef)) return;
    await Promise.all(queryKeys.map((queryKey) => queryClient.cancelQueries({ queryKey, exact: true })));
    await Promise.all(queryKeys.map((queryKey) => queryClient.invalidateQueries({ queryKey, exact: true })));
  }, [gitRef, queryKeys, queryClient]);

  return { loaded, error, isFetching, cancelRereads, refresh };
}
