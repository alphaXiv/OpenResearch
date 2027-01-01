import { useWorkspace } from "@/hooks/useWorkspace";

import { useQuery } from "@tanstack/react-query";

import { useCallback, useEffect, useRef, useState } from "react";

import { m } from "@/paraglide/messages.js";

interface CompiledPdf {
  path: string;
  version: number;
  source: string;
}

export interface LatexCompile {
  engine: string | null | undefined;
  installHint: string | null;
  installCommand: string | null;
  compiling: boolean;
  compiled: CompiledPdf | null;
  stale: boolean;
  log: string | null;
  builtWithErrors: boolean;
  note: string | null;
  error: string | null;
  showPdf: boolean;
  setShowPdf: (showPdf: boolean) => void;
  /** Bumped every time the PDF pane is shown. Toggling away unmounts the
   * viewer, and re-creating it on a URL the browser has already seen can leave
   * it blank — so each show gets a URL that is new. */
  viewNonce: number;
  compile: () => void;
  dismiss: () => void;
}

export function useLatexCompile({
  projectId,
  filePath,
  sessionId,
  enabled,
  autoRun = true,
  revealOnCompile,
  onManualAction,
  ready,
  source,
}: {
  projectId: string;
  filePath: string;
  sessionId?: string;
  enabled: boolean;
  autoRun?: boolean;
  revealOnCompile: boolean;
  onManualAction?: () => void;
  ready: boolean;
  source: string;
}): LatexCompile {
  const { getLatexEngineQuery } = useWorkspace().queries;
  const { call } = useWorkspace();

  const engineQuery = useQuery({ ...getLatexEngineQuery(), enabled, subscribed: enabled });
  const engine = engineQuery.data?.engine ?? (engineQuery.isPending ? undefined : null);
  const installHint = engineQuery.data?.hint ?? null;
  const installCommand = engineQuery.data?.installCommand ?? null;
  const [compiling, setCompiling] = useState(false);
  const [compiled, setCompiled] = useState<CompiledPdf | null>(null);
  const [log, setLog] = useState<string | null>(null);
  const [builtWithErrors, setBuiltWithErrors] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [showPdf, setShowPdf] = useState(false);
  const [viewNonce, setViewNonce] = useState(0);
  const showPdfPane = useCallback((next: boolean) => {
    setShowPdf(next);
    if (next) setViewNonce((n) => n + 1);
  }, []);

  const sourceRef = useRef(source);
  sourceRef.current = source;
  const revealOnCompileRef = useRef(revealOnCompile);
  revealOnCompileRef.current = revealOnCompile;

  // The in-flight guard lives in a ref, not in a setState updater: React
  // double-invokes updaters under StrictMode, so a guard inside one lets two
  // compiles of the same file race each other's aux and output files.
  const compilingRef = useRef(false);
  const autoCompiled = useRef<string | null>(null);
  const compile = useCallback(() => {
    if (compilingRef.current) return;
    autoCompiled.current = filePath;
    compilingRef.current = true;
    setCompiling(true);
    const built = sourceRef.current;
    const reveal = revealOnCompileRef.current;
    setError(null);
    setLog(null);
    setNote(null);
    call("latex.compile", { id: projectId }, { path: filePath, sessionId })
      .then((result) => {
        const { pdfPath } = result;
        if (result.ok && pdfPath) {
          setCompiled((prev) => ({
            path: pdfPath,
            version: (prev?.version ?? 0) + 1,
            source: built,
          }));
          setBuiltWithErrors(result.hadErrors);
          setNote(result.note ?? null);
          if (result.hadErrors) setLog(result.log.trim() || null);
          if (reveal && revealOnCompileRef.current) showPdfPane(true);
          return;
        }
        setCompiled(null);
        setBuiltWithErrors(false);
        setNote(result.note ?? null);
        setShowPdf(false);
        setLog(result.log.trim() || m.latex_no_pdf_or_log());
      })
      .catch((e: unknown) => {
        setCompiled(null);
        setBuiltWithErrors(false);
        setNote(null);
        setShowPdf(false);
        setError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        compilingRef.current = false;
        setCompiling(false);
      });
  }, [call, projectId, filePath, sessionId, showPdfPane]);

  useEffect(() => {
    if (!enabled || !autoRun || !ready || !engine) return;
    if (autoCompiled.current === filePath) return;
    compile();
  }, [enabled, autoRun, ready, engine, filePath, compile]);

  return {
    engine,
    installHint,
    installCommand,
    compiling,
    compiled,
    stale: compiled !== null && compiled.source !== source,
    log,
    builtWithErrors,
    note,
    error,
    showPdf,
    setShowPdf: showPdfPane,
    viewNonce,
    compile: () => {
      onManualAction?.();
      compile();
    },
    dismiss: () => {
      setError(null);
      setLog(null);
    },
  };
}
