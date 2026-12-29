import { useWorkspace } from "@/hooks/useWorkspace";
import { useEffect, useId, useRef, useState, type ReactNode, type Ref } from "react";
import { CircleCheck } from "lucide-react";
import type { AcpDefinition, Harness, HarnessSetupCommands, OpenCodeAnswer, OpenCodeFormField, OpenCodeSignIn } from "@/api/api";
import type { DialogContentProps } from "@/components/ui/dialogs";
import { m } from "@/paraglide/messages.js";
import { AcpAuth } from "./AcpAuthDialog";
import { DeviceCode, HarnessSetup, SignInSteps } from "./HarnessSetupDialog";
import { renderNote } from "@/components/chat/agentNote";
import { RefreshAgents, useAgentRefresh } from "./RefreshAgents";
import { Button, DialogActions, DialogContent, DialogTitle, Input, Spinner } from "@/components/ui";
import { canConfigureHarness } from "@/utils/harnesses";
import type { KeySignIn } from "@/utils/agentProviders";

export function KeyField({ method, name, value, disabled, onChange, inputRef }: {
  method?: KeySignIn;
  name: string;
  value: string;
  disabled: boolean;
  onChange: (value: string) => void;
  inputRef?: Ref<HTMLInputElement>;
}) {
  return (
    <div className="flex flex-col gap-2">
      <label className="grid gap-1.5 text-sm text-subtext">
        <span>{method?.plan ? m.add_agent_plan_key_label({ plan: method.plan }) : m.provider_key_label({ name: method?.platform ?? name })}</span>
        <Input ref={inputRef} type="password" autoComplete="off" spellCheck={false} value={value} disabled={disabled} onChange={(event) => onChange(event.target.value)} />
      </label>
      {method?.keyUrl && <a href={method.keyUrl} target="_blank" rel="noreferrer" className="self-start text-sm text-accent-blue-strong underline">{m.provider_key_get()}</a>}
    </div>
  );
}

export function SignedIn() {
  return <p role="status" className="m-0 flex items-center gap-2 text-sm"><CircleCheck size={16} className="text-accent-green" />{m.add_agent_signed_in()}</p>;
}

export function MethodList({ methods, disabled }: { methods: { label: string; detail: string; mark: ReactNode; select: () => void }[]; disabled: boolean }) {
  return <div className="grid gap-2">
    {methods.map((method, index) => (
      <button
        key={index}
        type="button"
        data-autofocus={index === 0 || undefined}
        disabled={disabled}
        onClick={method.select}
        className="flex items-center gap-3.5 rounded-xl border border-border bg-background px-4 py-3.5 text-start text-text outline-none hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus focus-visible:outline-offset-2 disabled:cursor-default disabled:opacity-50 [&>svg]:shrink-0 [&>svg]:text-subtext"
      >
        {method.mark}
        <span className="grid">
          <span className="text-sm font-medium">{method.label}</span>
          {method.detail && <span className="text-xs text-subtext">{method.detail}</span>}
        </span>
      </button>
    ))}
  </div>;
}

export function askedFields(fields: OpenCodeFormField[], answers: Partial<Record<string, OpenCodeAnswer>>) {
  return fields.filter((field) => (field.when ?? []).every((rule) => {
    const answer = answers[rule.key];
    return answer !== undefined && (rule.op === "eq") === (answer === rule.value);
  }));
}

export function SignInQuestions({ formId, fields, answers, disabled, onAnswer, onSubmit }: {
  formId: string;
  fields: OpenCodeFormField[];
  answers: Partial<Record<string, OpenCodeAnswer>>;
  disabled: boolean;
  onAnswer: (key: string, value: OpenCodeAnswer) => void;
  onSubmit: () => void;
}) {
  return <form id={formId} className="grid gap-5" onSubmit={(event) => { event.preventDefault(); onSubmit(); }}>
    {fields.map((field) => {
      const title = field.title ?? field.key;
      if (field.options?.length) {
        return <div key={field.key} role="radiogroup" aria-label={title} className="grid gap-2">
          <span className="text-sm text-subtext">{title}</span>
          {field.options.map((option, index) => (
            <button
              key={option.value}
              type="button"
              role="radio"
              aria-checked={answers[field.key] === option.value}
              data-autofocus={index === 0 || undefined}
              disabled={disabled}
              onClick={() => onAnswer(field.key, option.value)}
              className="flex items-center gap-3 rounded-xl border border-border bg-background px-4 py-3 text-start text-text outline-none hover:bg-surface focus-visible:outline-2 focus-visible:outline-focus aria-checked:border-primary aria-checked:bg-surface disabled:opacity-50"
            >
              <span aria-hidden="true" className="grid size-4 shrink-0 place-items-center rounded-full border border-border">
                {answers[field.key] === option.value && <span className="size-2 rounded-full bg-primary" />}
              </span>
              <span className="grid">
                <span className="text-sm font-medium">{option.label}</span>
                {option.description && <span className="text-xs text-subtext">{option.description}</span>}
              </span>
            </button>
          ))}
        </div>;
      }
      const numeric = field.type === "number" || field.type === "integer";
      return <label key={field.key} className="grid gap-1 text-sm text-subtext">
        <span>{title}</span>
        <Input
          type={numeric ? "number" : "text"}
          autoComplete="off"
          spellCheck={false}
          placeholder={field.placeholder}
          value={String(answers[field.key] ?? "")}
          disabled={disabled}
          onChange={(event) => onAnswer(field.key, numeric ? Number(event.target.value) : event.target.value)}
        />
        {field.description && <span className="text-xs">{field.description}</span>}
      </label>;
    })}
  </form>;
}

export function OAuthPanel({ signIn, disabled, onComplete, onRetry }: {
  signIn: OpenCodeSignIn;
  disabled: boolean;
  onComplete: () => void;
  onRetry: () => void;
}) {
  const { getOpenCodeSignIn, sendOpenCodeSignInCode } = useWorkspace().api;
  const codeId = useId();
  const [status, setStatus] = useState<{ status: "pending" | "complete" | "failed" | "expired"; message?: string }>({ status: "pending" });
  const [code, setCode] = useState("");
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
  const [misses, setMisses] = useState(0);
  const completeRef = useRef(onComplete);
  completeRef.current = onComplete;

  useEffect(() => {
    if (status.status !== "pending") return undefined;
    const controller = new AbortController();
    const timer = setTimeout(() => {
      void getOpenCodeSignIn(signIn.attempt, controller.signal).then((next) => {
        setMisses(0);
        setStatus(next);
        if (next.status === "complete") completeRef.current();
      }, (cause: unknown) => {
        if (controller.signal.aborted) return;
        if (misses < 4) setMisses(misses + 1);
        else setStatus({ status: "failed", message: cause instanceof Error ? cause.message : String(cause) });
      });
    }, 1500 * 2 ** misses);
    return () => { clearTimeout(timer); controller.abort(); };
  }, [signIn.attempt, status, misses, getOpenCodeSignIn]);

  const send = async () => {
    if (!code.trim() || sending) return;
    setSending(true);
    try {
      await sendOpenCodeSignInCode(signIn.attempt, code.trim());
      setSent(true);
    } catch (cause) {
      setStatus({ status: "failed", message: cause instanceof Error ? cause.message : String(cause) });
    } finally { setSending(false); }
  };

  const ended = status.status === "failed" || status.status === "expired";
  const deviceCode = signIn.mode === "auto" ? /\bcode:?\s+([A-Z0-9]{3,}(?:-[A-Z0-9]{3,})+)\b/i.exec(signIn.instructions)?.[1] : undefined;
  return <div className="flex flex-col gap-3">
    <SignInSteps url={signIn.url} message={deviceCode ? m.add_agent_oauth_device_steps : signIn.mode === "code" ? m.harness_setup_signin_steps_code : m.harness_setup_signin_steps} />
    {deviceCode ? <DeviceCode code={deviceCode} /> : signIn.mode === "auto" && signIn.instructions && <p className="m-0 text-sm text-subtext select-text wrap-anywhere">{renderNote(signIn.instructions)}</p>}
    {signIn.mode === "code" && !ended && (
      <form className="grid gap-1.5" onSubmit={(event) => { event.preventDefault(); void send(); }}>
        <label htmlFor={codeId} className="text-sm text-subtext">{m.harness_setup_signin_code()}</label>
        <div className="flex gap-2">
          <Input id={codeId} autoComplete="off" spellCheck={false} className="font-mono" value={code} disabled={disabled} onChange={(event) => { setCode(event.target.value); setSent(false); }} />
          <Button type="submit" disabled={!code.trim() || sending || sent || disabled}>{sending && <Spinner />}{m.chat_panel_send()}</Button>
        </div>
      </form>
    )}
    {ended ? (
      <p role="alert" className="m-0 flex flex-wrap items-center gap-2 text-sm text-accent-red">
        {status.message ?? (status.status === "expired" ? m.add_agent_oauth_expired() : m.add_agent_oauth_failed())}
        <Button size="small" onClick={onRetry} disabled={disabled}>{m.app_retry()}</Button>
      </p>
    ) : (
      <p role="status" className="m-0 flex min-h-5 items-center gap-2 text-sm text-subtext">
        <Spinner />{sent ? m.harness_setup_signin_checking_code() : m.harness_setup_signin_waiting()}
      </p>
    )}
  </div>;
}

export function OpenCodeSignInDialog({ name, first, start, confirm, cancel, isDisabled }: DialogContentProps<void> & {
  name: string;
  first: OpenCodeSignIn;
  start: () => Promise<OpenCodeSignIn>;
}) {
  const { cancelOpenCodeSignIn } = useWorkspace().api;
  const [signIn, setSignIn] = useState(first);
  const [error, setError] = useState<string | null>(null);
  return <DialogContent className="w-140 p-5 text-text">
    <DialogTitle className="m-0 mb-4 text-xl font-medium">{m.add_agent_sign_in_title({ name })}</DialogTitle>
    <OAuthPanel
      key={signIn.attempt}
      signIn={signIn}
      disabled={isDisabled}
      onComplete={() => confirm()}
      onRetry={() => { setError(null); start().then(setSignIn, (cause: unknown) => setError(cause instanceof Error ? cause.message : String(cause))); }}
    />
    {error && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{error}</p>}
    <div className="mt-5 flex justify-end">
      <Button onClick={() => { void cancelOpenCodeSignIn(signIn.attempt).catch(() => {}); cancel(); }} disabled={isDisabled}>{m.settings_page_cancel()}</Button>
    </div>
  </DialogContent>;
}

export function AgentSignIn({ harness, commands, remote, disabled, definition, formId, onReady, onEdit }: {
  harness: Harness;
  commands?: HarnessSetupCommands;
  remote: boolean;
  disabled: boolean;
  definition?: AcpDefinition;
  formId?: string;
  onReady: () => void;
  onEdit: (definition: AcpDefinition) => void;
}) {
  const [auth, setAuth] = useState<Harness | null>(null);
  const refresh = useAgentRefresh();

  if (auth || (harness.id.startsWith("acp:") && harness.installed && !harness.adapterMissing)) {
    return <AcpAuth harness={auth ?? harness} remote={remote} disabled={disabled} formId={formId} onReady={onReady} />;
  }
  if (canConfigureHarness(harness, remote, commands) && commands) {
    return <HarnessSetup key="setup" harness={harness} commands={commands} disabled={disabled} onReady={onReady} onAuth={setAuth} />;
  }
  const needsZCode = harness.logo === "zcode-acp-server" && !harness.installed && !harness.adapterMissing;
  return <div className="space-y-4">
    <p className="m-0 text-sm text-subtext" role="status">
      {needsZCode ? m.harness_zcode_required() : renderNote(harness.agentNote) ?? m.harness_install_help({ name: harness.name })}
    </p>
    {harness.setupUrl && (
      <p className="m-0 text-sm">
        <a href={needsZCode ? "https://zcode.z.ai/en/docs/install" : harness.setupUrl} target="_blank" rel="noreferrer" className="text-accent-blue-strong underline">{m.acp_setup_docs()}</a>
      </p>
    )}
    <DialogActions className="flex flex-wrap items-start gap-2">
      <RefreshAgents refresh={refresh} disabled={disabled} />
      {definition && !harness.setupUrl && <Button onClick={() => onEdit(definition)}>{m.activity_edit()}</Button>}
    </DialogActions>
  </div>;
}
