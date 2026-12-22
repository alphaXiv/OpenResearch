import { useState } from "react";
import { useQuery, useMutation } from "@tanstack/react-query";
import { GitBranch, ListChecks } from "lucide-react";
import type { ChatSession } from "../api";
import type { ResearchRequest } from "../api.gen";
import type { DialogContentProps } from "../dialog";
import { m } from "../paraglide/messages.js";
import { useWorkspace } from "../workspace";
import { Button, DialogContent, Input, Textarea } from "./ui";
import { OptionPicker } from "./ModelPicker";

export function ResearchDialog({ source, messageId, confirm, cancel, isPending, errorMessage }: DialogContentProps<ResearchRequest> & {
  source: ChatSession;
  messageId: string;
}) {
  const workspace = useWorkspace();
  const experiments = useQuery(workspace.queries.listExperimentsQuery(source.projectId));
  const [requestId] = useState(() => crypto.randomUUID());
  const [title, setTitle] = useState("");
  const [task, setTask] = useState("");
  const [parent, setParent] = useState<string>();
  const [fullHistory, setFullHistory] = useState(false);
  const bases = (experiments.data ?? []).filter((exp) => !exp.archived);
  const own = bases.find((exp) => exp.id === source.researchBranch?.experimentId);
  const roots = bases.filter((exp) => !exp.parentExperimentId);
  const base = parent ?? own?.id ?? (roots.length === 1 ? roots[0].id : "");
  const valid = !base || bases.some((exp) => exp.id === base);
  return (
    <DialogContent className="max-h-[90vh] w-120 max-w-full overflow-y-auto p-5" aria-label={m.research_create()}>
      <form className="flex flex-col gap-4" onSubmit={(event) => {
        event.preventDefault();
        if (title.trim() && valid && !isPending && experiments.isSuccess) {
          confirm({ requestId, messageId, title, task, parentExperimentId: base || null, fullHistory });
        }
      }}>
        <h2 className="flex items-center gap-2 text-base font-medium"><GitBranch size={18} />{m.research_create()}</h2>
        <label className="flex flex-col gap-1 text-sm">
          {m.research_name()}
          <Input required maxLength={120} value={title} onChange={(e) => setTitle(e.target.value)} />
        </label>
        <label className="flex flex-col gap-1 text-sm">
          {m.research_task()}
          <Textarea rows={3} maxLength={4000} value={task} onChange={(e) => setTask(e.target.value)} />
        </label>
        <div className="flex flex-col gap-1 text-sm">
          {m.research_base()}
          {experiments.isPending ? m.common_loading() : experiments.error ? (
            <span role="alert" className="error">{experiments.error.message}</span>
          ) : (
            <OptionPicker
              choices={[{ id: "", label: m.research_root() }, ...bases.map((exp) => ({ id: exp.id, label: exp.title || exp.slug, description: exp.branchName }))]}
              value={base}
              title={m.research_base()}
              header={m.research_base()}
              variant="field"
              floating
              onSelect={setParent}
            />
          )}
        </div>
        <OptionPicker
          choices={[{ id: "summary", label: m.research_summary() }, { id: "full", label: m.research_full() }]}
          value={fullHistory ? "full" : "summary"}
          title={m.research_summary()}
          variant="field"
          floating
          onSelect={(value) => setFullHistory(value === "full")}
        />
        <p className="text-sm text-subtext">{m.research_hint()}</p>
        {errorMessage && <p role="alert" className="error">{errorMessage}</p>}
        <div className="flex justify-end gap-2">
          <Button type="button" disabled={isPending} onClick={cancel}>{m.common_cancel()}</Button>
          <Button type="submit" variant="primary" disabled={!title.trim() || !valid || !experiments.isSuccess || isPending}>
            {isPending ? m.common_loading() : m.research_create()}
          </Button>
        </div>
      </form>
    </DialogContent>
  );
}

export function ResearchActions({ session, sessions, open, insert }: {
  session: ChatSession;
  sessions: ChatSession[];
  open: (id: string) => void;
  insert: (text: string) => void;
}) {
  const workspace = useWorkspace();
  const parent = sessions.find((s) => s.id === session.researchBranch?.parentId);
  const children = sessions.filter((s) => s.researchBranch?.parentId === session.id);
  const summary = useMutation({
    mutationFn: async () => {
      const [runs, experiments] = await Promise.all([
        workspace.api.listRuns(session.projectId),
        workspace.api.listExperiments(session.projectId),
      ]);
      const recordsFor = (experimentId: string) => runs
        .filter((run) => run.experimentId === experimentId)
        .sort((a, b) => b.createdAt - a.createdAt)
        .map((run) => {
          const headline = run.monitor?.headline;
          return [
            run.id, run.status, run.commitSha?.slice(0, 12),
            run.exitCode == null ? null : { exitCode: run.exitCode },
            headline && { [headline.name]: headline.value },
            run.outcome?.reason, run.resultMarkdown?.slice(0, 1000),
          ].filter(Boolean).map((item) => typeof item === "string" ? item : JSON.stringify(item)).join(" · ");
        });
      const baselines = new Set<string>();
      const results = children.map((child) => {
        const link = child.researchBranch;
        if (!link) return "";
        const exp = experiments.find((item) => item.id === link.experimentId);
        if (exp?.parentExperimentId) baselines.add(exp.parentExperimentId);
        const records = recordsFor(link.experimentId);
        return [child.title, child.id, link.experimentId, exp?.parentExperimentId, link.baseCommit.slice(0, 12), exp?.description,
          ...(!exp ? [m.model_picker_unavailable()] : []), ...(records.length ? records : [m.run_not_started()])].filter(Boolean).join("\n");
      });
      const reference = Array.from(baselines, (id) => [m.research_base(), id, ...recordsFor(id)].join("\n"));
      return [...reference, ...results].join("\n\n");
    },
    onSuccess: (text) => insert([m.research_prompt(), text].join("\n\n")),
  });
  if (!parent && !children.length) return null;
  return (
    <div className="mb-2 flex flex-wrap items-center gap-2 text-sm">
      {parent && <Button type="button" size="small" onClick={() => open(parent.id)}><GitBranch size={14} />{m.research_parent()}</Button>}
      {children.length > 0 && (
        <Button type="button" size="small" disabled={summary.isPending} onClick={() => summary.mutate()}>
          <ListChecks size={14} />{summary.isPending ? m.common_loading() : m.research_collect()} ({children.length})
        </Button>
      )}
      {summary.error && <span role="alert" className="error">{summary.error.message}</span>}
    </div>
  );
}
