import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, test } from "node:test";
import { InfiniteQueryObserver, type QueryClient } from "@tanstack/react-query";
import { CITED_ID, firstLine, refLabel } from "../src/agentMessages.ts";
import type {
  ChatActiveRun,
  ChatMessage,
  ChatPart,
  ChatPrompt,
  ChatSearchPage,
  ChatSearchParams,
  ChatSession,
  ChatToolState,
  RunStatus,
} from "../src/api.ts";
import {
  agentTranscript,
  groupResponseMessages,
  hasPendingInput,
  isModelAccessLimitPart,
  isParentUpdate,
  isUsageLimitPart,
  lastResponseText,
  parentUpdateText,
  partIsVisible,
  partsTailToolId,
  questionReplies,
  questionsInPlace,
  splitResponseParts,
  splitResponseTurn,
  splitTurnParts,
  streamTailIsText,
  streamTailTool,
  transcriptFileName,
  transcriptMarkdown,
  withoutDuplicateTurnError,
} from "../src/chatRendering.ts";
import { chatSearchSnippet } from "../src/chatSearch.ts";
import { chatStatus, chatStatusWorking } from "../src/chatStatus.ts";
import type { ChatEvent } from "../src/events.ts";
import { inputSummaryChanged, LOCAL_ERROR_PART_ID } from "../src/queries/chatState.ts";
import { activePath, forkPositions, type TreeNode } from "../src/transcriptTree.ts";
import { createWorkspace, type Workspace } from "../src/workspace.tsx";
import { assistantMessage, session, userMessage } from "./chat.ts";
import { serve } from "./render.ts";

const question = (id: string, prompt: Partial<ChatPrompt> = {}): ChatPart => ({
  id,
  type: "prompt",
  prompt: { kind: "question", resolved: false, ...prompt },
});

describe("chat rendering", () => {
  const message = (...parts: ChatPart[]): ChatMessage => assistantMessage("assistant", parts);
  const failure = (id: string, error: string, tool = "error"): ChatPart => ({ id, type: "tool", tool, state: { status: "error", error } });

  test("question display uses the original question without an adapter-added title", () => {
    const tool: ChatPart = { id: "tool", type: "tool", state: { status: "completed", input: { questions: [{ header: "Color", question: "Which color?" }] } } };
    const prompt = question("prompt", { question: "Color\n\nWhich color?" });
    assert.equal(questionReplies([message(tool, prompt)]).questionById.get("prompt"), "Which color?");
    const contextual = question("prompt", { question: "Keep this context.\n\nWhich color?" });
    assert.equal(questionReplies([message(tool, contextual)]).questionById.get("prompt"), "Keep this context.\n\nWhich color?");
  });

  test("question replies stay visible and only represented question tool echoes disappear", () => {
    const prompt = question("prompt", { question: "Color\n\nWhich color?", resolved: true, answers: ["Green"] });
    const tool: ChatPart = { id: "tool", type: "tool", tool: "question", state: { status: "completed", input: { questions: [{ question: "Which color?" }] } } };
    const reply: ChatPart = { id: "reply", type: "steer", text: "In response to: Color\n\nWhich color?\n\nGreen" };
    const final: ChatPart = { id: "final", type: "text", phase: "final_answer", text: "Received." };
    const messages = [message(tool, prompt, reply, final)];
    const result = splitResponseParts(messages, true, questionReplies(messages));
    assert.ok(result.answer.includes(reply));
    assert.ok(result.answer.includes(final));
    assert.ok(![...result.answer, ...result.work.flatMap((turn) => turn.parts)].includes(tool));
    const failed: ChatPart = { ...tool, state: { ...tool.state, status: "error", error: "Could not deliver question" } };
    assert.ok(splitResponseParts([message(failed, prompt)], false).answer.includes(failed));
    assert.ok(splitResponseParts([message(tool)], false).answer.includes(tool));
  });

  test("a held card an agent answered leaves its answer to that chat's steered card", () => {
    const card = question("card", { question: "Which?", resolved: true, nativeId: "q1", answers: ["A"], answeredBy: "chat_parent" });
    const steer: ChatPart = { id: "steer", type: "steer", text: "A", orx: { kind: "message", from: "chat_parent" } };
    assert.ok(questionReplies([message(card, steer)]).prompts.has("card"));
    assert.ok(!questionReplies([message(card)]).prompts.has("card"), "without a steer the card shows the answer");
  });

  test("a recovery error replaces the identical terminal error without hiding other errors", () => {
    const duplicate = failure("err-0", "Invalid model");
    const other = failure("err-1", "Other failure");
    const recovery = failure("turn-recovery", "Invalid model");
    assert.deepEqual(withoutDuplicateTurnError([other, duplicate], recovery), [other]);
    assert.deepEqual(withoutDuplicateTurnError([duplicate, other], recovery), [duplicate, other]);
    assert.deepEqual(withoutDuplicateTurnError([duplicate], undefined), [duplicate]);
  });

  test("invisible transcript parts do not displace a visible tool tail", () => {
    const tool: ChatPart = { id: "tool", type: "tool", state: { status: "completed" } };

    assert.equal(partIsVisible({ id: "reasoning", type: "reasoning" }), false);
    assert.equal(partIsVisible({ id: "interrupted", type: "tool", tool: "interrupted" }), false);
    assert.equal(partsTailToolId([tool, { id: "reasoning", type: "reasoning" }]), "tool");
    assert.deepEqual(streamTailTool([message(tool)]), { messageId: "assistant", toolId: "tool" });
  });

  test("errored tools and visible text end the tool tail", () => {
    const error: ChatPart = { id: "error", type: "tool", state: { status: "error" } };
    const text: ChatPart = { id: "text", type: "text", text: "answer" };

    assert.equal(partsTailToolId([error]), null);
    assert.equal(partsTailToolId([{ id: "tool", type: "tool" }, text]), null);
    assert.equal(streamTailIsText([message(text)]), true);
  });

  test("only the selected unresolved permission is visible when one is active", () => {
    const permission: ChatPart = { id: "permission", type: "prompt", prompt: { kind: "permission", resolved: false } };

    assert.equal(partIsVisible(permission), true);
    assert.equal(partIsVisible(permission, "permission"), true);
    assert.equal(partIsVisible(permission, "other"), false);
    assert.equal(partsTailToolId([{ id: "tool", type: "tool" }, permission]), null);
  });

  test("thinking replaces a text tail while steer and status parts do not", () => {
    const text: ChatPart = { id: "text", type: "text", text: "answer" };

    assert.equal(streamTailIsText([message(text, { id: "reasoning", type: "reasoning" })]), false);
    assert.equal(streamTailIsText([message(text, { id: "steer", type: "steer" })]), true);
    assert.equal(streamTailIsText([message(text, { id: "turn-retry", type: "tool" })]), true);
  });

  test("work collapses at an explicit final phase while its text is still streaming", () => {
    const progress: ChatPart = { id: "progress", type: "text", text: "Reading…", phase: "commentary" };
    const tool: ChatPart = { id: "tool", type: "tool", state: { status: "completed" } };
    const final: ChatPart = { id: "final", type: "text", text: "", phase: "final_answer" };
    assert.deepEqual(splitTurnParts([progress, tool], true), { work: [], answer: [progress, tool] });
    assert.deepEqual(splitTurnParts([progress, tool, final], true), { work: [progress, tool], answer: [final] });
    assert.deepEqual(splitTurnParts([progress, tool, final], false), { work: [], answer: [progress, tool, final] });
  });

  test("legacy transcripts retain trailing answer and pending prompts remain exposed", () => {
    const text: ChatPart = { id: "text", type: "text", text: "Progress" };
    const tool: ChatPart = { id: "tool", type: "tool" };
    const final: ChatPart = { id: "final", type: "text", text: "Done" };
    const parts = [text, tool, final];
    assert.deepEqual(splitTurnParts(parts, true), { work: [], answer: parts });
    assert.deepEqual(splitTurnParts(parts, false), { work: [text, tool], answer: [final] });
    const pending = [...parts, question("question")];
    assert.deepEqual(splitTurnParts(pending, false), { work: [], answer: pending });
    assert.deepEqual(splitTurnParts([text, tool], false), { work: [], answer: [text, tool] });
  });

  test("reasoning-only work never creates an empty disclosure", () => {
    const parts: ChatPart[] = [{ id: "thought", type: "reasoning", text: "Thinking" }, { id: "answer", type: "text", text: "Done", phase: "final_answer" }];
    assert.deepEqual(splitTurnParts(parts, false), { work: [], answer: parts });
  });

  test("Claude quota notices recognize typed errors and legacy duplicates without hiding real output", () => {
    const text = "You've reached your Fable limit. Switch to another model, or manage usage credits at claude.ai/settings/usage?from=cc_cli_limit_message, to continue.";
    const sessionLimit = "You've hit your session limit · resets 3:10pm (America/Los_Angeles)";
    const duplicates: ChatPart[] = [
      { id: "quota", type: "text", text },
      { id: "session", type: "text", text: sessionLimit },
      failure("session-error", `claude: ${sessionLimit}`),
      failure("quota-error", `claude: ${text}`),
      { id: "typed", type: "tool", tool: "error", state: { status: "error", input: { errorKind: "claude_usage_limit" } } },
    ];
    assert.ok(duplicates.every(isUsageLimitPart));
    assert.equal(isUsageLimitPart({ id: "output", type: "text", text: "Earlier useful output" }), false);
    assert.equal(isUsageLimitPart(failure("bash", text, "bash")), false);
    assert.equal(isUsageLimitPart(failure("error", "File not found")), false);
  });

  test("Cursor model restrictions use the limit disclosure without treating them as session quotas", () => {
    const error = "Named models unavailable Free plans can only use Auto. Switch to Auto or upgrade plans to continue.";
    for (const text of [error, `ActionRequiredError: ${error}`]) {
      const part = failure("turn-recovery", text);
      assert.equal(isUsageLimitPart(part), true);
      assert.equal(isModelAccessLimitPart(part), true);
      assert.equal(isUsageLimitPart(failure("bash", text, "bash")), false);
      assert.equal(isUsageLimitPart({ id: "text", type: "text", text }), false);
    }
    assert.equal(isModelAccessLimitPart(failure("error", "Rate limit reached")), false);
  });

  test("Z.ai billing rejection is model access unavailable rather than a session quota", () => {
    assert.equal(isModelAccessLimitPart(failure("error", "ZCode turn failed: 1113 Insufficient balance or no resource package")), true);
    assert.equal(isModelAccessLimitPart(failure("error", "ZCode turn failed: CONFIGURATION_ERROR")), false);
  });

  test("Codex and OpenCode terminal limits use the shared disclosure without classifying ordinary tool failures", () => {
    for (const error of [
      "You've hit your usage limit. Try again later.",
      'Limit reached\n\ncodexErrorInfo: "usageLimitExceeded"',
      "You exceeded your current quota, please check your plan and billing details.",
      "Rate limit reached for model. Please try again later.",
      "Insufficient credits",
    ]) {
      assert.equal(isUsageLimitPart(failure("error", error)), true);
      assert.equal(isUsageLimitPart(failure("bash", error, "bash")), false);
      assert.equal(isUsageLimitPart({ id: "text", type: "text", text: error }), false);
    }
    for (const error of ["Invalid API key", "Context length exceeded", "Connection refused"]) {
      assert.equal(isUsageLimitPart(failure("error", error)), false);
    }
  });

  test("async answers appear once without the generated question preamble", () => {
    const asked: Partial<ChatPrompt> = { question: "Can you free space?", resolved: true, note: "What is using memory?" };
    const prompt = question("q", asked);
    const replyText = "In response to: Can you free space?\n\nWhat is using memory?";
    const reply = userMessage("reply", replyText);
    const messages = [message(prompt), reply];
    const display = questionReplies(messages);
    assert.equal(display.textById.get("reply"), "What is using memory?");
    assert.equal(display.questionById.get("reply"), "Can you free space?");
    assert.deepEqual([...display.prompts], ["q"]);
    assert.equal(reply.parts[0].text, replyText);
    assert.equal(questionReplies([reply]).textById.size, 0);
    assert.equal(questionReplies([reply, message(prompt)]).textById.size, 0);
    assert.equal(questionReplies([message(question("q", { ...asked, resolved: false })), reply]).textById.size, 0);
    assert.equal(questionReplies([message(question("q", { ...asked, nativeId: "rpc-1" })), reply]).textById.size, 0);
    assert.equal(questionReplies([message(prompt), userMessage("unrelated", "A new question"), reply]).textById.size, 1);
    assert.equal(questionReplies([...messages, userMessage("repeat", replyText)]).textById.size, 1);
    assert.equal(questionReplies([message(prompt), userMessage("different", "In response to: Can you free space?\n\nDifferent text")]).textById.size, 0);
    const steer: ChatPart = { id: "steer", type: "steer", text: replyText };
    assert.equal(questionReplies([message(prompt, steer)]).textById.get("steer"), "What is using memory?");
  });

  test("copy takes the latest answer, skipping commentary and tool work", () => {
    const messages = [
      userMessage("u1", "first"),
      assistantMessage("a1", [{ id: "t1", type: "text", text: "old answer", phase: "final_answer" }]),
      userMessage("u2", "second"),
      assistantMessage("a2", [
        { id: "c", type: "text", text: "checking files", phase: "commentary" },
        { id: "tool", type: "tool", tool: "read" },
        { id: "f", type: "text", text: "new answer", phase: "final_answer" },
      ]),
    ];
    assert.equal(lastResponseText(messages), "new answer");
  });

  test("copy falls back to an earlier turn when the latest has no answer", () => {
    const messages = [
      assistantMessage("a1", [{ id: "t1", type: "text", text: "kept", phase: "final_answer" }]),
      assistantMessage("a2", [{ id: "tool", type: "tool", tool: "bash" }]),
    ];
    assert.equal(lastResponseText(messages), "kept");
    assert.equal(lastResponseText([userMessage("u", "only a question")]), "");
  });

  test("export keeps commentary that copy leaves out", () => {
    const messages = [
      userMessage("u1", "run it"),
      assistantMessage("a1", [
        { id: "c", type: "text", text: "checking files", phase: "commentary" },
        { id: "f", type: "text", text: "done", phase: "final_answer" },
      ]),
    ];
    assert.equal(lastResponseText(messages), "done");
    assert.match(
      transcriptMarkdown("T", messages, { user: "You", assistant: "Codex" }) ?? "",
      /checking files\n\ndone/,
    );
  });

  test("export writes each speaker's text under a heading", () => {
    const markdown = transcriptMarkdown(
      "Sweep",
      [
        userMessage("u1", "run it"),
        assistantMessage("a1", [
          { id: "r", type: "reasoning", text: "hidden" },
          { id: "t", type: "text", text: "done" },
        ]),
      ],
      { user: "You", assistant: "Codex" },
    );
    assert.equal(markdown, "# Sweep\n\n## You\n\nrun it\n\n## Codex\n\ndone\n");
    assert.equal(transcriptMarkdown("Empty", [assistantMessage("a", [{ id: "x", type: "tool" }])], { user: "You", assistant: "Codex" }), null);
  });

  test("export file names are safe slugs", () => {
    assert.equal(transcriptFileName("LR sweep: v2 / final?"), "lr-sweep-v2-final.md");
    assert.equal(transcriptFileName("???"), "chat.md");
    // Trimmed after the cut, so a title severed at a separator keeps a clean name.
    assert.equal(transcriptFileName(`${"a".repeat(79)} tail`), `${"a".repeat(79)}.md`);
  });

  test("pending input outlives async turns but held prompts require a live turn", () => {
    const pending = question("q");
    assert.equal(hasPendingInput([message(pending)], false), true);
    assert.equal(hasPendingInput([message(pending)], true), true);
    const held = question("q", { nativeId: "rpc-1" });
    assert.equal(hasPendingInput([message(held)], false), false);
    assert.equal(hasPendingInput([message(held)], true), true);
    assert.equal(hasPendingInput([message(question("q", { resolved: true }))], true), false);
    assert.equal(hasPendingInput([message({ id: "plan", type: "prompt", prompt: { kind: "plan", resolved: false } })], false), false);
  });

  test("switching conversation branches clears hidden pending questions", () => {
    const messages = [
      userMessage("u", "Ask me"),
      assistantMessage("old", [question("q")], "u"),
      assistantMessage("retry", [{ id: "text", type: "text", text: "Done" }], "u"),
    ];
    assert.equal(hasPendingInput(activePath(messages, "old"), false), true);
    assert.equal(hasPendingInput(activePath(messages, "retry"), false), false);
    assert.equal(hasPendingInput(activePath(messages, "old"), false), true);
  });

  test("automatic continuations share a response until the next user message", () => {
    const user = userMessage("user", "Start");
    const first = assistantMessage("first", []);
    const continuation = assistantMessage("continuation", []);
    const nextUser = userMessage("next-user", "Next");
    const groups = groupResponseMessages([user, first, continuation, nextUser]);
    assert.deepEqual(groups, [[user], [first, continuation], [nextUser]]);
    assert.equal(groupResponseMessages([user, first, continuation, nextUser], groups)[1], groups[1]);
  });

  test("a local send failure stands apart from the previous response", () => {
    const user = userMessage("user", "Plan it");
    const answer = assistantMessage("answer", [{ id: "a", type: "text", text: "Plan", phase: "final_answer" }]);
    const sendFailure = assistantMessage("local-senderr-1", [failure(LOCAL_ERROR_PART_ID, "Message not sent")]);
    assert.deepEqual(groupResponseMessages([user, answer, sendFailure]), [[user], [answer], [sendFailure]]);
  });

  test("provider switches preserve the answers on both sides as separate transcript rows", () => {
    const before = assistantMessage("before", [{ id: "before-text", type: "text", text: "Original answer", phase: "final_answer" }]);
    const switched = assistantMessage("switched", [{ id: "switch", type: "tool", tool: "provider_switch", state: { status: "completed" } }]);
    const after = assistantMessage("after", [{ id: "after-text", type: "text", text: "Continued answer", phase: "final_answer" }]);
    const groups = groupResponseMessages([before, switched, after]);
    assert.deepEqual(groups, [[before], [switched], [after]]);
    assert.equal(splitResponseParts(groups[0], false).answer[0].text, "Original answer");
    assert.equal(splitResponseParts(groups[2], false).answer[0].text, "Continued answer");
  });

  test("an automatic follow-up leaves both answers visible outside the tool activity", () => {
    const tool: ChatPart = { id: "cancel", type: "tool", tool: "bash", state: { status: "completed" } };
    const answer: ChatPart = { id: "answer", type: "text", phase: "final_answer", text: "The run is cancelled. Here are the findings." };
    const noticeReply: ChatPart = { id: "notice", type: "text", phase: "final_answer", text: "The run notice confirms the cancellation." };
    const first = { ...assistantMessage("first", [tool, answer]), completedAt: 10 };
    const followUp = { ...assistantMessage("follow-up", []), createdAt: 20 };
    const original = groupResponseMessages([first]);
    const streaming = groupResponseMessages([first, followUp], original);
    assert.equal(streaming[0], original[0]);
    const finished = { ...followUp, completedAt: 30, parts: [noticeReply] };
    const responses = groupResponseMessages([first, finished]).map((group) => splitResponseParts(group, false));
    assert.deepEqual(responses.map((response) => response.answer), [[answer], [noticeReply]]);
    assert.deepEqual(responses[0].work, [{ id: "first", parts: [tool] }]);
  });

  test("a trailing answer in an older transcript also ends its response group", () => {
    const first = assistantMessage("first", [{ id: "answer", type: "text", text: "Run launched" }]);
    const followUp = assistantMessage("follow-up", [{ id: "update", type: "text", text: "Run finished" }]);
    assert.deepEqual(groupResponseMessages([first, followUp]), [[first], [followUp]]);
  });

  test("a message the user wrote into a continuation stays visible with its reply", () => {
    const oldAnswer: ChatPart = { id: "old-answer", type: "text", phase: "final_answer", text: "Run launched" };
    const progress: ChatPart = { id: "progress", type: "text", phase: "commentary", text: "Checking the result" };
    const steer: ChatPart = { id: "steer", type: "steer", text: "Does this need GPUs?" };
    const reply: ChatPart = { id: "reply", type: "text", phase: "commentary", text: "Yes, it runs a backward pass." };
    const first = { ...assistantMessage("first", [oldAnswer]), completedAt: 10 };
    const continuation = { ...assistantMessage("continuation", [progress, steer, reply]), createdAt: 100 };
    const live = splitResponseParts([first, continuation], true);
    assert.deepEqual(live.answer, [steer, reply]);
    assert.equal(live.answerMessageId, "continuation");
    assert.deepEqual(live.work, [
      { id: "first", parts: [oldAnswer] },
      { id: "continuation", parts: [progress] },
    ]);
  });

  test("continuation prompts stay outside collapsed activity", () => {
    const first = message({ id: "answer", type: "text", phase: "final_answer", text: "Started" });
    const prompt = question("question");
    assert.deepEqual(splitResponseParts([first, assistantMessage("next", [prompt])], true).answer, [prompt]);
  });

  test("an inline approval leaves the work and answer split intact", () => {
    const tool: ChatPart = { id: "read", type: "tool", tool: "Read" };
    const answer: ChatPart = { id: "answer", type: "text", phase: "final_answer", text: "The results so far" };
    const approval: ChatPart = { id: "approval", type: "prompt", prompt: { kind: "permission", resolved: false } };
    const withoutApproval = splitResponseParts([message(tool, answer)], true);
    const pending = splitResponseParts([message(tool, answer, approval)], true);
    assert.deepEqual(pending.work, withoutApproval.work);
    assert.deepEqual(pending.answer, [answer, approval]);
  });

  test("every event for an agent resolves to its combined live transcript", () => {
    const event = (id: string, threads: string[], children: ChatPart[] = [], status: ChatToolState["status"] = "completed"): ChatPart => ({
      id, type: "tool", tool: "subagent", children,
      state: { status, input: { agentThreadIds: threads } },
    });
    const first: ChatPart = { id: "child:first", type: "text", text: "First update" };
    const next: ChatPart = { id: "child:next", type: "text", text: "Still working" };
    const other: ChatPart = { id: "other:text", type: "text", text: "Different agent" };
    const spawn = event("spawn", ["child"], [first]);
    const report = event("report", ["child"]);
    const continuation = event("continuation", ["child", "other"], [next, other], "running");
    const messages = [message(spawn, report, continuation)];
    for (const id of ["spawn", "report"]) {
      const transcript = agentTranscript(messages, id);
      assert.deepEqual(transcript?.children, [first, next]);
      assert.equal(transcript?.state?.status, "running");
    }
    assert.equal(agentTranscript(messages, "missing"), null);
  });

  test("an agent transcript can open before content arrives and then receive updates", () => {
    const spawn: ChatPart = { id: "spawn", type: "tool", tool: "subagent", children: [],
      state: { status: "running", input: { agentThreadIds: ["child"] } } };
    assert.deepEqual(agentTranscript([message(spawn)], "spawn")?.children, []);
    const update: ChatPart = { id: "child:update", type: "text", text: "Working" };
    assert.deepEqual(agentTranscript([message({ ...spawn, children: [update] })], "spawn")?.children, [update]);
    const legacy: ChatPart = { ...spawn, state: { status: "running" }, children: [update] };
    assert.equal(agentTranscript([message(legacy)], "spawn"), legacy);
  });

  test("nested report-back markers retain their own update rather than reopening the agent", () => {
    const markers = ["one", "two", "three", "four"].map((id): ChatPart => ({
      id: `audit:${id}`, type: "tool", tool: "subagent",
      state: { status: "completed", input: { kind: "interacted" } },
    }));
    const audit: ChatPart = { id: "audit-spawn", type: "tool", tool: "subagent",
      state: { status: "completed", input: { nickname: "audit" } },
      children: [{ id: "audit:read", type: "tool", tool: "read" }, ...markers],
    };
    for (const marker of markers) {
      assert.equal(agentTranscript([message(audit)], marker.id), marker);
    }
    const linkedMarker: ChatPart = { ...markers[0], state: { status: "completed",
      input: { kind: "interacted", agentThreadIds: ["parent"] } } };
    const linkedAudit = { ...audit, children: [linkedMarker] };
    assert.equal(agentTranscript([message(linkedAudit)], linkedMarker.id), linkedMarker);
  });

  test("outgoing parent updates are distinct from transcript-owning agent events", () => {
    const update: ChatPart = { id: "child:report", type: "tool", tool: "subagent",
      state: { status: "completed", input: { kind: "interacted" } } };
    assert.equal(isParentUpdate(update), true);
    assert.equal(isParentUpdate({ ...update, id: "agent-spawn" }), false);
    assert.equal(isParentUpdate({ ...update, children: [{ id: "child:message", type: "text", text: "Result" }] }), false);
  });

  test("Claude handbacks show their actual update and empty Codex markers remain static", () => {
    const handback: ChatPart = { id: "spawn:handback", type: "tool", tool: "SubagentHandback", state: { status: "completed", input: { message: "HELPER_DONE" } } };
    assert.equal(isParentUpdate(handback), true);
    assert.equal(parentUpdateText(handback), "HELPER_DONE");
    assert.equal(parentUpdateText({ id: "child:update", type: "tool", tool: "subagent", state: { status: "completed", input: { kind: "interacted" } } }), null);
  });

  test("a wakeup continuation retains each earlier turn's recovery controls", () => {
    const recovery: ChatPart = { id: "turn-recovery", type: "tool", tool: "error", state: {
      status: "error", error: "Disconnected", input: { turnId: "failed-turn", recoveryAction: "continue" },
    } };
    const failed = assistantMessage("failed", [{ id: "answer", type: "text", text: "Experiment launched" }, recovery]);
    const wakeup = assistantMessage("wakeup", [{ id: "wakeup-answer", type: "text", text: "Experiment finished" }]);
    const turns = groupResponseMessages([failed, wakeup])[0].map(splitResponseTurn);
    assert.equal(turns[0].turnStatus, recovery);
    assert.equal(turns[0].turnStatus?.state?.input?.turnId, "failed-turn");
    assert.equal(turns[1].turnStatus, undefined);
    const response = splitResponseParts(turns.map((turn) => turn.message), false);
    assert.deepEqual(response.answer, wakeup.parts);
    assert.ok(response.work.every((turn) => !turn.parts.includes(recovery)));
  });

  test("answered questions fold into the activity between where they were asked and the final response", () => {
    const color = question("color", { resolved: true, question: "Color?", answers: ["Green"] });
    const shape = question("shape", { resolved: true, question: "Shape?", answers: ["Square"] });
    const tool: ChatPart = { id: "tool", type: "tool", tool: "AskUserQuestion" };
    const final: ChatPart = { id: "final", type: "text", phase: "final_answer", text: "Green and Square" };
    const messages = [
      assistantMessage("first", [color]),
      assistantMessage("second", [shape]),
      assistantMessage("last", [tool, final]),
    ];
    assert.deepEqual(splitResponseParts(messages, true).answer, [color, shape, final]);
    const finished = splitResponseParts(messages, false);
    assert.deepEqual(finished.answer, [final]);
    assert.deepEqual(finished.work, [{ id: "first", parts: [color] }, { id: "second", parts: [shape] }, { id: "last", parts: [tool] }]);
  });

  test("questions answered together stay in the order asked while the turn resumes", () => {
    const [color, shape, size] = ["color", "shape", "size"].map((id) => question(id, { resolved: true, question: `${id}?`, answers: ["Yes"] }));
    const response = splitResponseParts([
      assistantMessage("first", [color]),
      assistantMessage("second", [shape]),
      assistantMessage("last", [size]),
    ], true);
    assert.deepEqual(response.answer, [color, shape, size]);
  });

  test("explicitly skipped questions stay visible without treating stale cleanup as a skip", () => {
    const skipped = question("skipped", { resolved: true, question: "Color?", approved: false });
    const historical = question("historical", { resolved: true, question: "Shape?", note: "Skipped" });
    const stale = question("stale", { resolved: true, question: "Size?" });
    const final: ChatPart = { id: "final", type: "text", phase: "final_answer", text: "Continuing" };
    const response = splitResponseParts([
      assistantMessage("questions", [skipped, historical, stale]),
      assistantMessage("last", [final]),
    ], true);
    assert.deepEqual(response.answer, [skipped, historical, final]);
    assert.deepEqual(response.work, [{ id: "questions", parts: [stale] }]);
  });

  test("Claude's question cards take the place of the call that asked them", () => {
    const card = (id: string) => assistantMessage(`msg_${id}`, [question(id, { resolved: true, question: `${id}?`, answers: ["Yes"], nativeId: id })]);
    const before: ChatPart = { id: "before", type: "tool", tool: "Bash" };
    const ask: ChatPart = { id: "toolu_a", type: "tool", tool: "AskUserQuestion" };
    const after: ChatPart = { id: "after", type: "tool", tool: "Bash" };
    const final: ChatPart = { id: "final", type: "text", phase: "final_answer", text: "Done" };
    const turn = assistantMessage("turn", [before, ask, after, final]);
    const [first, second] = [card("perm_toolu_a_0"), card("perm_toolu_a_1")];
    const transcript = questionsInPlace([turn, first, second]);
    assert.deepEqual(transcript.map((m) => m.id), ["turn"]);
    assert.deepEqual(transcript[0].parts, [before, first.parts[0], second.parts[0], after, final]);
    assert.equal(questionsInPlace([turn, first, second])[0], transcript[0], "an unchanged turn keeps its identity");

    const response = splitResponseParts(transcript, false);
    assert.deepEqual(response.answer, [final]);
    assert.deepEqual(response.work, [{ id: "turn", parts: [before, first.parts[0], second.parts[0], after] }]);

    assert.deepEqual(questionsInPlace([first, turn])[0].parts, [before, first.parts[0], after, final], "a card stored before its turn");

    const permission = assistantMessage("msg_perm_before", [{ id: "perm_before", type: "prompt", prompt: { kind: "permission", resolved: false } }]);
    const unanchored = card("perm_toolu_elsewhere");
    assert.deepEqual(questionsInPlace([turn, permission, unanchored]).map((m) => m.id), ["turn", "msg_perm_before", "msg_perm_toolu_elsewhere"]);
  });
});

describe("chat status", () => {
  type LastTurn = NonNullable<ChatSession["lastTurn"]>;
  const chat = (lastTurn: LastTurn | null) => session("chat", { updatedAt: 500, lastTurn });
  const turn = (state: string, fields: Partial<LastTurn> = {}): LastTurn => ({ state, startedAt: 100, errorKind: null, error: null, ...fields });
  const run = (status: RunStatus, createdAt: number, startedAt: number | null = null): ChatActiveRun => ({
    sessionId: "chat",
    experimentName: null,
    run: {
      id: `run-${createdAt}`,
      experimentId: "experiment",
      projectId: "p",
      status,
      createdAt,
      updatedAt: createdAt,
      startedAt,
      contact: null,
      cancelling: false,
      lostReason: null,
      host: null,
    },
  });

  test("a question outranks an experiment, which outranks the agent's own work", () => {
    const runs = [run("running", 10, 20)];
    assert.deepEqual(chatStatus(chat(turn("running")), true, true, runs), { kind: "input" });
    assert.deepEqual(chatStatus(chat(turn("running")), true, false, runs), { kind: "running", since: 20, runs: 1 });
    assert.deepEqual(chatStatus(chat(turn("running")), true, false, []), { kind: "working", since: 100 });
  });

  test("an experiment times from its earliest start, and waits as queued until one runs", () => {
    assert.deepEqual(chatStatus(chat(null), false, false, [run("starting", 30), run("running", 10, 40), run("running", 5, 25)]),
      { kind: "running", since: 25, runs: 2 });
    assert.deepEqual(chatStatus(chat(null), false, false, [run("submitting", 30), run("starting", 15)]),
      { kind: "queued", since: 15, runs: 2 });
  });

  test("a run kept on show after it ended no longer counts as the chat's work", () => {
    assert.deepEqual(chatStatus(chat(null), false, false, [run("done", 10, 20), run("failed", 5)]), { kind: "done", since: 500 });
    assert.deepEqual(chatStatus(chat(null), false, false, [run("cancelled", 10, 20), run("running", 30, 40)]), { kind: "running", since: 40, runs: 1 });
  });

  test("a busy chat whose turn isn't listed yet shows working without a timer", () => {
    assert.deepEqual(chatStatus(chat(turn("completed")), true, false, []), { kind: "working", since: null });
  });

  test("a failed turn reads as a usage limit only when its error says so", () => {
    assert.deepEqual(chatStatus(chat(turn("failed", { errorKind: "claude_usage_limit", error: "limit" })), false, false, []), { kind: "limited" });
    assert.deepEqual(chatStatus(chat(turn("failed", { errorKind: "codex_terminal", error: "usageLimitExceeded: try later" })), false, false, []), { kind: "limited" });
    assert.deepEqual(chatStatus(chat(turn("failed", { errorKind: "codex_terminal", error: "boom" })), false, false, []), { kind: "failed", error: "boom" });
  });

  test("finished, stopped and never-started chats are done, and only active states count as working", () => {
    for (const last of [turn("completed"), turn("interrupted"), null]) {
      const status = chatStatus(chat(last), false, false, []);
      assert.deepEqual(status, { kind: "done", since: 500 });
      assert.equal(chatStatusWorking(status), false);
    }
    assert.equal(chatStatusWorking({ kind: "working", since: null }), true);
    assert.equal(chatStatusWorking({ kind: "input" }), false);
    assert.equal(chatStatusWorking({ kind: "limited" }), false);
  });

  test("a task the agent left running keeps the chat working until it finishes", () => {
    const waitingOnTask = { ...chat(turn("completed")), background: { count: 2, since: 300 } };
    const status = chatStatus(waitingOnTask, false, false, []);
    assert.deepEqual(status, { kind: "background", since: 300, tasks: 2 });
    assert.equal(chatStatusWorking(status), true);
    assert.equal(chatStatus(waitingOnTask, true, false, []).kind, "working");
    assert.equal(chatStatus({ ...waitingOnTask, background: null }, false, false, []).kind, "done");
  });
});

describe("transcript tree", () => {
  /** u1 → a1, with a re-sampled a2 beside it; the conversation carries on under a1. */
  const forked: TreeNode[] = [
    { id: "u1", role: "user", parentId: null },
    { id: "a1", role: "assistant", parentId: "u1" },
    { id: "a2", role: "assistant", parentId: "u1" },
    { id: "u2", role: "user", parentId: "a1" },
    { id: "a3", role: "assistant", parentId: "u2" },
  ];

  const ids = (list: TreeNode[]) => list.map((m) => m.id);
  const never = () => false;
  const at = (list: TreeNode[], ...wanted: string[]) => list.filter((m) => wanted.includes(m.id));

  test("the active path walks parents from the leaf", () => {
    assert.deepEqual(ids(activePath(forked, "a3")), ["u1", "a1", "u2", "a3"]);
    // Switching forks hides everything that only exists under the other one.
    assert.deepEqual(ids(activePath(forked, "a2")), ["u1", "a2"]);
  });

  test("an absent or unknown leaf keeps the whole transcript", () => {
    // Identity is preserved, which memoized consumers rely on.
    assert.equal(activePath(forked, null), forked);
    assert.equal(activePath(forked, undefined), forked);
    // A pointer at a message that is gone must not blank the transcript.
    assert.equal(activePath(forked, "missing"), forked);
  });

  test("a message with no parentId field is treated as a root", () => {
    const legacy: TreeNode[] = [
      { id: "m1", role: "user" },
      { id: "m2", role: "assistant", parentId: "m1" },
    ];
    assert.deepEqual(ids(activePath(legacy, "m2")), ["m1", "m2"]);
  });

  test("the pager reports which fork is on screen and where it can go", () => {
    const path = activePath(forked, "a2");
    const positions = forkPositions(forked, path, at(forked, "a2"), never);
    assert.deepEqual(positions.get("a2"), {
      count: 2,
      index: 1,
      prevId: "a1",
      nextId: undefined,
    });

    const other = activePath(forked, "a3");
    const first = forkPositions(forked, other, at(forked, "a1"), never);
    assert.deepEqual(first.get("a1"), { count: 2, index: 0, prevId: undefined, nextId: "a2" });
  });

  test("a turn that was never re-sampled has a single fork", () => {
    const path = activePath(forked, "a3");
    const positions = forkPositions(forked, path, at(forked, "u2", "a3"), never);
    assert.equal(positions.get("u2")?.count, 1);
    assert.equal(positions.get("a3")?.count, 1);
  });

  test("forks are counted where the replies diverge, not at the reply's tail", () => {
    // A reply that opens with a permission card, then answers: u1 → ap → am.
    const carded: TreeNode[] = [
      { id: "u1", role: "user", parentId: null },
      { id: "ap", role: "assistant", parentId: "u1" },
      { id: "am", role: "assistant", parentId: "ap" },
      { id: "ap2", role: "assistant", parentId: "u1" },
    ];
    const path = activePath(carded, "am");
    assert.deepEqual(forkPositions(carded, path, at(carded, "am"), never).get("am"), {
      count: 2,
      index: 0,
      prevId: undefined,
      nextId: "ap2",
    });
  });

  test("a user turn pages over edited prompts only, never a stray reply", () => {
    const edited: TreeNode[] = [
      { id: "u1", role: "user", parentId: null },
      { id: "u1b", role: "user", parentId: null },
      // An interrupt marker left at the root must not inflate the prompt's pager.
      { id: "orphan", role: "assistant", parentId: null },
      { id: "a1", role: "assistant", parentId: "u1" },
    ];
    const path = activePath(edited, "a1");
    assert.deepEqual(forkPositions(edited, path, at(edited, "u1"), never).get("u1"), {
      count: 2,
      index: 0,
      prevId: undefined,
      nextId: "u1b",
    });
  });

  test("a fork in the middle of three can page both ways", () => {
    const three: TreeNode[] = [
      { id: "u1", role: "user", parentId: null },
      { id: "a1", role: "assistant", parentId: "u1" },
      { id: "a2", role: "assistant", parentId: "u1" },
      { id: "a3", role: "assistant", parentId: "u1" },
    ];
    const path = activePath(three, "a2");
    assert.deepEqual(forkPositions(three, path, at(three, "a2"), never).get("a2"), {
      count: 3,
      index: 1,
      prevId: "a1",
      nextId: "a3",
    });
  });

  test("a user message under a user anchor does not inflate a reply's pager", () => {
    // A turn that recorded no reply leaves the next prompt parented to a prompt.
    const mixed: TreeNode[] = [
      { id: "u1", role: "user", parentId: null },
      { id: "u2", role: "user", parentId: "u1" },
      { id: "a1", role: "assistant", parentId: "u1" },
    ];
    const path = activePath(mixed, "a1");
    assert.equal(forkPositions(mixed, path, at(mixed, "a1"), never).get("a1")?.count, 1);
  });

  test("an optimistic bubble is not counted as a fork of the turn it sits beside", () => {
    const sending: TreeNode[] = [
      { id: "u1", role: "user", parentId: null },
      { id: "a1", role: "assistant", parentId: "u1" },
      { id: "local-123", role: "user", parentId: "a1" },
      { id: "u2", role: "user", parentId: "a1" },
    ];
    const path = activePath(sending, "u2");
    const isLocal = (id: string) => id.startsWith("local-");
    assert.equal(forkPositions(sending, path, at(sending, "u2"), isLocal).get("u2")?.count, 1);
  });
});

describe("chat search", () => {
  interface SearchRequest {
    params: Record<string, string>;
    signal: AbortSignal | null | undefined;
    resolve: (page: ChatSearchPage) => void;
  }

  let client: QueryClient;
  let chatSearchQuery: Workspace["queries"]["chatSearchQuery"];
  let requests: SearchRequest[];
  beforeEach(() => {
    const workspace = createWorkspace("search");
    ({ queryClient: client, queries: { chatSearchQuery } } = workspace);
    requests = [];
    serve((path, init) => {
      const url = new URL(path, location.href);
      assert.equal(url.pathname, "/api/search");
      return new Promise<ChatSearchPage>((resolve) => requests.push({ params: Object.fromEntries(url.searchParams), signal: init.signal, resolve }));
    });
  });
  afterEach(() => client.clear());

  const settle = () => new Promise((resolve) => setTimeout(resolve));
  const observe = (params: ChatSearchParams) => new InfiniteQueryObserver(client, chatSearchQuery(params));
  const page = (messageId: string, cursor: string | null = null): ChatSearchPage => ({
    hits: [{
      sessionId: "one",
      projectId: "p",
      messageId,
      partId: null,
      spawnPartId: null,
      role: "assistant",
      createdAt: 1,
      chatTitle: null,
      archived: false,
      onActiveBranch: true,
      snippet: messageId,
    }],
    cursor,
    indexing: false,
    requiresLongerQuery: false,
  });
  const first = (observer: ReturnType<typeof observe>) => observer.getCurrentResult().data?.pages[0].hits[0].messageId;

  test("search aborts stale reads and isolates placeholders by chat and project", async (t) => {
    const observer = observe({ q: "warmup", scope: "chat", sessionId: "one" });
    t.after(observer.subscribe(() => {}));
    await settle();
    assert.deepEqual(requests[0].params, { q: "warmup", scope: "chat", sessionId: "one" });
    requests[0].resolve(page("one"));
    await settle();

    observer.setOptions(chatSearchQuery({ q: "optimizer", scope: "chat", sessionId: "one" }));
    assert.equal(first(observer), "one", "the chat's previous results stay up while the next query loads");
    assert.equal(observer.getCurrentResult().isPlaceholderData, true);
    observer.setOptions(chatSearchQuery({ q: "", scope: "chat", sessionId: "one" }));
    assert.equal(first(observer), undefined);
    await settle();
    assert.equal(requests.length, 2, "an empty query asks the server nothing");

    observer.setOptions(chatSearchQuery({ q: "optimizer", scope: "chat", sessionId: "two" }));
    assert.equal(requests[1].signal?.aborted, true);
    assert.equal(first(observer), undefined, "another chat never shows this chat's results");
    observer.setOptions(chatSearchQuery({ q: "optimizer", scope: "project", projectId: "p" }));
    await settle();
    assert.equal(requests[2].signal?.aborted, true);
    assert.deepEqual(requests.at(-1)?.params, { q: "optimizer", scope: "project", projectId: "p" });
    requests.at(-1)?.resolve(page("project"));
    await settle();
    assert.equal(first(observer), "project");
    requests[1].resolve(page("stale"));
    await settle();
    assert.equal(first(observer), "project");
  });

  test("search forwards opaque cursors and closing cancels pagination", async () => {
    const observer = observe({ q: "warmup", scope: "all" });
    const stop = observer.subscribe(() => {});
    await settle();
    requests[0].resolve(page("one", "opaque-cursor"));
    await settle();
    const next = observer.fetchNextPage();
    await settle();
    assert.equal(requests[1].params.cursor, "opaque-cursor");
    stop();
    assert.equal(requests[1].signal?.aborted, true);
    requests[1].resolve(page("two"));
    await next;
    assert.equal(observer.getCurrentResult().data?.pages.length, 1);
  });

  test("result snippets keep visible Markdown text, code, and image descriptions", () => {
    assert.equal(chatSearchSnippet("The **warmup** [schedule](https://example.test) uses `bf16`.\n\n![loss curve](plot.png)"), "The warmup schedule uses bf16. loss curve");
    assert.equal(chatSearchSnippet("```python\noptimizer.step()\n```\n\n<script>hidden</script>"), "optimizer.step()");
  });
});

describe("agent messages", () => {
  test("refs and chat ids are found whole, never in colours or longer ids", () => {
    const found = (text: string) => [...text.matchAll(CITED_ID)].map((match) => match[0]);
    assert.deepEqual(
      found("See msg_46de00b5, and `chat_7c35bf48-fd6e-4850-b485-c5cbc89a7134`."),
      ["msg_46de00b5", "chat_7c35bf48-fd6e-4850-b485-c5cbc89a7134"],
    );
    assert.deepEqual(found("#46de00b5 msg_46de00b5b msg_46de00b5-0000 my_msg_46de00b5 msg_1a3ed5db1001RW chat_root"), []);
    assert.equal(refLabel("msg_46de00b5"), "#46de00b5");
  });

  test("a preview is the first line without the markdown that leads or marks it", () => {
    assert.equal(firstLine("\n# **Outer** `Wilds`\n\nIt resets."), "Outer Wilds");
    assert.equal(firstLine("> - quoted"), "quoted");
    assert.equal(firstLine("Probably *Outer Wilds*, not snake_case_name."), "Probably Outer Wilds, not snake_case_name.");
  });
});

describe("input summary", () => {
  test("branch changes and prompt transitions refresh summaries without refreshing on text tokens", () => {
    const states = new Map<string, string>();
    const event = (parts: ChatPart[]): ChatEvent => ({ type: "message", sessionId: "other-project-chat", message: assistantMessage("reply", parts) });
    const text: ChatPart = { id: "text", type: "text", text: "Working" };
    const prompt = question("question");
    assert.equal(inputSummaryChanged(event([text]), states), false);
    assert.equal(inputSummaryChanged(event([text, prompt]), states), true);
    assert.equal(inputSummaryChanged(event([{ ...text, text: "Still working" }, prompt]), states), false);
    assert.equal(inputSummaryChanged(event([text, question("question", { resolved: true })]), states), true);
    assert.equal(inputSummaryChanged(event([text]), states), true);
    assert.equal(inputSummaryChanged(event([text]), states), false);
    assert.equal(inputSummaryChanged({ type: "branch", sessionId: "other-project-chat", activeLeafId: "alternate" }, states), true);
    assert.equal(inputSummaryChanged({ type: "sessionDeleted", sessionId: "other-project-chat" }, states), true);
    assert.equal(inputSummaryChanged({ type: "busy", sessionId: "other-project-chat", busy: true }, states), false);
  });
});
