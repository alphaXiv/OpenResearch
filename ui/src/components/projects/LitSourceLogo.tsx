import alphaxivSvg from "@/assets/lit-sources/alphaxiv.svg?raw";
import biorxivSvg from "@/assets/lit-sources/biorxiv.svg?raw";
import gigaleanSvg from "@/assets/lit-sources/gigalean.svg?raw";
import openalexSvg from "@/assets/lit-sources/openalex.svg?raw";
import pubmedSvg from "@/assets/lit-sources/pubmed.svg?raw";
import type { LitSource } from "@/utils/chat/worklog/orxCommand";
export { parseOrxLit, type LitSource, type OrxLitCall } from "@/utils/chat/worklog/orxCommand";

export const LIT_SOURCE_NAME: Record<LitSource, string> = {
  alphaxiv: "alphaXiv",
  openalex: "OpenAlex",
  biorxiv: "bioRxiv",
  pubmed: "PubMed",
  gigalean: "GigaLean",
};

const LIT_SOURCE_HTML: Record<LitSource, { __html: string }> = {
  alphaxiv: { __html: alphaxivSvg },
  openalex: { __html: openalexSvg },
  biorxiv: { __html: biorxivSvg },
  pubmed: { __html: pubmedSvg },
  gigalean: { __html: gigaleanSvg },
};

export function LitSourceLogo({
  source,
  size = 16,
  decorative = false,
  framed = true,
  className = "",
}: {
  source: LitSource;
  size?: number;
  decorative?: boolean;
  framed?: boolean;
  className?: string;
}) {
  return (
    <span
      className={`lit-logo flex-none inline-flex items-center justify-center box-border [&_svg]:w-full [&_svg]:h-full [&_svg]:block ${framed ? "p-[1.5px] bg-white rounded-xs shadow-logo" : ""} ${className}`}
      style={{ width: size, height: size }}
      {...(decorative ? { "aria-hidden": true } : { role: "img", "aria-label": LIT_SOURCE_NAME[source] })}
      dangerouslySetInnerHTML={LIT_SOURCE_HTML[source]}
    />
  );
}

function doiFrom(id: string): string | null {
  const s = id.trim().replace(/^https?:\/\/doi\.org\//i, "").replace(/^doi:/i, "");
  const m = /10\.\d+\/[^\s?#]+/.exec(s);
  if (!m) return null;
  return m[0].replace(/[.,)]+$/, "").replace(/v\d+(\.[a-z][a-z-]*)*$/i, "");
}

export function paperUrl(source: LitSource, id: string, output?: string): string {
  if (source === "gigalean") {
    const pinned = /^Formalization: (https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/(?:blob|tree)\/[a-f0-9]{40}(?:\/\S*)?)\s*$/mi.exec(output ?? "")?.[1];
    return pinned ?? "https://gigalean.org/#papers";
  }
  const s = id.trim();
  if (source === "alphaxiv") {
    const last = s.split(/[?#]/)[0].split("/").pop() || s;
    const arxivId = last.replace(/\.(pdf|md)$/i, "");
    return `https://www.alphaxiv.org/abs/${encodeURIComponent(arxivId)}`;
  }
  if (source === "pubmed") {
    const path = s.split(/[?#]/)[0];
    const pmid = /^pmid:/i.test(path) ? path.slice(5).trim() : path.replace(/\/+$/, "").split("/").pop();
    if (pmid && /^\d{1,9}$/.test(pmid)) return `https://pubmed.ncbi.nlm.nih.gov/${pmid}/`;
  }
  const doi = doiFrom(s);
  if (doi) return `https://doi.org/${doi}`;
  if (source === "openalex") {
    const wid = s.split("/").pop() || s;
    return `https://openalex.org/${encodeURIComponent(wid)}`;
  }
  return `https://doi.org/${s}`;
}
