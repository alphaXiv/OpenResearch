import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { ChatPart, SwarmMember, SwarmQuestion } from "@/api/api";
import { useWorkspace } from "@/hooks/useWorkspace";
import { EMPTY_COMPOSER_STASH } from "@/utils/chat/composerStash";
import { errorText } from "@/utils/errorText";
import { showAlert } from "@/utils/showAlert";

export interface SwarmQuestionList {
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

export type SwarmQuestions = ReturnType<typeof useSwarmQuestions>;

export function useSwarmQuestions(list: SwarmQuestionList | null | undefined, chatIsAsking: boolean) {
  const { call, composers } = useWorkspace();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [busyKeys, setBusyKeys] = useState<ReadonlySet<string>>(() => new Set());
  const focusId = list?.focusId ?? null;
  const focusNonce = list?.focusNonce ?? 0;
  useEffect(() => {
    if (focusId && focusNonce > 0) setSelectedId(focusId);
  }, [focusId, focusNonce]);

  const open = chatIsAsking || !list || list.hidden ? []
    : list.questions.filter((question) => question.status === "open" && question.audience === "operator");
  const index = Math.max(0, open.findIndex((question) => question.id === selectedId));
  const question = open.at(index) ?? null;
  const key = list && question ? `swarm-question:${list.swarmId}:${question.id}` : null;
  const answer = useSyncExternalStore(composers.subscribe, () => composers.stashOf(key ?? ""));
  const part = useMemo<ChatPart | null>(() => {
    if (!question) return null;
    const sameTitleAndBody = question.body.trim() === question.title.trim();
    return {
      id: question.id,
      type: "prompt",
      prompt: {
        kind: "question",
        header: question.askerKind === "member" || sameTitleAndBody ? undefined : question.title,
        question: sameTitleAndBody ? question.title : question.body,
        options: (question.options ?? []).map(({ label, description }) => ({ label, description: description ?? undefined })),
        multiSelect: Boolean(question.multiSelect),
        resolved: false,
      },
    };
  }, [question]);
  const busy = key !== null && busyKeys.has(key);
  const paused = Boolean(list?.paused);

  const whileBusy = async (key: string, task: () => Promise<unknown>) => {
    setBusyKeys((keys) => new Set(keys).add(key));
    try {
      await task();
    } finally {
      setBusyKeys((keys) => new Set([...keys].filter((other) => other !== key)));
    }
  };
  const submit = async (picked: string[], draft: string) => {
    const note = draft.trim();
    if (!list || !question || !key || paused || busy || (picked.length === 0 && !note)) return;
    await whileBusy(key, () => call("swarms.answerQuestion", { id: list.swarmId, question_id: question.id }, { answers: picked, note: note || undefined })
      .then(() => composers.edit(key, EMPTY_COMPOSER_STASH), (error: unknown) => showAlert(errorText(error), "error")));
  };
  const pick = (label: string) => {
    if (!question || !key || paused || busy) return;
    const { picked, draft } = composers.stashOf(key);
    if (question.multiSelect) {
      composers.edit(key, { picked: picked.includes(label) ? picked.filter((item) => item !== label) : [...picked, label] });
      return;
    }
    composers.edit(key, { picked: [label] });
    void submit([label], draft);
  };
  const askDirector = async (send: (message: { starter: string; answeringKey: string }) => Promise<void>) => {
    const text = answer.draft.trim();
    if (!question || !key || busy || !text) return;
    await whileBusy(key, () => send({ starter: `Re \`${question.id}\`: ${text}`, answeringKey: key }));
  };

  return {
    question, key, part, index, total: open.length, answer, busy, paused, pick, submit, askDirector,
    asker: question?.askerMemberId ? list?.members.find((member) => member.id === question.askerMemberId) : undefined,
    onHide: list?.onHide, onInspectMember: list?.onInspectMember,
  };
}
