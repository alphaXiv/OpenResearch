import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { ChatPart, SwarmMember, SwarmQuestion } from "@/api/api";
import { EMPTY_COMPOSER_STASH } from "@/utils/chat/composerStash";
import { showAlert } from "@/utils/showAlert";
import type { SendMessage } from "./useSendMessage";
import { useWorkspace } from "./useWorkspace";

export interface OperatorQuestions {
  swarmId: string;
  paused?: boolean;
  questions: SwarmQuestion[];
  members: SwarmMember[];
  hidden: boolean;
  focusId?: string | null;
  focusNonce?: number;
  onHide?: () => void;
  onInspectMember?: (member: SwarmMember) => void;
}

export type SwarmAnswer = ReturnType<typeof useAnswerSwarmQuestion>;

export function useAnswerSwarmQuestion(swarmQuestions: OperatorQuestions | null | undefined, askingNative: boolean) {
  const workspace = useWorkspace();
  const { composers } = workspace;
  const openSwarmQuestions = useMemo(
    () => (swarmQuestions && !swarmQuestions.hidden
      ? swarmQuestions.questions.filter((q) => q.status === "open" && q.audience === "operator")
      : []),
    [swarmQuestions],
  );
  const swarmMemberById = useMemo(
    () => new Map((swarmQuestions?.members ?? []).map((member) => [member.id, member])),
    [swarmQuestions?.members],
  );
  const [swarmQuestionSelectedId, setSwarmQuestionSelectedId] = useState<string | null>(null);
  const [swarmQuestionBusyKeys, setSwarmQuestionBusyKeys] = useState<ReadonlySet<string>>(() => new Set());
  const swarmFocusId = swarmQuestions?.focusId ?? null;
  const swarmFocusNonce = swarmQuestions?.focusNonce ?? 0;
  useEffect(() => {
    if (swarmFocusId && swarmFocusNonce > 0) setSwarmQuestionSelectedId(swarmFocusId);
  }, [swarmFocusId, swarmFocusNonce]);

  const activeSwarmQuestionIndex = useMemo(() => {
    if (askingNative || openSwarmQuestions.length === 0) return -1;
    if (swarmQuestionSelectedId) {
      const idx = openSwarmQuestions.findIndex((q) => q.id === swarmQuestionSelectedId);
      if (idx >= 0) return idx;
    }
    return 0;
  }, [askingNative, openSwarmQuestions, swarmQuestionSelectedId]);
  const activeSwarmQuestion = activeSwarmQuestionIndex >= 0 ? openSwarmQuestions[activeSwarmQuestionIndex] : null;
  const activeSwarmDraftKey = swarmQuestions && activeSwarmQuestion
    ? `swarm-question:${swarmQuestions.swarmId}:${activeSwarmQuestion.id}`
    : null;
  const activeSwarmDraft = useSyncExternalStore(composers.subscribe, () => composers.stashOf(activeSwarmDraftKey ?? ""));
  const activeSwarmPart = useMemo<ChatPart | null>(() => {
    if (!activeSwarmQuestion) return null;
    const sameTitleAndBody = activeSwarmQuestion.body.trim() === activeSwarmQuestion.title.trim();
    return {
      id: activeSwarmQuestion.id,
      type: "prompt",
      prompt: {
        kind: "question",
        header: activeSwarmQuestion.askerKind === "member" ? undefined : (sameTitleAndBody ? undefined : activeSwarmQuestion.title),
        question: sameTitleAndBody ? activeSwarmQuestion.title : activeSwarmQuestion.body,
        options: (activeSwarmQuestion.options ?? []).map((opt) => ({
          label: opt.label,
          description: opt.description ?? undefined,
        })),
        multiSelect: Boolean(activeSwarmQuestion.multiSelect),
        resolved: false,
      },
    };
  }, [activeSwarmQuestion]);
  const swarmQuestionBusy = activeSwarmDraftKey !== null && swarmQuestionBusyKeys.has(activeSwarmDraftKey);
  const swarmQuestionsPaused = Boolean(swarmQuestions?.paused);
  const submitSwarmAnswer = useCallback(
    async (answers: string[], note: string) => {
      if (!swarmQuestions || swarmQuestions.paused || !activeSwarmQuestion || !activeSwarmDraftKey || swarmQuestionBusyKeys.has(activeSwarmDraftKey)) return;
      const trimmed = note.trim();
      if (answers.length === 0 && !trimmed) return;
      const qid = activeSwarmQuestion.id;
      const key = activeSwarmDraftKey;
      setSwarmQuestionBusyKeys((prev) => new Set(prev).add(key));
      try {
        await workspace.api.answerSwarmQuestion(swarmQuestions.swarmId, qid, {
          answers,
          note: trimmed || undefined,
        });
        composers.edit(key, EMPTY_COMPOSER_STASH);
      } catch (error) {
        showAlert(error instanceof Error ? error.message : String(error), "error");
      } finally {
        setSwarmQuestionBusyKeys((prev) => {
          if (!prev.has(key)) return prev;
          const next = new Set(prev);
          next.delete(key);
          return next;
        });
      }
    },
    [swarmQuestions, activeSwarmQuestion, activeSwarmDraftKey, swarmQuestionBusyKeys, workspace.api, composers],
  );
  const pickSwarmOption = useCallback(
    (label: string) => {
      if (!activeSwarmQuestion || !activeSwarmDraftKey || swarmQuestionsPaused || swarmQuestionBusyKeys.has(activeSwarmDraftKey)) return;
      const key = activeSwarmDraftKey;
      const cur = composers.stashOf(key);
      if (activeSwarmQuestion.multiSelect) {
        const picked = cur.picked.includes(label)
          ? cur.picked.filter((item) => item !== label)
          : [...cur.picked, label];
        composers.edit(key, { picked });
        return;
      }
      composers.edit(key, { picked: [label] });
      void submitSwarmAnswer([label], cur.draft);
    },
    [activeSwarmQuestion, activeSwarmDraftKey, swarmQuestionsPaused, swarmQuestionBusyKeys, composers, submitSwarmAnswer],
  );
  const askDirectorFromSwarmQuestion = async (send: SendMessage) => {
    if (!activeSwarmQuestion || !activeSwarmDraftKey || swarmQuestionBusyKeys.has(activeSwarmDraftKey)) return;
    const text = activeSwarmDraft.draft.trim();
    if (!text) return;
    const qid = activeSwarmQuestion.id;
    const key = activeSwarmDraftKey;
    setSwarmQuestionBusyKeys((prev) => new Set(prev).add(key));
    try {
      await send({
        starter: `Re \`${qid}\`: ${text}`,
        answeringKey: key,
      });
    } finally {
      setSwarmQuestionBusyKeys((prev) => {
        if (!prev.has(key)) return prev;
        const next = new Set(prev);
        next.delete(key);
        return next;
      });
    }
  };

  return {
    openSwarmQuestions, activeSwarmQuestionIndex, activeSwarmQuestion, activeSwarmDraftKey, activeSwarmDraft, activeSwarmPart,
    askerMember: activeSwarmQuestion?.askerMemberId ? swarmMemberById.get(activeSwarmQuestion.askerMemberId) : undefined,
    swarmQuestionBusy, swarmQuestionsPaused, submitSwarmAnswer, pickSwarmOption, askDirectorFromSwarmQuestion,
  };
}
