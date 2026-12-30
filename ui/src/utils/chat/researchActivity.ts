import type { MetricSummary } from "@/api/api.gen";
import type { LitSource } from "@/utils/chat/worklog/orxCommand";

export interface PaperMeta {
  title?: string;
  authors?: string[];
  year?: number;
}

const DISCOVERED_PAPER = /"id":\s*"((?:[^"\\]|\\.)*)",\s*"title":\s*"((?:[^"\\]|\\.)*)"/g;

function jsonString(escaped: string): string | undefined {
  try {
    const value: unknown = JSON.parse(`"${escaped}"`);
    return typeof value === "string" ? value : undefined;
  } catch {
    return undefined;
  }
}

export function discoveredPapers(outputs: string[]): Map<string, PaperMeta> {
  const papers = new Map<string, PaperMeta>();
  for (const output of outputs) {
    for (const match of output.matchAll(DISCOVERED_PAPER)) {
      const id = jsonString(match[1]);
      const title = jsonString(match[2]);
      if (!id || !title || papers.has(id)) continue;
      const rest = output.slice(match.index + match[0].length, match.index + match[0].length + 20_000);
      const next = rest.search(/"id":\s*"/);
      const year = /"publicationDate":\s*"(\d{4})/.exec(next < 0 ? rest : rest.slice(0, next))?.[1];
      papers.set(id, { title: title.replace(/\s+/g, " ").trim(), year: year ? Number(year) : undefined });
    }
  }
  return papers;
}

export function paperHeader(output: string): PaperMeta | null {
  const [heading, ...rest] = output.split(/\r?\n/, 4);
  if (!heading.startsWith("# ")) return null;
  const dated = (line: string) => /^\d{4}\b/.test(line);
  const byline = rest[0] && !dated(rest[0]) && !/^[A-Z][A-Za-z]*:\s/.test(rest[0]) ? rest[0] : null;
  const date = rest.find(dated);
  return {
    title: heading.slice(2).trim(),
    authors: byline?.replace(/,\s*… \(\+\d+ more\)$/, "").split(byline.includes(";") ? /;\s*/ : /,\s*/).filter(Boolean),
    year: date ? Number(date.slice(0, 4)) : undefined,
  };
}

export function familyName(name: string): string {
  const comma = name.indexOf(",");
  return comma === -1 ? name.trim().split(/\s+/).at(-1) ?? name : name.slice(0, comma).trim();
}

export function headlineMetric(metrics: MetricSummary[]): MetricSummary | null {
  const score = (name: string) =>
    (/(?:^|[/_.\s-])(?:val|valid|validation|eval|test)(?:[/_.\s-]|$)/i.test(name) ? 2 : 0)
    + (/loss|bpb|perplexity|ppl|error/i.test(name) ? 1 : 0);
  return metrics.filter((metric) => metric.series.length > 1)
    .reduce<MetricSummary | null>((best, metric) => (best === null || score(metric.name) > score(best.name) ? metric : best), null);
}

export interface CitedPaper {
  source: LitSource;
  id: string;
  pages: number[];
  read: boolean;
  output?: string;
}

const PAPER_LINK = /https?:\/\/(?:www\.)?(alphaxiv\.org|arxiv\.org|doi\.org|openalex\.org|pubmed\.ncbi\.nlm\.nih\.gov)\/([^\s)<>\]"']+)/gi;

function linkedPaper(host: string, path: string): { source: LitSource; id: string; page?: number } | null {
  const [route, query = ""] = path.split("?");
  const page = Number(/(?:^|&)page=(\d+)/.exec(query)?.[1]) || undefined;
  switch (host.toLowerCase()) {
    case "alphaxiv.org":
    case "arxiv.org": {
      const id = /^(?:abs|pdf|overview)\/([^/#]+)/.exec(route)?.[1]?.replace(/\.(?:pdf|md)$/i, "").replace(/v\d+$/, "");
      return id ? { source: "alphaxiv", id, page } : null;
    }
    case "doi.org": {
      let doi: string;
      try {
        doi = decodeURIComponent(route.split("#")[0]).replace(/[.,]+$/, "");
      } catch {
        return null;
      }
      return /^10\.\d+\//.test(doi) ? { source: doi.startsWith("10.1101/") ? "biorxiv" : "openalex", id: doi } : null;
    }
    case "openalex.org": {
      const id = /^(?:works\/)?(W\d+)/i.exec(route)?.[1];
      return id ? { source: "openalex", id } : null;
    }
    default: {
      const id = /^(\d{1,9})\/?$/.exec(route)?.[1];
      return id ? { source: "pubmed", id } : null;
    }
  }
}

export function linkedPapers(markdown: string): Array<Omit<CitedPaper, "read" | "output">> {
  const papers = new Map<string, Omit<CitedPaper, "read" | "output">>();
  for (const match of markdown.matchAll(PAPER_LINK)) {
    const paper = linkedPaper(match[1], match[2]);
    if (!paper) continue;
    const key = paperKey(paper.source, paper.id);
    const cited = papers.get(key) ?? { source: paper.source, id: paper.id, pages: [] };
    if (paper.page && !cited.pages.includes(paper.page)) cited.pages.push(paper.page);
    papers.set(key, cited);
  }
  return [...papers.values()];
}

export function paperKey(source: LitSource, id: string): string {
  const linked = linkedPapers(id.trim()).at(0);
  const [paperSource, paperId] = linked ? [linked.source, linked.id] : [source, id];
  const bare = paperId.trim().toLowerCase().replace(/^(?:doi|arxiv|pmid):/, "");
  return paperSource === "alphaxiv" ? `arxiv:${bare.replace(/v\d+$/, "")}` : `work:${bare}`;
}
