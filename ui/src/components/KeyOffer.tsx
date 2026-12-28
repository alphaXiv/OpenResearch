import { useEffect, useState, type ReactNode, type RefObject } from "react";
import { CircleCheck } from "lucide-react";
import type { SshKeySetUp } from "../api.gen";
import { autoDir, ltr } from "../i18n";
import { useMachines } from "../machineSelection";
import { m } from "../paraglide/messages.js";
import { ProgressBar } from "./ProgressBar";
import { Button, DialogActions, showAlert } from "./ui";

const AUTHORIZED_KEYS = "~/.ssh/authorized_keys";

const Heading = ({ children }: { children: ReactNode }) => <h2 className="m-0 text-lg font-semibold text-text">{children}</h2>;
const Text = ({ children }: { children: ReactNode }) => <p className="mt-1.5 mb-0 text-sm text-text">{children}</p>;
const Note = ({ children }: { children: ReactNode }) => <p className="mt-3 mb-0 text-sm text-subtext">{children}</p>;
const Code = ({ children }: { children: ReactNode }) => <code dir="ltr" className="font-mono text-xs text-text">{children}</code>;

function WithCode({ text }: { text: string }) {
  return text.split(/\u2066([^\u2069]*)\u2069/).map((part, index) => index % 2 ? <Code key={index}>{part}</Code> : part);
}

export function KeyRemovalNote({ host, publicKey }: { host: string; publicKey?: string | null }) {
  const ending = publicKey?.slice(-"12345678 openresearch".length) ?? "openresearch";
  return <WithCode text={m.ssh_key_remove_note({ host, ending: ltr(ending), file: ltr(AUTHORIZED_KEYS) })} />;
}

function CopyKey({ publicKey }: { publicKey: string }) {
  const [copied, setCopied] = useState(false);

  async function copy() {
    try {
      await navigator.clipboard.writeText(publicKey);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      showAlert(m.file_tree_clipboard_unavailable(), "error");
    }
  }

  return (
    <div className="mt-4 flex items-start gap-2">
      <code dir="ltr" className="block min-w-0 flex-1 break-all rounded-md border border-border bg-surface px-3 py-2 font-mono text-xs text-text">{publicKey}</code>
      <Button onClick={() => void copy()}>{copied ? m.remote_repair_copied() : m.ssh_key_copy()}</Button>
    </div>
  );
}

const FAILED_STEP: Record<NonNullable<SshKeySetUp["step"]>, (host: string) => string> = {
  make: () => m.ssh_key_failed_make(),
  add: (host) => m.ssh_key_failed_add({ host, file: ltr(AUTHORIZED_KEYS) }),
  check: (host) => m.ssh_key_failed_check({ host }),
  save: () => m.ssh_key_failed_save(),
};

export function KeyOffer({
  session,
  account,
  host,
  bodyRef,
  leaveLabel,
  isDisabled,
  onBusy,
  onLeave,
}: {
  session: string;
  account: string;
  host: string;
  bodyRef: RefObject<HTMLDivElement | null>;
  leaveLabel: string;
  isDisabled: boolean;
  onBusy: (busy: boolean) => void;
  onLeave: () => void;
}) {
  const { api } = useMachines().owner;
  const [setUp, setSetUp] = useState<SshKeySetUp | "working" | null>(null);

  useEffect(() => bodyRef.current?.focus(), [bodyRef, setUp]);

  async function start() {
    const before = setUp === "working" ? null : setUp;
    const show = (next: SshKeySetUp) => setSetUp({
      ...next,
      publicKey: next.publicKey ?? before?.publicKey ?? null,
      mayRemain: next.mayRemain || before?.mayRemain === true,
    });
    setSetUp("working");
    onBusy(true);
    try {
      show(await api.setUpSshKey(session, account));
    } catch (error) {
      const reason = error instanceof Error ? error.message : String(error);
      show({ result: "failed", step: null, reason, publicKey: null, mayRemain: false });
    } finally {
      onBusy(false);
    }
  }

  function decline() {
    api.stopSshKey(session, account, true).catch((error: unknown) => {
      showAlert(error instanceof Error ? error.message : String(error), "error");
    });
    onLeave();
  }

  if (setUp === "working") {
    return (
      <>
        <Heading>{m.ssh_key_working_title()}</Heading>
        <div role="status"><ProgressBar label={m.ssh_key_working()} /></div>
      </>
    );
  }

  if (setUp === null) {
    const places = [
      [m.ssh_key_private(), "~/.ssh/openresearch_ed25519"],
      [m.ssh_key_public({ account: ltr(account.replace(/:22$/, "")) }), AUTHORIZED_KEYS],
    ];
    return (
      <>
        <Heading>{m.ssh_key_offer_title()}</Heading>
        <Text>{m.ssh_key_offer_description({ host })}</Text>
        <dl className="mt-4 mb-0 grid gap-3 rounded-lg border border-border px-4 py-3">
          {places.map(([label, place]) => (
            <div key={place}>
              <dt className="break-words text-sm text-subtext">{label}</dt>
              <dd className="m-0 mt-0.5 break-all"><Code>{place}</Code></dd>
            </div>
          ))}
        </dl>
        <Note>{m.ssh_key_offer_caution()}</Note>
        <DialogActions>
          <Button disabled={isDisabled} onClick={decline}>{m.settings_page_not_now()}</Button>
          <Button variant="primary" disabled={isDisabled} onClick={() => void start()}>{m.ssh_key_set_up()}</Button>
        </DialogActions>
      </>
    );
  }

  const leave = <Button variant="primary" disabled={isDisabled} onClick={onLeave}>{leaveLabel}</Button>;
  const { result, step, reason, publicKey, mayRemain } = setUp;
  if (result === "done") {
    return (
      <div role="status">
        <h2 className="m-0 flex items-center gap-2 text-lg font-semibold text-text">
          <CircleCheck size={18} className="shrink-0 text-accent-green" aria-hidden="true" />
          {m.ssh_key_done_title()}
        </h2>
        <Text>{m.ssh_key_done_description({ host })}</Text>
        <Note>{m.ssh_key_done_stop({ host, rename: autoDir(m.machine_rename_action()), stop: autoDir(m.machine_key_stop()) })}</Note>
        <DialogActions>{leave}</DialogActions>
      </div>
    );
  }

  return (
    <>
      <div role="alert">
        {result === "wantsMore" ? (
          <>
            <Heading>{m.ssh_key_wants_more_title({ host })}</Heading>
            <Text>{m.ssh_key_wants_more_description()}</Text>
          </>
        ) : result === "refused" ? (
          <Heading>{m.ssh_key_refused_title({ host })}</Heading>
        ) : (
          <>
            <Heading>{m.ssh_key_failed_title()}</Heading>
            <Text>{step ? <WithCode text={FAILED_STEP[step](host)} /> : reason}</Text>
            {step && (
              <pre dir="ltr" className="my-4 whitespace-pre-wrap break-words rounded-md border border-border bg-surface px-3 py-2 font-mono text-xs text-text">{reason}</pre>
            )}
          </>
        )}
      </div>
      {publicKey && (result === "refused" || step === "add") && (
        <>
          <Text>{m.ssh_key_website()}</Text>
          <CopyKey publicKey={publicKey} />
        </>
      )}
      {mayRemain && <Note><KeyRemovalNote host={host} publicKey={publicKey} /></Note>}
      <DialogActions>
        {result !== "wantsMore" && <Button disabled={isDisabled} onClick={() => void start()}>{m.chat_try_again()}</Button>}
        {leave}
      </DialogActions>
    </>
  );
}
