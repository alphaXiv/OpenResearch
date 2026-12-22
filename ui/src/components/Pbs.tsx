import { useId, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import type { GpuMachine, LocalExperiment, PbsSettings } from "../api.gen";
import { m } from "../paraglide/messages.js";
import { mutCreateRun } from "../queries/projects";
import { useWorkspace } from "../workspace";
import { OptionPicker } from "./ModelPicker";
import { Button, Input } from "./ui";

const models = [
  { id: "1080Ti", label: "GTX 1080 Ti · 11 GB", codes: ["1:S", "2:D", "4:Q", "8:E"] },
  { id: "2080Ti", label: "RTX 2080 Ti · 11 GB", codes: ["1:s", "2:d", "4:q", "8:e"] },
  { id: "3080Ti", label: "RTX 3080 Ti · 12 GB", codes: ["1:G", "8:H"] },
  { id: "3090", label: "RTX 3090 · 24 GB", codes: ["1:A", "2:B", "4:C", "8:F"] },
  { id: "A40", label: "NVIDIA A40 · 48 GB", codes: ["1:a", "2:b", "4:c", "8:f"] },
  { id: "V100", label: "Tesla V100 · 16 GB", codes: ["8:V"] },
  { id: "K100ai", label: "K100ai DCU · 64 GB", codes: ["1:J", "8:K"] },
];

export const pbsFlavors = models.flatMap((model) => model.codes.map((id) => ({
  id, label: `${model.id} × ${id.split(":")[0]} (${id})`,
})));

function capacity(nodes: GpuMachine[]) {
  const slots = nodes.flatMap((node) => node.gpus);
  const total = nodes.reduce((sum, node) => sum + (node.total ?? node.gpus.length), 0);
  const free = slots.filter((slot) => slot.busy === false).length;
  return `${slots.length !== total || slots.some((slot) => slot.busy === null)
    ? m.pbs_unknown() : m.swarm_gpu_free({ count: free })} / ${total}`;
}

export function PbsInventory({ host, disabled }: { host: string; disabled: boolean }) {
  const ws = useWorkspace();
  const query = useQuery({
    queryKey: [...ws.workspaceScope(), "computeGpus", "pbs_job", host],
    queryFn: ({ signal }) => ws.api.getComputeGpus("pbs_job", signal),
    enabled: false,
    retry: false,
  });
  const groups = new Map<string, GpuMachine[]>();
  for (const node of query.data?.machines ?? []) {
    const label = models.find((model) => model.id === node.model)?.label ?? node.model ?? m.pbs_unknown();
    const group = groups.get(label) ?? [];
    group.push(node);
    groups.set(label, group);
  }
  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between gap-2">
        <h3 className="m-0">GPU · {host}</h3>
        <Button type="button" disabled={disabled || query.isFetching} onClick={() => void query.refetch()}>
          {query.isFetching ? m.swarm_gpu_reading() : m.settings_page_refresh()}
        </Button>
      </div>
      {query.error && <div className="error" role="alert">{query.error.message}</div>}
      {query.data === null && <div role="alert">{m.pbs_unknown()}</div>}
      {query.data && (
        <div role="status" className="flex flex-col gap-2 text-sm">
          <div className="flex flex-wrap justify-between gap-2">
            <time className="text-subtext">{new Date(query.data.sampledAt).toLocaleString()}</time>
            {groups.size > 0 && <strong>{capacity(query.data.machines)}</strong>}
          </div>
          {query.data.gaps.map((gap) => <div className="error" key={gap}>{gap}</div>)}
          {Array.from(groups, ([label, nodes]) => (
            <details key={label} className="border-b border-border py-1">
              <summary className="cursor-pointer">
                <span className="float-end tabular-nums">{capacity(nodes)}</span>{label}
              </summary>
              {nodes.map((node) => (
                <div key={node.name} className="flex justify-between gap-2 py-1 ps-4 text-subtext">
                  <span>{node.name}</span><span>{capacity([node])}</span>
                </div>
              ))}
            </details>
          ))}
        </div>
      )}
    </div>
  );
}

export function PbsFields({ value, disabled, locked, defaultImage, onChange }: {
  value: PbsSettings;
  disabled: boolean;
  locked?: boolean;
  defaultImage?: string;
  onChange: (value: PbsSettings) => void;
}) {
  const list = useId();
  const code = value.resource.replace(/^nodes=1:gpus=/, "");
  const model = models.find((item) => item.codes.includes(code));
  function select(next: string) {
    onChange({ ...value, resource: `nodes=1:gpus=${next}` });
  }
  return (
    <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
      <label className="flex min-w-0 flex-col gap-1">
        {m.pbs_model()}
        <OptionPicker variant="field" dropDown title={m.pbs_model()} disabled={disabled || locked}
          choices={models} value={model?.id ?? null} onSelect={(id) => {
            const next = models.find((item) => item.id === id);
            if (next) select(next.codes.find((item) => item[0] === code[0]) ?? next.codes[0]);
          }} />
      </label>
      <label className="flex min-w-0 flex-col gap-1">
        {m.pbs_count()}
        <OptionPicker variant="field" dropDown title={m.pbs_count()} disabled={disabled || locked}
          choices={(model?.codes ?? []).map((id) => ({ id, label: id.split(":")[0] }))}
          value={code} onSelect={select} />
      </label>
      <label className="flex min-w-0 flex-col gap-1">
        {m.settings_page_time_limit()} (HH:MM:SS)
        <Input required dir="ltr" disabled={disabled} value={value.walltime}
          pattern="[0-9]+:[0-5][0-9]:[0-5][0-9]" title={m.pbs_duration()}
          onChange={(event) => onChange({ ...value, walltime: event.target.value })} />
      </label>
      <label className="flex min-w-0 flex-col gap-1">
        {m.pbs_image()}
        <Input required dir="ltr" disabled={disabled} value={value.image} list={defaultImage ? list : undefined}
          onChange={(event) => onChange({ ...value, image: event.target.value })} />
        {defaultImage && <datalist id={list}><option value={defaultImage} /></datalist>}
      </label>
    </div>
  );
}

export function PbsSubmit({ experiment, active, onLaunched }: {
  experiment: LocalExperiment;
  active: boolean;
  onLaunched: (id: string) => void;
}) {
  const ws = useWorkspace();
  const compute = useQuery(ws.queries.getComputeSettingsQuery(experiment.projectId));
  const configured = compute.data?.targets.some((item) => item.id === "pbs" && item.configured && item.enabled);
  const [open, setOpen] = useState(false);
  const settings = useQuery({ ...ws.queries.getPbsSettingsQuery(), enabled: open && !!configured, retry: false });
  const [draft, setDraft] = useState<PbsSettings | null>(null);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const [warnings, setWarnings] = useState<string[]>([]);
  if (!configured) return null;
  const defaults = settings.data;
  const flavor = compute.data?.defaultBackend === "pbs" && !defaults?.lockResource && compute.data.defaultFlavor;
  const form = draft ?? (defaults && flavor ? { ...defaults, resource: flavor } : defaults);
  async function submit(value: PbsSettings) {
    if (pending || active) return;
    const [hours, minutes, seconds] = value.walltime.split(":").map(Number);
    const time = hours * 3600 + minutes * 60 + seconds;
    if (!Number.isSafeInteger(time) || time <= 0) {
      setError(m.pbs_duration());
      return;
    }
    setPending(true);
    setError("");
    try {
      const result = await mutCreateRun.runAsHeadlessPromise(ws, {
        experimentId: experiment.id, backend: "pbs", flavor: value.resource.replace(/^nodes=1:gpus=/, ""),
        timeout: `${time}s`, image: value.image.trim(),
      }, {});
      setWarnings(result.warnings);
      setOpen(false);
      setDraft(null);
      onLaunched(result.run.id);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setPending(false);
    }
  }
  return (
    <section className="mt-4 flex flex-col gap-3">
      {!active && !open && <Button className="self-start" onClick={() => setOpen(true)}>{m.pbs_submit()}</Button>}
      {warnings.map((warning) => <div role="status" key={warning}>{warning}</div>)}
      {open && (
        <form className="flex flex-col gap-3 rounded-lg border border-border p-4 text-sm"
          onSubmit={(event) => { event.preventDefault(); if (form) void submit(form); }}>
          <strong>{m.pbs_submit()}</strong>
          <code className="wrap-anywhere">{experiment.runCommand}</code>
          {settings.isPending && <span role="status">{m.common_loading()}</span>}
          {settings.error && <div role="alert" className="error">{settings.error.message}</div>}
          {form && (
            <>
              <PbsFields value={form} onChange={setDraft} disabled={pending} locked={defaults?.lockResource} defaultImage={defaults?.image} />
              <span className="text-subtext">{form.resource.replace(/^nodes=1:gpus=/, "")} · {m.pbs_queue()}</span>
              <PbsInventory host={form.host} disabled={pending} />
            </>
          )}
          {error && <div role="alert" className="error">{error}</div>}
          <div className="flex justify-end gap-2">
            <Button type="button" disabled={pending} onClick={() => { setOpen(false); setError(""); setDraft(null); }}>{m.common_cancel()}</Button>
            <Button type="submit" variant="primary" disabled={pending || active || !form || !!settings.error}>
              {pending ? m.common_loading() : m.common_submit()}
            </Button>
          </div>
        </form>
      )}
    </section>
  );
}
