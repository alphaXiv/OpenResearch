import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ExternalLink, Plus, RefreshCw } from "lucide-react";
import { Button, ButtonLink, Input, LoadingRow, Spinner } from "@/components/ui";
import type { KaggleChange, KaggleAccount } from "@/api/api.gen";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { getLocale } from "@/paraglide/runtime.js";
import { ltr } from "@/utils/i18n";
import { SettingsCard } from "./SettingsCard";
import { useAction } from "./useAction";

const hardware = ["cpu", "gpu", "tpu"];

function hours(value: number) {
  return new Intl.NumberFormat(getLocale(), { style: "unit", unit: "hour", maximumFractionDigits: 2 }).format(value);
}

function timestamp(value: number) {
  return new Intl.DateTimeFormat(getLocale(), { dateStyle: "short", timeStyle: "short" }).format(value);
}

function Usage({ account, kind }: { account: KaggleAccount; kind: string }) {
  const q = account.quota?.resources.find((item) => item.kind === kind);
  if (!q) return <span className="grow text-xs text-subtext">{m.kaggle_unreported()}</span>;
  return (
    <div className="min-w-0 grow">
      <div className="flex flex-wrap justify-between gap-x-2 text-xs tabular-nums text-subtext">
        <span>{m.kaggle_used({ used: hours(q.used), total: hours(q.total) })}</span>
        {q.reserved != null && <span>{m.kaggle_reserved({ value: hours(q.reserved) })}</span>}
        <span className="font-medium text-text">{m.kaggle_left({ value: hours(q.remaining) })}</span>
      </div>
      {q.total > 0 && <progress aria-label={kind.toUpperCase()} max={q.total} value={Math.min(q.used, q.total)} className="mt-1 block h-1.5 w-full accent-primary" />}
    </div>
  );
}

type EditState = { dirty: boolean; saving: boolean };

export function KaggleSection({ onEditState }: { onEditState: (state: EditState) => void }) {
  const ws = useWorkspace();
  const options = ws.queries.getKaggleSettingsQuery();
  const query = useQuery(options);
  const { run, busy, error, setError } = useAction();
  const [editing, setEditing] = useState<string | null>(null);
  const [enabled, setEnabled] = useState(["cpu"]);
  const [token, setToken] = useState("");
  const saving = busy !== null;
  const accounts = query.data?.accounts ?? [];
  const showForm = editing !== null || accounts.length === 0;
  const dirty = Boolean(token || editing || (showForm && (enabled.length !== 1 || enabled[0] !== "cpu")));
  useEffect(() => onEditState({ dirty, saving }), [dirty, saving, onEditState]);

  function edit(account?: KaggleAccount) {
    setToken("");
    setEnabled(account?.enabled ?? ["cpu"]);
    setEditing(account?.username ?? "");
    setError(null);
  }

  function close() {
    setToken("");
    setEditing(null);
    setEnabled(["cpu"]);
    setError(null);
  }

  async function change(request: KaggleChange) {
    await ws.queryClient.cancelQueries({ queryKey: options.queryKey });
    const result = await ws.call("settings.setKaggle", null, request);
    ws.setScopedQueryData(options.queryKey, result);
    await ws.queryClient.invalidateQueries({ queryKey: ws.queries.getComputeSettingsQuery().queryKey.slice(0, -1) });
    close();
  }

  function confirm(request: KaggleChange, title: string, description: string, confirmLabel: string) {
    ws.dialogs.showConfirmDialog({
      title, description, confirmLabel,
      destructive: request.action === "remove" || request.action === "stop",
      onConfirm: () => run(request.action, () => change(request)),
      onCancel: "close",
    });
  }

  if (query.isPending) return <LoadingRow><Spinner /> {m.common_loading()}</LoadingRow>;
  if (!query.data) return <div role="alert">{query.error.message} <Button onClick={() => void query.refetch()}>{m.settings_page_refresh()}</Button></div>;

  return (
    <div className="flex flex-col gap-3 text-sm">
      <p className="m-0 text-subtext">{m.kaggle_intro()}</p>
      {!showForm && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Button disabled={saving} onClick={() => edit()}><Plus size={14} />{m.kaggle_add()}</Button>
          <Button variant="ghost" size="small" disabled={saving || query.isFetching} onClick={() => void run("refresh", () => change({ action: "refresh" }))}>
            <RefreshCw size={14} />{m.settings_page_refresh()}
          </Button>
        </div>
      )}
      {showForm && (
        <form className="flex flex-col gap-3" onSubmit={(event) => {
          event.preventDefault();
          if (saving || !enabled.length || (!editing && !token.trim())) return;
          void run("save", () => change(editing
            ? { action: "update", username: editing, enabled, token: token.trim() || null }
            : { action: "add", enabled, token: token.trim() }));
        }}>
          {editing && <strong dir="ltr">@{editing}</strong>}
          <div className="flex flex-wrap items-end gap-2">
            <label className="min-w-0 grow font-medium">
              {editing ? m.kaggle_replace() : m.kaggle_token()}
              <Input className="mt-1" type="password" autoComplete="new-password" disabled={saving}
                value={token} onChange={(event) => setToken(event.target.value)} />
            </label>
            <ButtonLink href="https://www.kaggle.com/settings/api" target="_blank" rel="noreferrer">
              {m.kaggle_get()}<ExternalLink size={14} />
            </ButtonLink>
          </div>
          <fieldset className="m-0 flex flex-wrap gap-x-5 border-0 p-0" disabled={saving}>
            <legend className="mb-1 font-medium">{m.kaggle_allowed()}</legend>
            {hardware.map((kind) => (
              <label key={kind} className="flex min-h-8 cursor-pointer items-center gap-2">
                <input type="checkbox" checked={enabled.includes(kind)}
                  onChange={(event) => setEnabled(event.target.checked ? [...enabled, kind] : enabled.filter((item) => item !== kind))} />
                {kind.toUpperCase()}
              </label>
            ))}
          </fieldset>
          <div className="flex flex-wrap justify-end gap-2">
            {accounts.length > 0 && <Button type="button" disabled={saving} onClick={close}>{m.common_cancel()}</Button>}
            <Button type="submit" variant="primary" disabled={saving || !enabled.length || (!editing && !token.trim())}>
              {editing ? m.common_save() : m.settings_connect()}
            </Button>
          </div>
        </form>
      )}
      {saving && <div role="status" className="flex items-center gap-2"><Spinner />{busy === "save" ? m.common_saving() : m.common_checking()}</div>}
      {(error || query.error) && <div role="alert" className="text-accent-red">{error ?? query.error?.message}</div>}
      {!showForm && accounts.map((account) => {
        const { username, quota } = account;
        const reset = quota?.refreshAt ? Date.parse(quota.refreshAt) : NaN;
        return (
          <SettingsCard key={username} role="group" aria-label={username} className="mb-0">
            <div className="flex flex-wrap items-center gap-2">
              <strong className="me-auto wrap-anywhere" dir="ltr">@{username}</strong>
              <Button variant="ghost" size="small" disabled={saving} onClick={() => edit(account)}>{m.file_viewer_edit()}</Button>
              {!account.sessions.length && <Button variant="ghost" size="small" disabled={saving} onClick={() =>
                confirm({ action: "remove", username }, m.remote_disconnect(), m.kaggle_remove({ user: ltr(username) }), m.remote_disconnect())}>
                {m.remote_disconnect()}
              </Button>}
            </div>
            {account.error && <p role="alert" className="text-accent-red">{account.error}</p>}
            {hardware.map((kind) => {
              const session = account.sessions.find((s) => s.kind === kind);
              const allowed = account.enabled.includes(kind);
              if (!allowed && !session && !quota?.resources.some((q) => q.kind === kind)) return null;
              const start = m.kaggle_start({ type: kind.toUpperCase() });
              const exhausted = quota?.resources.some((q) => q.kind === kind && q.remaining <= 0);
              return (
                <div key={kind} className="mt-3 flex flex-wrap items-center gap-3">
                  <span className="w-9 font-medium">{kind.toUpperCase()}</span>
                  <Usage account={account} kind={kind} />
                  {session ? (
                    <div className="flex items-center gap-2">
                      <span className="text-xs text-subtext" dir="ltr">#{session.sessionId}</span>
                      <span role="status">{session.status === "ready" ? m.settings_page_ready() : session.status === "running" ? m.status_running() : session.status === "starting" ? m.status_starting() : session.status === "failed" ? m.status_failed() : m.model_picker_unavailable()}</span>
                      {!session.runId && <Button size="small" disabled={saving} onClick={() =>
                        confirm({ action: "stop", username, kind, session: session.sessionId }, m.common_stop(), m.kaggle_stop({ id: ltr(session.sessionId) }), m.common_stop())}>
                        {m.common_stop()}
                      </Button>}
                    </div>
                  ) : !allowed ? (
                    <span className="text-xs text-subtext">{m.kaggle_disabled()}</span>
                  ) : (
                    <Button size="small" disabled={saving || exhausted || (kind !== "cpu" && !quota?.resources.some((q) => q.kind === kind))} onClick={() =>
                      confirm({ action: "start", username, kind }, start, m.kaggle_cost({ user: ltr(username), type: kind.toUpperCase() }), start)}>
                      {start}
                    </Button>
                  )}
                </div>
              );
            })}
            {quota && <div className="mt-3 flex flex-wrap justify-between gap-1 text-xs text-subtext">
              <span>{m.kaggle_checked({ value: timestamp(quota.checkedAt) })}</span>
              {Number.isFinite(reset) && <span>{m.kaggle_reset({ value: timestamp(reset) })}</span>}
            </div>}
          </SettingsCard>
        );
      })}
    </div>
  );
}
