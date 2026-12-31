import { useState } from "react";
import type { OpenCodeAnswer, OpenCodeFormField, OpenCodeSignIn } from "@/api/api";
import type { Integration } from "@/api/api.gen";
import type { useNewAgentRecord } from "@/hooks/useNewAgentRecord";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import type { AgentTile, OAuthSignIn } from "@/utils/agentProviders";

function askedFields(fields: OpenCodeFormField[], answers: Partial<Record<string, OpenCodeAnswer>>) {
  return fields.filter((field) => (field.when ?? []).every((rule) => {
    const answer = answers[rule.key];
    return answer !== undefined && (rule.op === "eq") === (answer === rule.value);
  }));
}

export function useOpenCodeOAuth(record: ReturnType<typeof useNewAgentRecord>, integrations: Integration[] | undefined) {
  const { call } = useWorkspace();
  const [signIn, setSignIn] = useState<(OpenCodeSignIn & { replaced: boolean }) | null>(null);
  const [questions, setQuestions] = useState<{ method: OAuthSignIn; from: AgentTile; fields: OpenCodeFormField[] } | null>(null);
  const [answers, setAnswers] = useState<Partial<Record<string, OpenCodeAnswer>>>({});
  const fields = askedFields(questions?.fields ?? [], answers);
  const answered = Object.fromEntries(fields.flatMap((field) => {
    const answer = answers[field.key];
    return answer === undefined || answer === "" ? [] : [[field.key, answer]];
  }));

  const start = (method: OAuthSignIn, from: AgentTile, answer?: Record<string, OpenCodeAnswer>) => record.run("oauth", async () => {
    const known = integrations ?? await call("opencode.integrations", null, null);
    const target = known.find((item) => item.id === method.integration);
    const found = target?.methods.find((item) => item.type === "oauth" && (!method.method || item.id === method.method));
    const methodId = method.method ?? (found?.type === "oauth" ? found.id : undefined);
    if (!methodId) throw new Error(m.add_agent_oauth_unavailable({ name: from.name }));
    const form = found?.type === "oauth" ? found.form : undefined;
    const defaults = Object.fromEntries((form ?? []).flatMap((field) => field.default === undefined ? [] : [[field.key, field.default]]));
    if (form?.some((field) => !field.hidden) && !answer) {
      setAnswers(defaults);
      setQuestions({ method, from, fields: form });
      return;
    }
    const recordName = record.freeName(from.name, method.integration);
    setSignIn({ ...await call("opencode.signIn.start", null, { integration: method.integration, method: methodId, name: recordName, ...(form?.length ? { answer: answer ?? defaults } : {}) }), replaced: Boolean(target?.connected) });
    record.setName(recordName);
  });

  return {
    signIn,
    setSignIn,
    start,
    questions: questions && {
      fields: fields.filter((field) => !field.hidden),
      answers,
      complete: !fields.some((field) => field.required && !(field.key in answered)),
      answer: (key: string, value: OpenCodeAnswer) => setAnswers((current) => ({ ...current, [key]: value })),
      submit: () => start(questions.method, questions.from, answered),
    },
    reset: () => {
      setSignIn(null);
      setQuestions(null);
    },
  };
}
