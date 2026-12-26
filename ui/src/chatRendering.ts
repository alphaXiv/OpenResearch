import type { ChatMessage, ChatPart } from "./api";
import { LOCAL_ERROR_PART_ID } from "./queries/chatState.ts";

export function isParentUpdate(part: ChatPart): boolean {
  return part.tool?.toLowerCase() === "subagenthandback" || part.tool === "subagent" && part.state?.input?.kind === "interacted"
    && part.id.includes(":") && !part.children?.length;
}

export function parentUpdateText(part: ChatPart): string | null {
  const message = part.state?.input?.message;
  return isParentUpdate(part) && typeof message === "string" && message.trim() ? message : null;
}

export function agentThreadIds(part: ChatPart): string[] {
  const ids = part.state?.input?.agentThreadIds;
  return Array.isArray(ids) ? ids.filter((id: unknown): id is string => typeof id === "string") : [];
}

export function agentStatuses(messages: ChatMessage[], ids: string[]) {
  const wanted = new Set(ids);
  const first = new Map<string, ChatPart>();
  const threads = new Map<string, { order: number; running: boolean }>();
  const events: ChatPart[] = [];
  const lengths = new Set<number>();
  function visit(parts: ChatPart[]) {
    for (const part of parts) {
      if (wanted.delete(part.id)) {
        first.set(part.id, part);
        if (!isParentUpdate(part)) {
          for (const id of agentThreadIds(part)) {
            lengths.add(id.length);
            threads.set(id, { order: -1, running: false });
          }
        }
      }
      if (part.state?.input?.agentThreadIds || part.children?.length) events.push(part);
      if (part.children) visit(part.children);
    }
  }
  for (const message of messages) visit(message.parts);
  function record(id: string, part: ChatPart, order: number) {
    const thread = threads.get(id);
    if (!thread) return;
    thread.order = order;
    thread.running ||= part.state?.status === "running";
  }
  if (threads.size) events.forEach((part, order) => {
    for (const id of agentThreadIds(part)) record(id, part, order);
    for (const { id } of part.children ?? []) {
      for (let i = id.indexOf(":"); i >= 0; i = id.indexOf(":", i + 1)) {
        if (lengths.has(i)) record(id.slice(0, i), part, order);
      }
    }
  });
  return (partId: string) => {
    const part = first.get(partId);
    if (!part || isParentUpdate(part)) return part?.state?.status;
    let last = -1;
    let running = false;
    for (const id of agentThreadIds(part)) {
      const thread = threads.get(id);
      if (!thread) continue;
      running ||= thread.running;
      last = Math.max(last, thread.order);
    }
    const latest = events[last] ?? part;
    return latest.state && running ? "running" : latest.state?.status;
  };
}

export function agentTranscript(messages: ChatMessage[], eventId: string): ChatPart | null {
  const events: ChatPart[] = [];
  function collect(parts: ChatPart[]) {
    for (const part of parts) {
      events.push(part);
      if (part.children) collect(part.children);
    }
  }
  for (const message of messages) collect(message.parts);
  const selected = events.find((part) => part.id === eventId);
  if (!selected) return null;
  if (isParentUpdate(selected)) return selected;
  const targets = agentThreadIds(selected);
  if (targets.length === 0) return selected;
  const belongsToAgent = (part: ChatPart) => targets.some((id) => part.id.startsWith(`${id}:`));
  const related = events.filter((part) => part === selected
    || agentThreadIds(part).some((id) => targets.includes(id))
    || part.children?.some(belongsToAgent));
  const children = new Map<string, ChatPart>();
  for (const event of related) {
    for (const child of event.children ?? []) {
      if (belongsToAgent(child)) children.set(child.id, child);
    }
  }
  const latest = related.at(-1) ?? selected;
  return {
    ...selected,
    state: latest.state && {
      ...latest.state,
      status: related.some((event) => event.state?.status === "running") ? "running" : latest.state.status,
    },
    children: [...children.values()],
  };
}

export function ownTranscript(part: ChatPart | null | undefined): { native: unknown; opencode: string | null } {
  return {
    native: part?.state?.input?.nativeTranscript ?? null,
    opencode: part?.state?.output?.match(/\(sessionID: (ses_\w+)\)/)?.[1] ?? null,
  };
}

export function hasPendingInput(messages: ChatMessage[], busy: boolean): boolean {
  return messages.some((message) => message.parts.some((part) => {
    const { prompt } = part;
    return part.type === "prompt" && prompt && !prompt.resolved
      && (prompt.nativeId ? busy : prompt.kind === "question");
  }));
}

export interface QuestionReplies {
  textById: ReadonlyMap<string, string>;
  questionById: ReadonlyMap<string, string>;
  prompts: ReadonlySet<string>;
}

export function questionReplies(messages: ChatMessage[]): QuestionReplies {
  const textById = new Map<string, string>();
  const questionById = new Map<string, string>();
  const prompts = new Set<string>();
  const pending = new Map<string, { id: string; answer: string; question: string }>();
  const answeredBy = new Map<string, string>();
  const originalQuestions = new Map<string, string>();
  for (const part of messages.flatMap((message) => message.parts)) {
    const questions = part.type === "tool" && part.state?.input?.questions;
    if (!Array.isArray(questions)) continue;
    const items: unknown[] = questions;
    for (const question of items) {
      if (question && typeof question === "object" && "header" in question && typeof question.header === "string"
        && "question" in question && typeof question.question === "string") {
        originalQuestions.set(`${question.header}\n\n${question.question}`, question.question);
      }
    }
  }
  const matchReply = (id: string, text: string) => {
    const reply = pending.get(text);
    if (!reply) return;
    textById.set(id, reply.answer);
    questionById.set(id, reply.question);
    prompts.add(reply.id);
    pending.delete(text);
  };
  for (const message of messages) {
    if (message.role === "user") {
      matchReply(message.id, message.parts.filter((part) => part.type === "text").map((part) => part.text ?? "").join("\n"));
      continue;
    }
    for (const part of message.parts) {
      const { prompt } = part;
      if (prompt?.kind === "question" && prompt.question) {
        questionById.set(part.id, originalQuestions.get(prompt.question) ?? prompt.question);
      }
      if (part.type === "prompt" && prompt?.resolved && prompt.nativeId && prompt.answeredBy) {
        answeredBy.set(prompt.answeredBy, part.id);
      } else if (part.type === "prompt" && prompt?.kind === "question" && prompt.resolved && !prompt.nativeId && prompt.question) {
        const answer = [(prompt.answers ?? []).join(", "), prompt.note].filter(Boolean).join("\n\n");
        if (answer) pending.set(`In response to: ${prompt.question}\n\n${answer}`, { id: part.id, answer, question: prompt.question });
      } else if (part.type === "steer" && part.orx?.from && answeredBy.has(part.orx.from)) {
        prompts.add(answeredBy.get(part.orx.from)!);
        answeredBy.delete(part.orx.from);
      } else if (part.type === "steer" && part.text) {
        matchReply(part.id, part.text);
      }
    }
  }
  return { textById, questionById, prompts };
}

const questionsInTurn = new WeakMap<ChatMessage, { cards: ChatMessage[]; message: ChatMessage }>();

export function questionsInPlace(messages: ChatMessage[]): ChatMessage[] {
  const toolOwners = new Map<string, ChatMessage>();
  const cardsByTool = new Map<string, ChatMessage[]>();
  const cardsByTurn = new Map<ChatMessage, ChatMessage[]>();
  for (const message of messages) {
    for (const part of message.parts) {
      if (part.type === "tool") toolOwners.set(part.id, message);
    }
  }
  for (const message of messages) {
    const only = message.parts.length === 1 ? message.parts[0] : undefined;
    const isCard = only?.prompt?.kind === "question" && only.id.startsWith("perm_");
    const cardId = isCard ? only.id.slice("perm_".length) : "";
    const toolId = toolOwners.has(cardId) ? cardId : cardId.replace(/_\d+$/, "");
    const turn = isCard ? toolOwners.get(toolId) : undefined;
    if (turn) {
      cardsByTool.set(toolId, [...(cardsByTool.get(toolId) ?? []), message]);
      cardsByTurn.set(turn, [...(cardsByTurn.get(turn) ?? []), message]);
    }
  }
  if (cardsByTurn.size === 0) return messages;

  const folded = new Set([...cardsByTurn.values()].flat());
  return messages.flatMap((message) => {
    if (folded.has(message)) return [];
    const cards = cardsByTurn.get(message);
    if (!cards) return [message];
    const cached = questionsInTurn.get(message);
    if (cached?.cards.length === cards.length && cached.cards.every((card, index) => card === cards[index])) return [cached.message];
    const parts = message.parts.flatMap((part) => {
      const asked = part.type === "tool" ? cardsByTool.get(part.id) : undefined;
      return asked ? asked.map((card) => card.parts[0]) : [part];
    });
    const turn = { ...message, parts };
    questionsInTurn.set(message, { cards, message: turn });
    return [turn];
  });
}

export function partIsVisible(part: ChatPart, activePermissionId?: string | null): boolean {
  if (part.type === "tool" && part.tool?.toLowerCase() === "interrupted") return false;
  if (part.type === "prompt") {
    if (!part.prompt) return false;
    if (part.prompt.kind === "env") return Boolean(part.prompt.resolved);
    if (part.prompt.kind === "permission") {
      if (part.prompt.resolved) return false;
      if (activePermissionId !== undefined) return part.id === activePermissionId;
    }
    return true;
  }
  if (part.type === "reasoning") return false;
  if (part.type === "text") return Boolean(part.text) || Boolean(part.orx);
  return true;
}

export function isTurnStatusPart(part: ChatPart): boolean {
  return part.id === "turn-retry" || part.id === "turn-recovery";
}

export function withoutDuplicateTurnError(parts: ChatPart[], turnStatus: ChatPart | undefined): ChatPart[] {
  const last = parts.at(-1);
  return turnStatus?.id === "turn-recovery" && last?.type === "tool" && (last.tool === "error" || last.tool === "api_error")
    && last.state?.error && last.state.error === turnStatus.state?.error ? parts.slice(0, -1) : parts;
}

export function splitResponseTurn(message: ChatMessage) {
  const usageLimit = message.parts.find((part) => part.type === "tool" && isUsageLimitPart(part));
  const turnStatus = message.parts.find(isTurnStatusPart) ?? usageLimit;
  const turnParts = message.parts.filter((part) => part !== turnStatus && !(usageLimit && isUsageLimitPart(part)));
  const regularParts = withoutDuplicateTurnError(turnParts, turnStatus);
  return {
    message: { ...message, parts: regularParts },
    turnStatus,
    usageLimit,
    temporaryApiError: regularParts.length < turnParts.length && turnParts.at(-1)?.tool === "api_error",
  };
}

export function partsTailToolId(parts: ChatPart[]): string | null {
  for (let index = parts.length - 1; index >= 0; index--) {
    const part = parts[index];
    if (part.type === "steer" || isTurnStatusPart(part) || !partIsVisible(part)) continue;
    if (part.type !== "tool" || part.state?.status === "error") return null;
    return part.id;
  }
  return null;
}

export function streamTailTool(messages: ChatMessage[]): { messageId: string; toolId: string } | null {
  const message = messages.at(-1);
  if (message?.role !== "assistant") return null;
  const toolId = partsTailToolId(message.parts);
  return toolId ? { messageId: message.id, toolId } : null;
}

export function streamTailIsText(messages: ChatMessage[]): boolean {
  const message = messages.at(-1);
  if (message?.role !== "assistant") return false;
  for (let index = message.parts.length - 1; index >= 0; index--) {
    const part = message.parts[index];
    if (part.type === "steer" || isTurnStatusPart(part)) continue;
    return part.type === "text" && Boolean(part.text);
  }
  return false;
}

function finalAnswerIndex(parts: ChatPart[], streaming: boolean): number {
  let finalIndex = parts.findIndex((part) => part.type === "text" && part.phase === "final_answer" && (streaming || partIsVisible(part)));
  if (finalIndex < 0 && !streaming && !parts.some((part) => part.phase)) {
    for (let index = parts.length - 1; index >= 0; index--) {
      const part = parts[index];
      if (part.type === "reasoning") continue;
      if (part.type !== "text") break;
      if (part.text) finalIndex = index;
    }
  }
  return finalIndex;
}

export function splitTurnParts(parts: ChatPart[], streaming: boolean): { work: ChatPart[]; answer: ChatPart[] } {
  if (parts.some((part) => part.type === "prompt" && !part.prompt?.resolved)) {
    return { work: [], answer: parts };
  }
  const finalIndex = finalAnswerIndex(parts, streaming);
  return finalIndex < 0 || (!streaming && !parts.slice(finalIndex).some((part) => partIsVisible(part))) || !parts.slice(0, finalIndex).some((part) => partIsVisible(part))
    ? { work: [], answer: parts }
    : { work: parts.slice(0, finalIndex), answer: parts.slice(finalIndex) };
}

export function groupResponseMessages(messages: ChatMessage[], previousGroups: ChatMessage[][] = []): ChatMessage[][] {
  const groups: ChatMessage[][] = [];
  for (const message of messages) {
    const previous = groups.at(-1);
    const providerChanged = message.parts.some((part) => part.tool === "provider_switch")
      || previous?.[0].parts.some((part) => part.tool === "provider_switch");
    const previousFailed = previous?.at(-1)?.parts.some((part) => part.id === "turn-recovery"
      || (part.type === "tool" && isUsageLimitPart(part)));
    if (message.role === "assistant" && previous?.[0].role === "assistant" && !providerChanged && !previousFailed
      && message.parts.at(0)?.id !== LOCAL_ERROR_PART_ID
      && finalAnswerIndex(previous[previous.length - 1].parts, false) < 0) {
      previous.push(message);
    } else {
      groups.push([message]);
    }
  }
  return groups.map((group, index) => {
    const previous = previousGroups.at(index);
    return previous?.length === group.length && group.every((message, i) => message === previous[i])
      ? previous : group;
  });
}

export function splitResponseParts(messages: ChatMessage[], streaming: boolean, replies?: QuestionReplies) {
  const questions = messages.flatMap((message) => message.parts.filter((part) => part.prompt?.kind === "question"));
  const approvals: ChatPart[] = [];
  const responseMessages = messages.flatMap((original) => {
    const isApproval = (part: ChatPart) => part.type === "prompt" && part.prompt?.kind === "permission";
    const hasApproval = original.parts.some(isApproval);
    const parts = original.parts.filter((part) => {
      if (isApproval(part)) {
        if (partIsVisible(part)) approvals.push(part);
        return false;
      }
      if (part.type !== "tool" || !["question", "askuserquestion", "request_user_input", "request_user_input_async"].includes(part.tool?.toLowerCase() ?? "")) return true;
      const asked = part.state?.input?.questions;
      if (!Array.isArray(asked) || asked.length === 0) return true;
      const items: unknown[] = asked;
      const represented = items.every((item) => {
        if (!item || typeof item !== "object") return false;
        const text = "question" in item ? item.question : "title" in item ? item.title : undefined;
        return typeof text === "string" && questions.some((question) => question.prompt?.question?.split(/\n\s*\n/).includes(text));
      });
      return !represented || (part.state?.status === "error" && part.state.error !== "The user dismissed this question");
    });
    return hasApproval && parts.length === 0 ? [] : [{ ...original, parts }];
  });
  const turns = responseMessages.map((message, index) => {
    const active = streaming && index === responseMessages.length - 1;
    const split = splitTurnParts(message.parts, active);
    if (responseMessages.length > 1 && active && !message.parts.some((part) =>
      (part.type === "text" && part.phase === "final_answer" && Boolean(part.text))
      || (part.type === "prompt" && !part.prompt?.resolved))) {
      const steer = message.parts.findIndex((part) => part.type === "steer");
      return steer < 0
        ? { message, work: message.parts, answer: [] }
        : { message, work: message.parts.slice(0, steer), answer: message.parts.slice(steer) };
    }
    return { message, ...split };
  });
  const current = [...turns].reverse().find((turn) => turn.answer.some((part) => partIsVisible(part)));
  const work = turns.map((turn) => ({
    id: turn.message.id,
    parts: turn === current ? turn.work : [...turn.work, ...turn.answer],
  }));
  const answeredQuestion = (part: ChatPart) => streaming && ((part.type === "steer" && replies?.textById.has(part.id)) || (part.type === "prompt"
    && part.prompt?.kind === "question" && part.prompt.resolved
    && ((part.prompt.answers?.length ?? 0) > 0 || Boolean(part.prompt.note) || part.prompt.approved === false)));
  return {
    answer: [
      ...turns.flatMap((turn, index) => [
        ...work[index].parts.filter(answeredQuestion),
        ...(turn === current ? turn.answer : []),
      ]),
      ...approvals,
    ],
    answerMessageId: current?.message.id,
    work: work.map((turn) => ({
      ...turn,
      parts: turn.parts.filter((part) => !answeredQuestion(part)),
    })).filter((turn) => turn.parts.some((part) => partIsVisible(part))),
  };
}

function textPartsText(parts: ChatPart[]): string {
  return parts
    .flatMap((part) => {
      const text = part.type === "text" ? part.text?.trim() : undefined;
      return text ? [text] : [];
    })
    .join("\n\n");
}

export function responseText(message: ChatMessage): string {
  return textPartsText(splitTurnParts(message.parts, false).answer);
}

export function lastResponseText(messages: ChatMessage[]): string {
  for (let index = messages.length - 1; index >= 0; index--) {
    if (messages[index].role !== "assistant") continue;
    const text = responseText(messages[index]);
    if (text) return text;
  }
  return "";
}

export function transcriptMarkdown(
  title: string,
  messages: ChatMessage[],
  labels: { user: string; assistant: string },
): string | null {
  const sections = messages.flatMap((message) => {
    const text = textPartsText(message.parts);
    if (!text) return [];
    return [`## ${message.role === "user" ? labels.user : labels.assistant}\n\n${text}`];
  });
  if (sections.length === 0) return null;
  return `${[`# ${title}`, ...sections].join("\n\n")}\n`;
}

export function transcriptFileName(title: string): string {
  const slug = title
    .toLowerCase()
    .replace(/[^\p{L}\p{N}]+/gu, "-")
    .slice(0, 80)
    .replace(/^-+|-+$/g, "");
  return `${slug || "chat"}.md`;
}

const isModelAccessLimit = (error: string) =>
  /^(?:(?:ActionRequiredError:\s*)?Named models unavailable\b|ZCode turn failed:\s*1113\b)/i.test(error.trim());

const isClaudeQuotaNotice = (text: string) =>
  (/^(?:claude: )?you(?:'ve| have) reached your .+ limit\./i.test(text.trim()) && text.includes("claude.ai/settings/usage"))
  || /^(?:claude: )?you(?:'ve| have) hit your session limit · resets /i.test(text.trim());

export function isModelAccessLimitPart(part: ChatPart): boolean {
  return part.type === "tool" && part.tool === "error" && isModelAccessLimit(part.state?.error ?? "");
}

export function isUsageLimitError(errorKind: unknown, error: string): boolean {
  return errorKind === "claude_usage_limit" || errorKind === "claude_model_limit" || isModelAccessLimit(error) || isClaudeQuotaNotice(error)
    || /usageLimitExceeded|rateLimitExceeded|insufficient_quota|(?:usage|rate|session) limit|(?:exceeded|exhausted) (?:your |the |current )*quota|insufficient (?:credits|balance)|(?:credit|quota)[ _-](?:exhausted|exceeded)/i.test(error);
}

export function isUsageLimitPart(part: ChatPart): boolean {
  if (part.state?.input?.cause === "usage_limit") return true;
  if (part.type === "tool" && part.tool === "error") return isUsageLimitError(part.state?.input?.errorKind, part.state?.error ?? "");
  if (part.state?.input?.errorKind === "claude_usage_limit") return true;
  return part.type === "text" && Boolean(part.text && isClaudeQuotaNotice(part.text));
}
