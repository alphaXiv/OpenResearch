import { useContext, useId, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Plus, X } from "lucide-react";

import {
  AI_DISCLOSURE_STAGES,
  AI_INVOLVEMENTS,
  AlphaXivNotConnectedError,
  modelLabel,
  type AiDisclosureStage,
  type AiInvolvement,
  type AlphaXivPublication,
} from "../api";
import { DialogError, type DialogContentProps } from "../dialog";
import { ltr } from "../i18n";
import { useMachines } from "../machineSelection";
import { m } from "../paraglide/messages.js";
import { useWorkspace, type Workspace } from "../workspace";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { useSignIn } from "./AccountChip";
import { LitSourceLogo } from "./LitSourceLogo";
import { useModelName } from "./pickerAgents";
import { Button, ButtonLink, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, IconButton, Input, SEGMENTED_CLASS_NAME, Spinner } from "./ui";

export type AlphaXivPublishTarget = { path: string; title?: string; newVersionOf?: string };

const HARNESS = "OpenResearch";
const MAX_TOOLS = 10;

export function alphaXivPublishTarget(output: string | undefined): AlphaXivPublishTarget | undefined {
  const line = (label: string) => new RegExp(`^${label}: (.+)$`, "m").exec(output ?? "")?.[1]?.trim() || undefined;
  const path = line("PDF");
  return path ? { path, title: line("Title"), newVersionOf: line("New version of") } : undefined;
}

const stageLabel = (stage: AiDisclosureStage) => ({
  idea: m.alphaxiv_publish_stage_idea(),
  literature: m.alphaxiv_publish_stage_literature(),
  experiments: m.alphaxiv_publish_stage_experiments(),
  analysis: m.alphaxiv_publish_stage_analysis(),
  writing: m.alphaxiv_publish_stage_writing(),
})[stage];

const involvementLabel = (involvement: AiInvolvement) => ({
  ai: m.alphaxiv_publish_involvement_ai(),
  mixed: m.alphaxiv_publish_involvement_mixed(),
  human: m.alphaxiv_publish_involvement_human(),
})[involvement];

type ToolRow = { model: string | null; contribution: string };

function PublishDialog({ confirm, cancel, cancelable, isDisabled, isPending, error, errorMessage, projectId, sessionId, target }: DialogContentProps<AlphaXivPublication> & {
  projectId: string;
  sessionId: string | undefined;
  target: AlphaXivPublishTarget;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const workspace = useWorkspace();
  const openSignIn = useSignIn();
  const { owner } = useMachines();
  const sessions = useQuery(workspace.queries.listChatSessionsQuery(projectId));
  const modelName = useModelName();
  const chat = sessions.data?.find((session) => session.id === sessionId);
  const chatModel = chat?.model ? modelName(chat) ?? modelLabel(chat.model) : "";

  const [title, setTitle] = useState(target.title ?? "");
  const [urlSlug, setUrlSlug] = useState("");
  const [newVersionOf, setNewVersionOf] = useState(target.newVersionOf ?? "");
  const [stages, setStages] = useState<Partial<Record<AiDisclosureStage, AiInvolvement>>>({});
  const [rows, setRows] = useState<ToolRow[]>([{ model: null, contribution: "" }]);

  const notConnected = error instanceof AlphaXivNotConnectedError;
  const { idea, literature, experiments, analysis, writing } = stages;
  const answered = idea && literature && experiments && analysis && writing ? { idea, literature, experiments, analysis, writing } : null;
  const usedAi = AI_DISCLOSURE_STAGES.some((stage) => stages[stage] && stages[stage] !== "human");
  const listed = usedAi
    ? rows.map((row) => ({ model: (row.model ?? chatModel).trim(), harness: HARNESS, contribution: row.contribution.trim() })).filter((tool) => tool.model || tool.contribution)
    : [];
  const toolsComplete = !usedAi || (listed.length > 0 && listed.every((tool) => tool.model && tool.contribution));
  const canSubmit = answered != null && toolsComplete;
  const fileName = target.path.split("/").pop() ?? target.path;

  const editRow = (index: number, edit: Partial<ToolRow>) => setRows(rows.map((row, at) => at === index ? { ...row, ...edit } : row));
  const choose = (stage: AiDisclosureStage, involvement: AiInvolvement) => setStages((current) => ({ ...current, [stage]: involvement }));
  const field = "flex flex-col gap-1.5 text-sm font-medium";
  const hint = "text-sm font-normal text-subtext";

  return (
    <DialogContent
      className="max-h-[85vh] w-xl overflow-y-auto"
      render={<form action="#" onSubmit={(event) => {
        event.preventDefault();
        if (!answered || !toolsComplete) return;
        confirm({
          title: title.trim() || undefined,
          urlSlug: urlSlug.trim() || undefined,
          newVersionOf: newVersionOf.trim() || undefined,
          aiDisclosure: {
            stages: answered,
            tools: listed,
          },
        });
      }} />}
    >
      <DialogHeader>
        <DialogTitle>{m.alphaxiv_publish_title()}</DialogTitle>
        <DialogDescription>{m.alphaxiv_publish_description({ file: ltr(fileName) })}</DialogDescription>
      </DialogHeader>
      <div className="mt-4 flex flex-col gap-4">
        <div className="flex flex-col gap-1.5">
          <label className={field}>
            {m.alphaxiv_publish_paper_title()}
            <Input value={title} disabled={isDisabled} aria-describedby={elementId("alphaxiv-title-hint")} onChange={(event) => setTitle(event.target.value)} />
          </label>
          <p id={elementId("alphaxiv-title-hint")} className={hint}>{m.alphaxiv_publish_paper_title_hint()}</p>
        </div>
        <fieldset className="m-0 flex flex-col gap-2 border-0 p-0">
          <legend className="mb-1 text-sm font-medium">{m.alphaxiv_publish_disclosure()}</legend>
          {AI_DISCLOSURE_STAGES.map((stage) => (
            <div key={stage} className="flex items-center justify-between gap-3">
              <span id={elementId(`alphaxiv-stage-${stage}`)} className="text-sm">{stageLabel(stage)}</span>
              <div role="radiogroup" aria-labelledby={elementId(`alphaxiv-stage-${stage}`)} className={SEGMENTED_CLASS_NAME}
                onKeyDown={(event) => {
                  const step = event.key === "ArrowRight" || event.key === "ArrowDown" ? 1 : event.key === "ArrowLeft" || event.key === "ArrowUp" ? -1 : 0;
                  if (!step || isDisabled) return;
                  event.preventDefault();
                  const at = AI_INVOLVEMENTS.findIndex((involvement) => involvement === stages[stage]);
                  const next = AI_INVOLVEMENTS[at < 0 ? (step > 0 ? 0 : AI_INVOLVEMENTS.length - 1) : (at + step + AI_INVOLVEMENTS.length) % AI_INVOLVEMENTS.length];
                  choose(stage, next);
                  event.currentTarget.querySelector<HTMLElement>(`[data-involvement="${next}"]`)?.focus();
                }}>
                {AI_INVOLVEMENTS.map((involvement, index) => (
                  <button key={involvement} type="button" role="radio" disabled={isDisabled} data-involvement={involvement}
                    aria-checked={stages[stage] === involvement}
                    tabIndex={stages[stage] === involvement || (!stages[stage] && index === 0) ? 0 : -1}
                    className={stages[stage] === involvement ? "active" : undefined}
                    onClick={() => choose(stage, involvement)}>
                    {involvementLabel(involvement)}
                  </button>
                ))}
              </div>
            </div>
          ))}
        </fieldset>
        {usedAi && (
          <fieldset className="m-0 flex flex-col gap-2 border-0 p-0">
            <legend className="mb-1 text-sm font-medium">{m.alphaxiv_publish_models()}</legend>
            {rows.map((row, index) => (
              <div key={index} className="flex items-start gap-2">
                <Input className="w-44 shrink-0" value={row.model ?? chatModel} disabled={isDisabled}
                  aria-label={m.alphaxiv_publish_model()}
                  onChange={(event) => editRow(index, { model: event.target.value })} />
                <Input className="min-w-0 flex-1" value={row.contribution} disabled={isDisabled}
                  aria-label={m.alphaxiv_publish_contribution()} placeholder={m.alphaxiv_publish_contribution_example()}
                  onChange={(event) => editRow(index, { contribution: event.target.value })} />
                {rows.length > 1 && (
                  <IconButton type="button" aria-label={m.alphaxiv_publish_remove_model()} data-tip={m.alphaxiv_publish_remove_model()} disabled={isDisabled}
                    onClick={() => setRows(rows.filter((_, at) => at !== index))}>
                    <X size={14} />
                  </IconButton>
                )}
              </div>
            ))}
            {rows.length < MAX_TOOLS && (
              <Button type="button" size="small" className="self-start" disabled={isDisabled}
                onClick={() => setRows([...rows, { model: "", contribution: "" }])}>
                <Plus size={14} />
                {m.alphaxiv_publish_add_model()}
              </Button>
            )}
          </fieldset>
        )}
        <details className="text-sm" open={Boolean(target.newVersionOf) || undefined}>
          <summary className="cursor-pointer text-subtext">{m.alphaxiv_publish_more_options()}</summary>
          <div className="mt-3 flex flex-col gap-3">
            <label className={field}>
              {m.alphaxiv_publish_address()}
              <span className="flex items-center gap-1.5" dir="ltr">
                <span className="shrink-0 text-sm font-normal text-subtext">alphaxiv.org/abs/</span>
                <Input value={urlSlug} disabled={isDisabled} spellCheck={false}
                  onChange={(event) => setUrlSlug(event.target.value)} />
              </span>
            </label>
            <div className="flex flex-col gap-1.5">
              <label className={field}>
                {m.alphaxiv_publish_new_version_of()}
                <Input value={newVersionOf} disabled={isDisabled} spellCheck={false} dir="ltr" placeholder="2501.01234"
                  aria-describedby={elementId("alphaxiv-version-hint")} onChange={(event) => setNewVersionOf(event.target.value)} />
              </label>
              <p id={elementId("alphaxiv-version-hint")} className={hint}>{m.alphaxiv_publish_new_version_of_hint()}</p>
            </div>
          </div>
        </details>
      </div>
      {notConnected && workspace === owner ? (
        <div role="alert" className="mt-3 flex items-center justify-between gap-3 rounded-lg border border-border bg-surface p-3">
          <p className="m-0 text-sm text-subtext">{m.alphaxiv_publish_connect_description()}</p>
          <Button type="button" className="shrink-0" onClick={(event) => openSignIn(true, event.currentTarget)}>{m.library_connect()}</Button>
        </div>
      ) : errorMessage != null && <DialogError>{errorMessage}</DialogError>}
      {!canSubmit && (
        <p id={elementId("alphaxiv-publish-blocked")} className="mt-3 mb-0 text-sm text-subtext">
          {answered == null ? m.alphaxiv_publish_answer_stages() : m.alphaxiv_publish_name_models()}
        </p>
      )}
      <DialogFooter>
        {cancelable && <Button type="button" onClick={cancel} disabled={isDisabled}>{m.common_cancel()}</Button>}
        <Button type="submit" variant="primary" disabled={!canSubmit || isDisabled}
          aria-describedby={!canSubmit ? elementId("alphaxiv-publish-blocked") : undefined}>
          {isPending && <Spinner />}
          {isPending ? m.alphaxiv_publish_publishing() : m.alphaxiv_publish_confirm()}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}

function PublishedNote({ url, inReview }: { url: string | undefined; inReview: boolean }) {
  return (
    <div className="flex flex-col items-start gap-3">
      <p className="m-0 text-sm text-subtext">{inReview ? m.alphaxiv_publish_in_review() : m.alphaxiv_publish_published()}</p>
      {url && <ButtonLink variant="primary" href={url} target="_blank" rel="noreferrer">{m.alphaxiv_publish_open()}</ButtonLink>}
    </div>
  );
}

export function showPublishToAlphaXiv(workspace: Workspace, projectId: string, sessionId: string | undefined, target: AlphaXivPublishTarget) {
  workspace.dialogs.showCustomDialog({
    component: PublishDialog,
    props: { projectId, sessionId, target },
    onConfirm: async (publication: AlphaXivPublication) => {
      const outcome = await workspace.api.publishToAlphaXiv(projectId, target.path, sessionId, publication);
      if (outcome.status === "published" || outcome.status === "in_review") {
        const inReview = outcome.status === "in_review";
        workspace.dialogs.showFormDialog(
          inReview ? m.alphaxiv_publish_in_review_title() : m.alphaxiv_publish_published_title(),
          () => <PublishedNote url={outcome.url} inReview={inReview} />,
        );
        return;
      }
      if (outcome.status === "rejected") {
        throw new Error(outcome.message ?? m.alphaxiv_publish_rejected());
      }
      throw new Error(outcome.message ?? m.alphaxiv_publish_failed());
    },
    onCancel: "close",
  });
}

export function PublishToAlphaXivButton({ projectId, sessionId, path }: { projectId: string; sessionId: string | undefined; path: string }) {
  const workspace = useWorkspace();
  return (
    <IconButton
      size="small"
      data-tip={m.alphaxiv_publish_action()}
      data-tip-align="end"
      aria-label={m.alphaxiv_publish_action()}
      onClick={() => showPublishToAlphaXiv(workspace, projectId, sessionId, { path })}
    >
      <LitSourceLogo source="alphaxiv" size={14} decorative framed={false} className="[&_svg_*]:fill-current" />
    </IconButton>
  );
}

export function AlphaXivPublishCard({ target, projectId, sessionId }: { target: AlphaXivPublishTarget; projectId: string; sessionId: string | undefined }) {
  const workspace = useWorkspace();
  const titleId = useId();
  const pathId = useId();
  return (
    <div className="flex w-full items-start gap-3 rounded-lg border border-border bg-background px-3 py-2.5">
      <span className="flex h-6 shrink-0 items-center text-subtext"><LitSourceLogo source="alphaxiv" decorative framed={false} className="[&_svg_*]:fill-current" /></span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span id={titleId} className="truncate text-base font-medium text-text">{m.alphaxiv_publish_card_title()}</span>
        <span id={pathId} className="truncate text-sm text-subtext" dir="ltr">{ltr(target.path)}</span>
      </span>
      <Button size="small" className="shrink-0" aria-describedby={`${titleId} ${pathId}`} onClick={() => showPublishToAlphaXiv(workspace, projectId, sessionId, target)}>
        {m.alphaxiv_publish_review()}
      </Button>
    </div>
  );
}
