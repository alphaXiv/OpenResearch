import { useState } from "react";
import type { OpenCodeAnswer, OpenCodeFormField, OpenCodeSignIn } from "@/api/api";
import type { Integration } from "@/api/api.gen";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import type { AgentTile, OAuthSignIn } from "@/utils/agentProviders";

function askedFields(fields: OpenCodeFormField[], answers: Partial<Record<string, OpenCodeAnswer>>) {
  return fields.filter((field) => (field.when ?? []).every((rule) => {
    const answer = answers[rule.key];
    return answer !== undefined && (rule.op === "eq") === (answer === rule.value);
  }));
}

export function useOpenCodeOAuth({ integrations, run, freeNameFor, onNamed }: {
  integrations: Integration[] | undefined;
  run: (action: () => Promise<void>) => Promise<void>;
  freeNameFor: (base: string, except?: string) => string;
  onNamed: (name: string) => void;
}) {
  const { api } = useWorkspace();
  const [signIn, setSignIn] = useState<(OpenCodeSignIn & { replaced: boolean }) | null>(null);
  const [questions, setQuestions] = useState<{ signIn: OAuthSignIn; from: AgentTile; fields: OpenCodeFormField[] } | null>(null);
  const [answers, setAnswers] = useState<Partial<Record<string, OpenCodeAnswer>>>({});

  const start = (method: OAuthSignIn, from: AgentTile, answer?: Record<string, OpenCodeAnswer>) => run(async () => {
    const known = integrations ?? await api.getOpenCodeIntegrations();
    const target = known.find((item) => item.id === method.integration);
    const found = target?.methods.find((item) => item.type === "oauth" && (!method.method || item.id === method.method));
    const methodId = method.method ?? (found?.type === "oauth" ? found.id : undefined);
    if (!methodId) throw new Error(m.add_agent_oauth_unavailable({ name: from.name }));
    const fields = found?.type === "oauth" ? found.form : undefined;
    if (fields?.length && !answer) {
      setAnswers(Object.fromEntries(fields.flatMap((field) => field.default === undefined ? [] : [[field.key, field.default]])));
      setQuestions({ signIn: method, from, fields });
      return;
    }
    const recordName = freeNameFor(from.name, method.integration);
    setSignIn({ ...await api.startOpenCodeSignIn({ integration: method.integration, method: methodId, name: recordName, ...(answer ? { answer } : {}) }), replaced: Boolean(target?.connected) });
    onNamed(recordName);
  });

  const questionForm = () => {
    if (!questions) return null;
    const fields = askedFields(questions.fields, answers);
    const answered = Object.fromEntries(fields.flatMap((field) => {
      const answer = answers[field.key];
      return answer === undefined || answer === "" ? [] : [[field.key, answer]];
    }));
    return {
      fields,
      answers,
      complete: !fields.some((field) => field.required && !(field.key in answered)),
      answer: (key: string, value: OpenCodeAnswer) => setAnswers((current) => ({ ...current, [key]: value })),
      submit: () => start(questions.signIn, questions.from, answered),
    };
  };

  const cancel = async () => {
    if (signIn) await api.cancelOpenCodeSignIn(signIn.attempt).catch(() => {});
  };
  const clearSignIn = () => setSignIn(null);
  const clear = () => {
    clearSignIn();
    setQuestions(null);
  };

  return { signIn, questions: questionForm(), start, cancel, clearSignIn, clear };
}
