import { useEffect } from "react";
import { preloadPdf } from "../../host";
import { alphaXivPdfReaderUrl, extractCleanPaperId } from "./paperListModel";

export type PdfPreviewProps = { url: string; name: string; download: boolean; onError: () => void };

let pdfPreviewPromise: Promise<{ default: React.ComponentType<PdfPreviewProps> }> | null = null;

export function loadPdfPreviewModule(): Promise<{ default: React.ComponentType<PdfPreviewProps> }> {
  if (!pdfPreviewPromise) {
    pdfPreviewPromise = preloadPdf().catch(() => {
      pdfPreviewPromise = null;
      return {
        default: function PdfPreviewChunkFallback({ onError }: PdfPreviewProps) {
          useEffect(() => { onError(); }, [onError]);
          return null;
        },
      };
    });
  }
  return pdfPreviewPromise;
}

const PREFETCH_CACHE_MAX = 64;
const prefetchedPaperIds = new Set<string>();

export const normalizeCleanPaperId = (rawId: string): string => {
  const trimmed = rawId.trim();
  return trimmed ? extractCleanPaperId(trimmed) || trimmed.replace(/v\d+$/i, "") : "";
};

export const notePdfAssetUrl = (value: string | undefined): string =>
  value && /^\/__notes\/assets\/asset_[a-z0-9_]+\.pdf$/i.test(value) ? value : "";

export const paperPdfLocalUrl = (cleanId: string): string => `/__notes/paper-pdf?id=${encodeURIComponent(cleanId)}`;
export const paperDirectExportPdfUrl = (cleanId: string): string => `https://export.arxiv.org/pdf/${encodeURIComponent(cleanId)}`;
export const paperArxivHtmlUrl = (cleanId: string): string => `https://arxiv.org/html/${encodeURIComponent(cleanId)}`;
export const paperAlphaXivPdfUrl = (cleanId: string): string => alphaXivPdfReaderUrl(cleanId);

export function prefetchPaperPdf(rawId: string): void {
  if (typeof window === "undefined") return;
  const cleanId = normalizeCleanPaperId(rawId);
  if (!cleanId) return;
  void loadPdfPreviewModule().catch(() => {});
  if (prefetchedPaperIds.has(cleanId)) {
    prefetchedPaperIds.delete(cleanId);
    prefetchedPaperIds.add(cleanId);
    return;
  }
  if (prefetchedPaperIds.size >= PREFETCH_CACHE_MAX) {
    const oldest = prefetchedPaperIds.values().next().value;
    if (oldest !== undefined) prefetchedPaperIds.delete(oldest);
  }
  prefetchedPaperIds.add(cleanId);
  void fetch(`${paperPdfLocalUrl(cleanId)}&warm=1`, { priority: "low" } as RequestInit).catch(() => {
    prefetchedPaperIds.delete(cleanId);
  });
}
