import type { ChatPart } from "@/api/api";

export const CITED_ID = /(?<![\w-])(?:msg_[0-9a-f]{8}|chat_[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})(?![\w-])/g;

export function messageRef(messageId: string): string | undefined {
  const ref = messageId.slice(0, "msg_".length + 8);
  return /^msg_[0-9a-f]{8}$/.test(ref) ? ref : undefined;
}

export const refLabel = (cited: string) => `#${cited.slice("msg_".length)}`;

export function firstLine(text: string): string {
  const line = text.split("\n").find((candidate) => candidate.trim()) ?? "";
  return line
    .replace(/^[\s#>*_-]+/, "")
    .replace(/\*+|__|`/g, "")
    .trim();
}

export const asksForReview = (part: ChatPart) => part.orx?.kind === "other" && part.orx.status === "research_review";
