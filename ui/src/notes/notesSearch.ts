import { extractBlockShortPreview } from "./blockActionHelpers.ts";
import type { KnowledgeNote, NoteBlockLike } from "./notesStore.ts";

export interface RankedNoteSearchHit {
  note: KnowledgeNote;
  score: number;
  matchedBlockId: string | null;
  matchField: "title" | "tag" | "prop" | "block" | "recent" | "semantic" | "hybrid";
  snippet: string | null;
}

export interface OmniVaultSearchHit {
  noteId: string;
  matchedBlockId: string | null;
  similarity: number;
  snippet: string | null;
}

const CJK_RUN_RE = /[\u4e00-\u9fff]+/g;
const LATIN_WORD_RE = /[a-z0-9_#-]+/gi;

let cachedZhSegmenter: Intl.Segmenter | null | undefined;
function getZhSegmenter(): Intl.Segmenter | null {
  if (cachedZhSegmenter !== undefined) return cachedZhSegmenter;
  try {
    cachedZhSegmenter =
      typeof Intl !== "undefined" && typeof Intl.Segmenter === "function"
        ? new Intl.Segmenter("zh-CN", { granularity: "word" })
        : null;
  } catch {
    cachedZhSegmenter = null;
  }
  return cachedZhSegmenter;
}

/**
 * CJK-aware search query tokenizer: uses `Intl.Segmenter("zh-CN")` when available
 * plus CJK bigrams & ASCII tokens so Chinese compound phrases match accurately.
 */
export function tokenizeSearchQuery(rawQuery: string): string[] {
  const q = rawQuery.trim().toLowerCase();
  if (!q) return [];
  const tokens = new Set<string>();
  const seg = getZhSegmenter();
  if (seg) {
    for (const part of seg.segment(q)) {
      if (part.isWordLike) {
        const w = part.segment.trim();
        if (w) tokens.add(w);
      }
    }
  }
  for (const m of q.match(LATIN_WORD_RE) ?? []) {
    tokens.add(m);
  }
  for (const run of q.match(CJK_RUN_RE) ?? []) {
    if (run.length <= 2) {
      tokens.add(run);
    } else {
      for (let i = 0; i < run.length - 1; i += 1) {
        tokens.add(run.slice(i, i + 2));
      }
    }
  }
  return Array.from(tokens).filter(Boolean);
}

interface BlockSearchText {
  blockId: string;
  text: string;
  low: string;
}

interface CachedBlockSearchNode {
  id: string | undefined;
  type: string | undefined;
  propsRef: Record<string, unknown> | undefined;
  contentRef: unknown;
  childrenRef: NoteBlockLike[] | undefined;
  self: BlockSearchText | null;
  subtree: BlockSearchText[];
}

interface BlocksSearchDoc {
  blocks: BlockSearchText[];
  joinedLow: string;
}

const EMPTY_BLOCKS: readonly NoteBlockLike[] = [];
const perBlockSearchCache = new WeakMap<NoteBlockLike, CachedBlockSearchNode>();
const blocksSearchCache = new WeakMap<readonly NoteBlockLike[], BlocksSearchDoc>();

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isUnknownArray(value: unknown): value is unknown[] {
  return Array.isArray(value);
}

function asStr(value: unknown): string {
  return typeof value === "string" ? value : "";
}

function extractInlineSearchText(content: unknown): string {
  if (typeof content === "string") return content;
  if (!isUnknownArray(content)) return "";
  const parts: string[] = [];
  for (const item of content) {
    if (!isRecord(item)) continue;
    if (item.type === "text" && typeof item.text === "string") {
      parts.push(item.text);
    } else if (item.type === "link") {
      const label = extractInlineSearchText(item.content);
      parts.push(label || (typeof item.href === "string" ? item.href : ""));
    } else if (item.type === "inlineMath" && isRecord(item.props)) {
      const latex = asStr(item.props.latex);
      if (latex) parts.push(latex);
    } else if (item.type === "paperCitation" && isRecord(item.props)) {
      const p = item.props;
      const s = [p.label, p.title, p.paperId].filter((x): x is string => typeof x === "string" && x.length > 0).join(" ");
      if (s) parts.push(s);
    } else if (item.type === "noteLink" && isRecord(item.props)) {
      const p = item.props;
      const label = asStr(p.display) || asStr(p.raw) || asStr(p.alias) || asStr(p.title) || asStr(p.noteId);
      const anchorStr = asStr(p.anchor);
      const anchor = anchorStr ? `#${anchorStr}` : "";
      if (label) parts.push(`${label}${anchor}`);
    } else if (typeof item.text === "string") {
      parts.push(item.text);
    } else if (Array.isArray(item.content)) {
      parts.push(extractInlineSearchText(item.content));
    }
  }
  return parts.join("");
}

function extractBlockSearchText(block: NoteBlockLike): string {
  const inline = extractInlineSearchText(block.content).replace(/\s+/g, " ").trim();
  if (inline) return inline;
  const p = block.props;
  if (!p || typeof p !== "object") return "";
  switch (block.type) {
    case "math":
      return typeof p.latex === "string" ? p.latex.replace(/\s+/g, " ").trim() : "";
    case "paperCard":
      return [p.title, p.paperId, p.authors, p.userNote]
        .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
        .map((x) => x.trim())
        .join(" ");
    case "chatEmbed":
      return [p.customTitle, p.title, p.sessionId]
        .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
        .map((x) => x.trim())
        .join(" ");
    case "mediaAsset":
      return [p.caption, p.name, p.summary, p.sourceLabel]
        .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
        .map((x) => x.trim())
        .join(" ");
    case "webClip":
      return [p.title, p.summary, p.url]
        .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
        .map((x) => x.trim())
        .join(" ");
    case "widget":
      return extractWidgetSearchText(p);
    case "image":
      return [p.caption, p.name]
        .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
        .map((x) => x.trim())
        .join(" ");
    default:
      return "";
  }
}

function collectNestedBlockTexts(blocks: unknown, out: string[], maxItems = 40): void {
  if (!isUnknownArray(blocks) || out.length >= maxItems) return;
  for (const raw of blocks) {
    if (!isRecord(raw) || out.length >= maxItems) break;
    const inline = extractInlineSearchText(raw.content).replace(/\s+/g, " ").trim();
    if (inline) out.push(inline);
    if (Array.isArray(raw.children) && raw.children.length > 0) {
      collectNestedBlockTexts(raw.children, out, maxItems);
    }
  }
}

export function extractWidgetSearchText(p: Record<string, unknown>): string {
  const header = [p.title, p.caption, p.componentId]
    .filter((x): x is string => typeof x === "string" && x.trim().length > 0)
    .map((x) => x.trim());
  const rawJson = typeof p.propsJson === "string" ? p.propsJson : "";
  if (!rawJson) return header.join(" ");
  let parsed: Record<string, unknown> | null = null;
  try {
    const obj: unknown = JSON.parse(rawJson);
    parsed = isRecord(obj) ? obj : null;
  } catch {
    return header.join(" ");
  }
  if (!parsed) return header.join(" ");

  const parts = [...header];
  const compId = typeof p.componentId === "string" ? p.componentId : "";
  if (compId === "bug-ledger" && isUnknownArray(parsed.issues)) {
    for (const raw of parsed.issues.slice(0, 120)) {
      if (!isRecord(raw)) continue;
      const iss = raw;
      for (const k of ["title", "status", "priority", "report"] as const) {
        if (typeof iss[k] === "string" && iss[k].trim()) parts.push(iss[k].trim());
      }
      if (Array.isArray(iss.tags)) {
        for (const tag of iss.tags) {
          if (typeof tag === "string" && tag.trim()) parts.push(tag.trim());
        }
      }
      collectNestedBlockTexts(iss.bodyBlocks, parts, parts.length + 12);
    }
    return parts.join(" ");
  }
  if (compId === "paper-list" && isUnknownArray(parsed.items)) {
    for (const raw of parsed.items.slice(0, 120)) {
      if (!isRecord(raw)) continue;
      const item = raw;
      for (const k of ["title", "paperId", "authors", "status", "scratchpad"] as const) {
        if (typeof item[k] === "string" && item[k].trim()) parts.push(item[k].trim());
      }
      if (Array.isArray(item.tags)) {
        for (const tag of item.tags) {
          if (typeof tag === "string" && tag.trim()) parts.push(tag.trim());
        }
      }
      collectNestedBlockTexts(item.bodyBlocks, parts, parts.length + 12);
    }
    return parts.join(" ");
  }
  const walkGeneric = (val: unknown, depth: number) => {
    if (depth > 4 || parts.length >= 160 || val == null) return;
    if (typeof val === "string") {
      const s = val.replace(/\s+/g, " ").trim();
      if (s && s.length <= 400 && !s.startsWith("data:")) parts.push(s);
      return;
    }
    if (Array.isArray(val)) {
      for (const item of val.slice(0, 60)) walkGeneric(item, depth + 1);
      return;
    }
    if (isRecord(val)) {
      for (const [k, v] of Object.entries(val)) {
        if (k === "id" || k === "parentId" || k === "createdAt" || k === "updatedAt") continue;
        walkGeneric(v, depth + 1);
      }
    }
  };
  walkGeneric(parsed, 0);
  return parts.join(" ");
}

export function extractSingleBlockPlainText(block: NoteBlockLike): string {
  return extractBlockSearchText(block);
}

function blockSearchSubtree(block: NoteBlockLike): BlockSearchText[] {
  const hit = perBlockSearchCache.get(block);
  if (
    hit &&
    hit.id === block.id &&
    hit.type === block.type &&
    hit.propsRef === block.props &&
    hit.contentRef === block.content &&
    hit.childrenRef === block.children
  ) {
    return hit.subtree;
  }
  const text = extractBlockSearchText(block);
  const self = text && block.id ? { blockId: block.id, text, low: text.toLowerCase() } : null;
  let subtree: BlockSearchText[];
  if (Array.isArray(block.children) && block.children.length > 0) {
    subtree = self ? [self] : [];
    for (const child of block.children) {
      subtree.push(...blockSearchSubtree(child));
    }
  } else {
    subtree = self ? [self] : [];
  }
  perBlockSearchCache.set(block, {
    id: block.id,
    type: block.type,
    propsRef: block.props,
    contentRef: block.content,
    childrenRef: block.children,
    self,
    subtree,
  });
  return subtree;
}

function blocksSearchDoc(blocks: readonly NoteBlockLike[]): BlocksSearchDoc {
  let doc = blocksSearchCache.get(blocks);
  if (!doc) {
    const list: BlockSearchText[] = [];
    for (const b of blocks) {
      list.push(...blockSearchSubtree(b));
    }
    doc = { blocks: list, joinedLow: list.map((b) => b.low).join(" ") };
    blocksSearchCache.set(blocks, doc);
  }
  return doc;
}

/** Snippet around the match, so hits past the first 120 chars still show their context. */
function matchSnippet(text: string, matchIndex: number, len = 120): string {
  if (matchIndex <= 40 || text.length <= len) return text.slice(0, len);
  const start = Math.min(matchIndex - 30, text.length - len + 1);
  return `…${text.slice(start, start + len - 1)}`;
}

/**
 * Ranked multi-field search with CJK tokenization, exact/prefix title boosting,
 * database property matching, recency decay, and exact `matchedBlockId` jump target.
 */
export function searchNotesRanked(
  notes: readonly KnowledgeNote[],
  rawQuery: string,
  opts?: {
    limit?: number;
    tagFilter?: string | null;
    includeDeleted?: boolean;
    now?: number;
  },
): RankedNoteSearchHit[] {
  const now = opts?.now ?? Date.now();
  const limit = opts?.limit ?? 30;
  const q = rawQuery.trim().toLowerCase();
  const tokens = tokenizeSearchQuery(q);
  const candidates = notes.filter((n) => {
    if (!opts?.includeDeleted && n.deletedAt) return false;
    if (opts?.tagFilter && !(n.tags ?? []).includes(opts.tagFilter)) return false;
    return true;
  });

  if (!q) {
    return [...candidates]
      .sort((a, b) => (b.pinned ? 1 : 0) - (a.pinned ? 1 : 0) || b.updatedAt - a.updatedAt)
      .slice(0, limit)
      .map((note) => ({
        note,
        score: note.pinned ? 2 : 1,
        matchedBlockId: null,
        matchField: "recent" as const,
        snippet: note.blocks[0] ? extractBlockShortPreview(note.blocks[0], 72) : null,
      }));
  }

  const hits: RankedNoteSearchHit[] = [];
  for (const note of candidates) {
    const titleLow = (note.title || "未命名笔记").toLowerCase();
    const tagsLow = (note.tags ?? []).map((t) => t.toLowerCase());
    const propText = note.props
      ? Object.values(note.props)
          .filter((v) => v !== null && v !== undefined && v !== "")
          .map(String)
          .join(" ")
          .toLowerCase()
      : "";

    let score = 0;
    let matchField: RankedNoteSearchHit["matchField"] = "block";
    let matchedBlockId: string | null = null;
    let snippet: string | null = null;

    // 1. Direct phrase match (highest weight)
    if (titleLow === q) {
      score += 120;
      matchField = "title";
    } else if (titleLow.startsWith(q)) {
      score += 85;
      matchField = "title";
    } else if (titleLow.includes(q)) {
      score += 60;
      matchField = "title";
    }

    if (tagsLow.some((t) => t.includes(q))) {
      score += 36;
      if (score <= 36) matchField = "tag";
      snippet = `#${(note.tags ?? []).join(" #")}`;
    }

    if (propText.includes(q)) {
      score += 28;
      if (matchField === "block") matchField = "prop";
    }

    // 2. Block-level search (returns exact blockId for jump-to-block!)
    const doc = blocksSearchDoc(Array.isArray(note.blocks) ? note.blocks : EMPTY_BLOCKS);
    const blockSnippets = doc.blocks;

    for (const bs of blockSnippets) {
      const at = bs.low.indexOf(q);
      if (at !== -1) {
        score += 34;
        matchedBlockId = bs.blockId;
        snippet = matchSnippet(bs.text, at);
        break;
      }
    }

    // 3. Multi-token CJK/ASCII partial coverage scoring
    if (tokens.length > 1) {
      let matchedTokens = 0;
      const joinedDoc = `${titleLow} ${tagsLow.join(" ")} ${propText} ${doc.joinedLow}`;
      for (const tok of tokens) {
        if (titleLow.includes(tok)) {
          score += 14;
          matchedTokens += 1;
        } else if (joinedDoc.includes(tok)) {
          score += 6;
          matchedTokens += 1;
        }
      }
      if (matchedTokens === tokens.length) {
        score += 18;
      }
      if (!matchedBlockId && matchedTokens > 0) {
        for (const b of blockSnippets) {
          const tok = tokens.find((t) => b.low.includes(t));
          if (tok) {
            matchedBlockId = b.blockId;
            snippet = matchSnippet(b.text, b.low.indexOf(tok));
            break;
          }
        }
      }
    }

    if (score <= 0) continue;

    // Recency boost (up to +10 for notes edited within 7 days) + pinned bonus
    const ageDays = Math.max(0, (now - (note.updatedAt || 0)) / 86_400_000);
    const recencyBoost = Math.max(0, 10 - ageDays * 1.2);
    score += recencyBoost + (note.pinned ? 4 : 0);

    hits.push({
      note,
      score,
      matchedBlockId,
      matchField,
      snippet: snippet ?? (blockSnippets[0]?.text.slice(0, 100) ?? null),
    });
  }

  hits.sort((a, b) => b.score - a.score || b.note.updatedAt - a.note.updatedAt);
  return hits.slice(0, limit);
}

const OMNI_RRF_K = 60;

/**
 * Reciprocal Rank Fusion (RRF) blending synchronous lexical `searchNotesRanked` hits
 * with local `WeMM-Embedding-Omni-0.9B` 1024-d multimodal semantic recall.
 */
export function mergeNotesWithOmniHits(
  notes: readonly KnowledgeNote[],
  rawQuery: string,
  omniHits: readonly OmniVaultSearchHit[] | undefined,
  opts?: {
    limit?: number;
    tagFilter?: string | null;
    includeDeleted?: boolean;
    now?: number;
  },
): RankedNoteSearchHit[] {
  const limit = opts?.limit ?? 30;
  const lexical = searchNotesRanked(notes, rawQuery, { ...opts, limit: Math.max(limit * 2, 40) });
  const q = rawQuery.trim();
  if (!q || !omniHits || omniHits.length === 0) {
    return lexical.slice(0, limit);
  }

  const allowedNotes = new Map<string, KnowledgeNote>();
  for (const n of notes) {
    if (!opts?.includeDeleted && n.deletedAt) continue;
    if (opts?.tagFilter && !(n.tags ?? []).includes(opts.tagFilter)) continue;
    allowedNotes.set(n.id, n);
  }

  const lexById = new Map<string, { hit: RankedNoteSearchHit; rank: number }>();
  lexical.forEach((hit, idx) => {
    lexById.set(hit.note.id, { hit, rank: idx + 1 });
  });

  const omniById = new Map<string, { hit: OmniVaultSearchHit; rank: number }>();
  let omniRank = 0;
  for (const oh of omniHits) {
    if (!allowedNotes.has(oh.noteId) || omniById.has(oh.noteId)) continue;
    omniRank += 1;
    omniById.set(oh.noteId, { hit: oh, rank: omniRank });
  }

  if (omniById.size === 0) return lexical.slice(0, limit);

  const candidateIds = new Set<string>([...lexById.keys(), ...omniById.keys()]);
  const fused: Array<{ rrf: number; hit: RankedNoteSearchHit }> = [];

  for (const id of candidateIds) {
    const note = allowedNotes.get(id);
    if (!note) continue;
    const lex = lexById.get(id);
    const sem = omniById.get(id);
    const lexRrf = lex ? 1.15 / (OMNI_RRF_K + lex.rank) : 0;
    const semRrf = sem ? 1.0 / (OMNI_RRF_K + sem.rank) : 0;
    const rrf = lexRrf + semRrf;

    if (lex && sem) {
      fused.push({
        rrf,
        hit: {
          note,
          score: Math.round((lex.hit.score + sem.hit.similarity * 60) * 10) / 10,
          matchedBlockId: lex.hit.matchedBlockId ?? sem.hit.matchedBlockId,
          matchField: lex.hit.matchField === "title" ? "title" : "hybrid",
          snippet: lex.hit.snippet ?? sem.hit.snippet,
        },
      });
    } else if (lex) {
      fused.push({ rrf, hit: lex.hit });
    } else if (sem) {
      fused.push({
        rrf,
        hit: {
          note,
          score: Math.round(sem.hit.similarity * 1000) / 10,
          matchedBlockId: sem.hit.matchedBlockId,
          matchField: "semantic",
          snippet: sem.hit.snippet,
        },
      });
    }
  }

  fused.sort(
    (a, b) =>
      b.rrf - a.rrf ||
      b.hit.score - a.hit.score ||
      (b.hit.note.updatedAt || 0) - (a.hit.note.updatedAt || 0),
  );
  return fused.slice(0, limit).map((f) => f.hit);
}
