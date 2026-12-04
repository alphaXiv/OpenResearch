import { useContext, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { BookUp, Plus, X } from "lucide-react";

import {
  AI_DISCLOSURE_STAGES,
  AlphaXivNotConnectedError,
  modelLabel,
  type AiDisclosureStage,
  type AiInvolvement,
  type AiTool,
  type AlphaXivPublication,
} from "../api";
import type { DialogContentProps } from "../dialog";
import { ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { useWorkspace, type Workspace } from "../workspace";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { useSignIn } from "./AccountChip";
import { useModelName } from "./pickerAgents";
import { Button, ButtonLink, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, IconButton, Input, SEGMENTED_CLASS_NAME, Spinner } from "./ui";

export type AlphaXivPublishTarget = { path: string; title?: string; newVersionOf?: string };

const HARNESS = "OpenResearch";
const MAX_TOOLS = 10;

export function alphaXivPublishTarget(argv: readonly string[] | null, output: string | undefined): AlphaXivPublishTarget | null {
  if (argv?.[0] !== "alphaxiv" || argv[1] !== "publish") return null;
  const path = /^PDF: (.+)$/m.exec(output ?? "")?.[1]?.trim();
  if (!path) return null;
  const flag = (name: string) => {
    const index = argv.findIndex((token) => token === name || token.startsWith(`${name}=`));
    if (index < 0) return undefined;
    return (argv[index].startsWith(`${name}=`) ? argv[index].slice(name.length + 1) : argv.at(index + 1))?.trim() || undefined;
  };
  return { path, title: flag("--title"), newVersionOf: flag("--new-version-of") };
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

function PublishDialog({ confirm, cancel, cancelable, isDisabled, isPending, errorMessage, projectId, sessionId, target }: DialogContentProps<AlphaXivPublication> & {
  projectId: string;
  sessionId: string | undefined;
  target: AlphaXivPublishTarget;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const workspace = useWorkspace();
  const openSignIn = useSignIn();
  const sessions = useQuery(workspace.queries.listChatSessionsQuery(projectId));
  const modelName = useModelName();
  const chat = sessions.data?.find((session) => session.id === sessionId);
  const chatModel = chat?.model ? modelName(chat) ?? modelLabel(chat.model) : "";

  const [title, setTitle] = useState(target.title ?? "");
  const [urlSlug, setUrlSlug] = useState("");
  const [newVersionOf, setNewVersionOf] = useState(target.newVersionOf ?? "");
  const [stages, setStages] = useState<Partial<Record<AiDisclosureStage, AiInvolvement>>>({});
  const [typedTools, setTools] = useState<AiTool[] | null>(null);
  const tools = typedTools ?? [{ model: chatModel, harness: HARNESS, contribution: "" }];

  const notConnected = errorMessage === m.alphaxiv_publish_connect_description();
  const answered = AI_DISCLOSURE_STAGES.every((stage) => stages[stage]);
  const usedAi = AI_DISCLOSURE_STAGES.some((stage) => stages[stage] && stages[stage] !== "human");
  const listed = tools.filter((tool) => tool.model.trim() || tool.contribution.trim());
  const toolsComplete = listed.every((tool) => tool.model.trim() && tool.contribution.trim()) && (!usedAi || listed.length > 0);
  const canSubmit = answered && toolsComplete;
  const fileName = target.path.split("/").pop() ?? target.path;

  const editTool = (index: number, edit: Partial<AiTool>) => setTools(tools.map((tool, at) => at === index ? { ...tool, ...edit } : tool));
  const field = "flex flex-col gap-1.5 text-sm font-medium";
  const hint = "text-sm font-normal text-subtext";

  return (
    <DialogContent
      className="max-h-[85vh] w-xl overflow-y-auto"
      render={<form action="#" onSubmit={(event) => {
        event.preventDefault();
        if (!canSubmit) return;
        confirm({
          title: title.trim() || undefined,
          urlSlug: urlSlug.trim() || undefined,
          newVersionOf: newVersionOf.trim() || undefined,
          aiDisclosure: {
            stages: {
              idea: stages.idea ?? "human",
              literature: stages.literature ?? "human",
              experiments: stages.experiments ?? "human",
              analysis: stages.analysis ?? "human",
              writing: stages.writing ?? "human",
            },
            tools: listed.map((tool) => ({ model: tool.model.trim(), harness: tool.harness, contribution: tool.contribution.trim() })),
          },
        });
      }} />}
    >
      <DialogHeader>
        <DialogTitle>{m.alphaxiv_publish_title()}</DialogTitle>
        <DialogDescription>{m.alphaxiv_publish_description({ file: ltr(fileName) })}</DialogDescription>
      </DialogHeader>
      <div className="mt-4 flex flex-col gap-4">
        <label className={field}>
          {m.alphaxiv_publish_paper_title()}
          <Input value={title} disabled={isDisabled} onChange={(event) => setTitle(event.target.value)} />
          <span className={hint}>{m.alphaxiv_publish_paper_title_hint()}</span>
        </label>
        <fieldset className="m-0 flex flex-col gap-2 border-0 p-0">
          <legend className="mb-1 text-sm font-medium">{m.alphaxiv_publish_disclosure()}</legend>
          {AI_DISCLOSURE_STAGES.map((stage) => (
            <div key={stage} className="flex items-center justify-between gap-3">
              <span id={elementId(`alphaxiv-stage-${stage}`)} className="text-sm">{stageLabel(stage)}</span>
              <div role="radiogroup" aria-labelledby={elementId(`alphaxiv-stage-${stage}`)} className={SEGMENTED_CLASS_NAME}>
                {(["ai", "mixed", "human"] as const).map((involvement) => (
                  <button key={involvement} type="button" role="radio" disabled={isDisabled}
                    aria-checked={stages[stage] === involvement}
                    className={stages[stage] === involvement ? "active" : undefined}
                    onClick={() => setStages((current) => ({ ...current, [stage]: involvement }))}>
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
            {tools.map((tool, index) => (
              <div key={index} className="flex items-start gap-2">
                <Input className="w-44 shrink-0" value={tool.model} disabled={isDisabled}
                  aria-label={m.alphaxiv_publish_model()} placeholder="Claude Opus 5.5"
                  onChange={(event) => editTool(index, { model: event.target.value })} />
                <Input className="min-w-0 flex-1" value={tool.contribution} disabled={isDisabled}
                  aria-label={m.alphaxiv_publish_contribution()} placeholder={m.alphaxiv_publish_contribution_example()}
                  onChange={(event) => editTool(index, { contribution: event.target.value })} />
                {tools.length > 1 && (
                  <IconButton type="button" aria-label={m.alphaxiv_publish_remove_model()} data-tip={m.alphaxiv_publish_remove_model()} disabled={isDisabled}
                    onClick={() => setTools(tools.filter((_, at) => at !== index))}>
                    <X size={14} />
                  </IconButton>
                )}
              </div>
            ))}
            {tools.length < MAX_TOOLS && (
              <Button type="button" size="small" className="self-start" disabled={isDisabled}
                onClick={() => setTools([...tools, { model: "", harness: HARNESS, contribution: "" }])}>
                <Plus size={14} />
                {m.alphaxiv_publish_add_model()}
              </Button>
            )}
          </fieldset>
        )}
        <details className="text-sm">
          <summary className="cursor-pointer text-subtext">{m.alphaxiv_publish_more_options()}</summary>
          <div className="mt-3 flex flex-col gap-3">
            <label className={field}>
              {m.alphaxiv_publish_address()}
              <span className="flex items-center gap-1.5" dir="ltr">
                <span className="shrink-0 text-sm font-normal text-subtext">alphaxiv.org/abs/</span>
                <Input value={urlSlug} disabled={isDisabled} spellCheck={false} placeholder="self-verifying-agents"
                  onChange={(event) => setUrlSlug(event.target.value)} />
              </span>
            </label>
            <label className={field}>
              {m.alphaxiv_publish_new_version_of()}
              <Input value={newVersionOf} disabled={isDisabled} spellCheck={false} dir="ltr" placeholder="2501.01234"
                onChange={(event) => setNewVersionOf(event.target.value)} />
              <span className={hint}>{m.alphaxiv_publish_new_version_of_hint()}</span>
            </label>
          </div>
        </details>
      </div>
      {notConnected ? (
        <div role="alert" className="mt-3 flex items-center justify-between gap-3 rounded-lg border border-border bg-surface p-3">
          <p className="m-0 text-sm text-subtext">{m.alphaxiv_publish_connect_description()}</p>
          <Button type="button" className="shrink-0" onClick={(event) => openSignIn(true, event.currentTarget)}>{m.library_connect()}</Button>
        </div>
      ) : errorMessage != null && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{errorMessage}</p>}
      {!canSubmit && (
        <p id={elementId("alphaxiv-publish-blocked")} className="mt-3 mb-0 text-sm text-subtext">
          {!answered ? m.alphaxiv_publish_answer_stages() : m.alphaxiv_publish_name_models()}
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

function PublishedNote({ url, inReview }: { url: string | null; inReview: boolean }) {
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
      let outcome;
      try {
        outcome = await workspace.api.publishToAlphaXiv(projectId, target.path, sessionId, publication);
      } catch (error) {
        if (error instanceof AlphaXivNotConnectedError) throw new Error(m.alphaxiv_publish_connect_description());
        throw error;
      }
      if (outcome.status === "published" || outcome.status === "in_review") {
        const inReview = outcome.status === "in_review";
        workspace.dialogs.showFormDialog(
          inReview ? m.alphaxiv_publish_in_review_title() : m.alphaxiv_publish_published_title(),
          () => <PublishedNote url={outcome.url} inReview={inReview} />,
        );
        return;
      }
      if (outcome.status === "rejected") {
        throw new Error(outcome.message ?? outcome.reason ?? m.alphaxiv_publish_rejected());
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
      data-tip={m.alphaxiv_publish_title()}
      data-tip-align="end"
      aria-label={m.alphaxiv_publish_title()}
      onClick={() => showPublishToAlphaXiv(workspace, projectId, sessionId, { path })}
    >
      <BookUp size={14} />
    </IconButton>
  );
}

export function AlphaXivPublishCard({ target, projectId, sessionId }: { target: AlphaXivPublishTarget; projectId: string; sessionId: string | undefined }) {
  const workspace = useWorkspace();
  return (
    <div className="flex w-full items-start gap-3 rounded-lg border border-border bg-background px-3 py-2.5">
      <span className="flex h-6 shrink-0 items-center text-subtext"><BookUp size={16} aria-hidden="true" /></span>
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        <span className="truncate text-base font-medium text-text">{m.alphaxiv_publish_card_title()}</span>
        <span className="truncate text-sm text-subtext" dir="ltr">{ltr(target.path)}</span>
      </span>
      <Button size="small" className="shrink-0" onClick={() => showPublishToAlphaXiv(workspace, projectId, sessionId, target)}>
        {m.create_project_review()}
      </Button>
    </div>
  );
}
