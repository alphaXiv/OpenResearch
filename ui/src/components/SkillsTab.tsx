import { useWorkspace } from "../workspace";
import { type DialogContentProps } from "../dialog";
import { useQuery } from "@tanstack/react-query";

import { m } from "../paraglide/messages.js";
import {
  mutDeleteLatexTemplate,
  mutDeletePlugin,
  mutDeleteUserSkill,
  mutInstallPlugin,
  mutTogglePlugin,
  mutUpdateUserSkill,
  mutUploadLatexTemplate,
  mutUploadUserSkill,
} from "../queries/settings";
import { fmtBytes, ltr } from "../i18n";
import { Copy, Pencil, Puzzle, RefreshCw, Trash2, Upload, X } from "lucide-react";
import { useCallback, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { fmtNumber, timeAgo, type LatexTemplate, type PluginInfo, type UserSkill, type SkillDiscovery } from "../api";
import { Badge, Button, DialogContent, DialogTitle, IconButton, Input, Spinner, Switch, Textarea, Tooltip, showAlert } from "./ui";
import { copyToClipboard } from "../clipboard";

const MAX_UPLOAD_BYTES = 20 * 1024 * 1024;
const MAX_PLUGIN_UPLOAD_BYTES = 25 * 1024 * 1024;

const CARD_CLASS_NAME =
  "bg-background border border-border rounded-lg py-4 px-4.5 mb-4 [&_h3]:mt-0 [&_h3]:mx-0 [&_h3]:mb-2.5 [&_h3]:text-base [&_h3]:font-semibold [&_h3]:text-text";
const CARD_SUB_CLASS_NAME = "mt-0 mx-0 mb-3 text-sm leading-relaxed text-text";
const SKILL_ROW_CLASS_NAME =
  "flex items-start gap-3 py-2.5 border-t border-t-border first:border-t-0";
const SKILL_NAME_CLASS_NAME = "text-sm font-normal text-text";
const ROW_DETAIL_CLASS_NAME = "mt-1 mb-0 text-sm leading-relaxed text-text";

/** Read a File into base64 (strips the `data:...;base64,` prefix). */
function fileToBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const result = reader.result;
      if (typeof result !== "string") {
        reject(new Error("could not read file"));
        return;
      }
      const comma = result.indexOf(",");
      resolve(comma >= 0 ? result.slice(comma + 1) : result);
    };
    reader.onerror = () => reject(reader.error ?? new Error("could not read file"));
    reader.readAsDataURL(file);
  });
}

function isAcceptedName(name: string): boolean {
  const lower = name.toLowerCase();
  return lower.endsWith(".md") || lower.endsWith(".markdown") || lower.endsWith(".zip");
}

function DropZone({
  accept,
  busy,
  prompt,
  onFile,
}: {
  accept: string;
  busy: boolean;
  prompt: ReactNode;
  onFile: (file: File) => void;
}) {
  const [dragging, setDragging] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  return (
    <div
      className={`flex flex-col items-center justify-center gap-2 py-6.5 px-4.5 border-[1.5px] border-dashed rounded-md text-center text-sm text-text transition-[border-color,background] duration-120 ${
        busy ? "cursor-default" : "cursor-pointer"
        } ${
        dragging
          ? "border-text bg-surface text-text"
          : "border-border-variant bg-surface [&:hover]:border-border-hover-strong"
        }`}
      onDragOver={(e) => {
        e.preventDefault();
        setDragging(true);
      }}
      onDragLeave={() => setDragging(false)}
      onDrop={(e) => {
        e.preventDefault();
        setDragging(false);
        if (busy) return;
        const file = e.dataTransfer.files?.[0];
        if (file) onFile(file);
      }}
      onClick={() => {
        if (!busy) inputRef.current?.click();
      }}
      role="button"
      tabIndex={0}
      aria-disabled={busy}
      aria-busy={busy}
      onKeyDown={(e) => {
        if ((e.key === "Enter" || e.key === " ") && !busy) {
          e.preventDefault();
          inputRef.current?.click();
        }
      }}
    >
      <input
        ref={inputRef}
        type="file"
        accept={accept}
        hidden
        onChange={(e) => {
          const file = e.target.files?.[0];
          if (file) onFile(file);
          e.target.value = "";
        }}
      />
      {busy ? (
        <>
          <Spinner />
          <span>{m.skills_tab_uploading()}</span>
        </>
      ) : (
        <>
          <Upload size={20} strokeWidth={1.5} />
          <span>{prompt}</span>
        </>
      )}
    </div>
  );
}

/** Size and last-changed, shared by the skill and template rows. */
function RowMeta({ bytes, updatedAt }: { bytes: number; updatedAt: number }) {
  return (
    <div className="shrink-0 text-end whitespace-nowrap pt-0.5 text-xs text-subtext">
      {fmtBytes(bytes)}
      {updatedAt > 0 && <span className="text-muted"> · {timeAgo(updatedAt)}</span>}
    </div>
  );
}

function EditSkillDialog({
  name,
  content,
  beforeCancel,
  cancel,
  confirm,
  isDisabled: pending,
  isPending,
  errorMessage: error,
}: DialogContentProps<string> & {
  name: string;
  content: string;
  beforeCancel: { current: () => Promise<void> };
}) {
  const { showConfirmDialog } = useWorkspace().dialogs;

  const [value, setValue] = useState(content);
  const editorId = useId();
  const editorRef = useRef<HTMLTextAreaElement>(null);
  const dirtyRef = useRef(false);
  dirtyRef.current = value !== content;
  const pendingRef = useRef(pending);
  pendingRef.current = pending;
  beforeCancel.current = () => {
    if (pendingRef.current) return Promise.reject();
    if (!dirtyRef.current) return Promise.resolve();
    return new Promise<void>((resolve, reject) => {
      showConfirmDialog({
        title: m.skills_edit_skill(),
        description: m.skills_edit_discard_changes(),
        destructive: true,
        onConfirm: resolve,
        onCancel: reject,
      });
    });
  };

  return (
    <DialogContent
      initialFocus={editorRef}
      className="w-[52rem] max-h-[calc(100vh-2.5rem)] overflow-y-auto text-text"
      render={<form onSubmit={(event) => {
        event.preventDefault();
        if (value.trim() && !pending) confirm(value);
      }} />}
    >
      <div className="mb-1 flex items-center justify-between gap-3">
        <DialogTitle>{m.skills_edit_skill()}</DialogTitle>
        <IconButton type="button" aria-label={m.tour_close()} onClick={cancel} disabled={pending}>
          <X size={16} />
        </IconButton>
      </div>
      <p className="mt-0 mx-0 mb-3 text-sm text-subtext">
        {m.skills_edit_skill_description({ name: ltr(name) })}
      </p>
      <label htmlFor={editorId} className="sr-only">{m.skills_edit_skill_label({ name: ltr(name) })}</label>
      <Textarea
        id={editorId}
        ref={editorRef}
        value={value}
        disabled={pending}
        spellCheck={false}
        onChange={(event) => setValue(event.target.value)}
        className="min-h-96 resize-y font-mono text-sm leading-relaxed"
      />
      {error && <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">{error}</p>}
      <div className="mt-4 flex justify-end gap-2">
        <Button type="button" variant="ghost" onClick={cancel} disabled={pending}>{m.common_cancel()}</Button>
        <Button type="submit" variant="primary" disabled={pending || !value.trim()}>
          {isPending && <Spinner />}
          {m.common_save()}
        </Button>
      </div>
    </DialogContent>
  );
}

/** Uploaded skills can be edited or removed; discovered skills can be removed. */
function SkillRow({
  skill,
}: {
  skill: UserSkill;
}) {
  const workspace = useWorkspace();
  const { showCustomDialog, showConfirmDialog } = workspace.dialogs;
  const { getUserSkillContent } = workspace.api;

  const [loading, setLoading] = useState(false);

  const edit = useCallback(async () => {
    setLoading(true);
    try {
      const content = await getUserSkillContent(skill.name);
      const beforeCancel = { current: () => Promise.resolve() };
      showCustomDialog({
        component: EditSkillDialog,
        props: { name: skill.name, content, beforeCancel },
        onCancel: async () => { await beforeCancel.current(); },
        onConfirm: async (next) => {
          await mutUpdateUserSkill.runAsHeadlessPromise(workspace, skill.name, next, {});
        },
      });
    } catch (e) {
      showAlert(e instanceof Error ? e.message : String(e), "error");
    } finally {
      setLoading(false);
    }
  }, [skill.name]);

  return (
    <div className="flex items-center gap-2 py-1 border-t border-t-border first:border-t-0">
      <div className="flex-1 min-w-0 flex items-center gap-2">
        <span className={SKILL_NAME_CLASS_NAME}>{skill.name}</span>
        {skill.origin && <Badge size="small">{skill.origin}</Badge>}
      </div>
      <RowMeta bytes={skill.bytes} updatedAt={skill.updatedAt} />
      {!skill.origin && (
        <IconButton
          size="small"
          data-tip={m.skills_edit_skill()}
          data-tip-align="end"
          aria-label={m.skills_edit_skill_label({ name: ltr(skill.name) })}
          disabled={loading}
          onClick={() => void edit()}
        >
          <Pencil size={14} />
        </IconButton>
      )}
      <IconButton
        size="small"
        data-tip={skill.origin ? m.skills_remove_imported() : m.skills_tab_delete_skill()}
        data-tip-align="end"
        aria-label={skill.origin ? m.skills_remove_imported_label({ name: ltr(skill.name) }) : m.skills_delete_skill_label({ name: ltr(skill.name) })}
        disabled={loading}
        onClick={() => {
          showConfirmDialog({
            title: skill.origin ? m.skills_remove_imported() : m.skills_tab_delete_skill(),
            description: skill.origin ? m.skills_remove_imported_confirm({ name: ltr(skill.name) }) : m.skills_delete_skill_confirm({ name: ltr(skill.name) }),
            destructive: true,
            confirmLabel: skill.origin ? m.chat_panel_remove() : m.chat_panel_delete(),
            onConfirm: () => mutDeleteUserSkill.run(workspace, skill.name),
            onCancel: "close",
          });
        }}
      >
        <Trash2 size={14} />
      </IconButton>
    </div>
  );
}

function LatexTemplateRow({
  template,
}: {
  template: LatexTemplate;
}) {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;

  const support = template.supportFiles.length;
  return (
    <div className={SKILL_ROW_CLASS_NAME}>
      <div className="flex-1 min-w-0">
        <span className="text-base font-medium text-text">{template.name}</span>
        <p className={ROW_DETAIL_CLASS_NAME}>
          {template.entry}
          {support > 0 &&
            (support === 1
              ? m.skills_one_support_file()
              : m.skills_support_files({ count: fmtNumber(support) }))}
        </p>
      </div>
      <RowMeta bytes={template.bytes} updatedAt={template.updatedAt} />
      <IconButton
        data-tip={m.skills_tab_delete_template()}
        data-tip-align="end"
        aria-label={m.skills_delete_template_label({ name: ltr(template.name) })}
        onClick={() => {
          showConfirmDialog({
            title: m.skills_tab_delete_template(),
            description: m.skills_delete_template_confirm({ name: ltr(template.name) }),
            destructive: true,
            confirmLabel: m.chat_panel_delete(),
            onConfirm: () => mutDeleteLatexTemplate.run(workspace, template.name),
            onCancel: "close",
          });
        }}
      >
        <Trash2 size={14} />
      </IconButton>
    </div>
  );
}

function SkillDetectionDetails({ reports }: { reports: SkillDiscovery[] }) {
  const text = reports.map((report) => [
    `${report.agent}${report.origin === report.agent ? "" : ` (${report.origin})`} · ${report.path}`,
    `${report.status} · ${m.skills_detection_accepted({ count: fmtNumber(report.accepted) })}`,
    ...report.skipped.map((skip) => `  ${skip.path}: ${skip.reason}`),
  ].join("\n")).join("\n\n");

  return <details className="mt-3 border-t border-border pt-3">
    <summary className="w-fit cursor-pointer rounded-sm text-sm text-subtext focus-visible:outline-2 focus-visible:outline-focus">{m.skills_detection_details()}</summary>
    <Button className="my-2" size="small" onClick={() => void copyToClipboard(text)}>{m.skills_detection_copy()}</Button>
    <pre className="max-h-80 overflow-auto whitespace-pre-wrap break-words text-sm text-text" tabIndex={0}>{text}</pre>
  </details>;
}

/** Everything the agent can invoke with `/name`: skills uploaded here, and the
 * ones already installed in the user's coding agents, mirrored automatically. */
function SkillsCard() {
  const workspace = useWorkspace();
  const { listUserSkillsQuery } = workspace.queries;

  const skillsQuery = useQuery(listUserSkillsQuery());
  const skills = skillsQuery.data?.skills;
  const listRef = useRef<HTMLDivElement>(null);
  const [hasMoreAbove, setHasMoreAbove] = useState(false);
  const [hasMoreBelow, setHasMoreBelow] = useState(false);
  const updateScrollFade = useCallback(() => {
    const list = listRef.current;
    setHasMoreAbove(!!list && list.scrollTop > 1);
    setHasMoreBelow(!!list && list.scrollHeight - list.scrollTop - list.clientHeight > 1);
  }, []);

  useLayoutEffect(() => {
    updateScrollFade();
    const list = listRef.current;
    if (!list) return;
    const observer = new ResizeObserver(updateScrollFade);
    observer.observe(list);
    return () => observer.disconnect();
  }, [skills, updateScrollFade]);
  const refreshing = skillsQuery.isFetching;
  const loadError = skillsQuery.error?.message;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const refresh = () => {
    void skillsQuery.refetch();
    void workspace.queryClient.refetchQueries({ queryKey: ["plugins"], type: "active" });
  };

  const busyRef = useRef(false);
  const upload = useCallback(
    async (file: File) => {
      if (busyRef.current) return; // ignore a second drop/pick mid-upload
      setError(null);
      if (!isAcceptedName(file.name)) {
        setError(m.skills_upload_skill_error());
        return;
      }
      if (file.size > MAX_UPLOAD_BYTES) {
        setError(m.skills_file_too_large({ size: fmtBytes(MAX_UPLOAD_BYTES) }));
        return;
      }
      busyRef.current = true;
      setBusy(true);
      try {
        await mutUploadUserSkill.runAsHeadlessPromise(workspace, {
          filename: file.name,
          contentBase64: await fileToBase64(file),
        }, {});
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        busyRef.current = false;
        setBusy(false);
      }
    },
    [],
  );

  return (
    <section className={CARD_CLASS_NAME}>
      {/* Baseline-aligned so the heading's own bottom margin still spaces the card. */}
      <div className="flex items-baseline gap-2.5">
        <h3>{m.skills_tab_skills()}</h3>
        <Button className="ms-auto" size="small" onClick={refresh} disabled={refreshing}>
          <RefreshCw
            size={12}
            className={refreshing ? "animate-[spin_0.9s_linear_infinite]" : ""}
          />{" "}
          {m.settings_page_refresh()}
        </Button>
      </div>
      <p className={CARD_SUB_CLASS_NAME}>{m.skills_description()}</p>

      <DropZone
        accept=".md,.markdown,.zip"
        busy={busy}
        prompt={<><span>{m.skills_drop_skill()}</span><span className="block ps-4 mt-1 text-text">{m.skills_agent_alternative()}</span></>}
        onFile={(file) => void upload(file)}
      />

      {error && (
        <div role="alert" className="mt-2.5 text-base text-accent-red whitespace-pre-wrap">
          {error}
        </div>
      )}

      {loadError && (
        <div role="alert" className="pt-3 text-base text-accent-red">
          {m.skills_tab_could_not_load_skills()} {loadError}
        </div>
      )}
      {skills === undefined ? (loadError ? null : (
        <div className="flex items-center gap-2 pt-3 text-sm text-subtext">
          <Spinner /> {m.skills_tab_loading_skills()}
        </div>
      )) : skills.length === 0 ? (
        <div className="pt-3 text-sm text-subtext">{m.skills_tab_no_skills_yet()}</div>
      ) : (
        <div className="relative mt-1">
          <div ref={listRef} onScroll={updateScrollFade} className="flex flex-col max-h-120 overflow-y-auto overscroll-contain">
            {skills.map((s) => (
              <SkillRow key={s.name} skill={s} />
            ))}
          </div>
          {hasMoreAbove && (
            <div aria-hidden="true" className="pointer-events-none absolute inset-x-0 top-0 h-10 bg-gradient-to-b from-background to-transparent" />
          )}
          {hasMoreBelow && (
            <div aria-hidden="true" className="pointer-events-none absolute inset-x-0 bottom-0 h-10 bg-gradient-to-t from-background to-transparent" />
          )}
        </div>
      )}
      {skillsQuery.data?.discovery && <SkillDetectionDetails reports={skillsQuery.data.discovery} />}
    </section>
  );
}

/** LaTeX templates the `orx-paper` skill follows instead of its built-in
 * preamble — a conference class, a lab style. */
function LatexTemplatesCard() {
  const workspace = useWorkspace();
  const { listLatexTemplatesQuery } = workspace.queries;

  const templatesQuery = useQuery(listLatexTemplatesQuery());
  const templates = templatesQuery.data;
  const loadError = templatesQuery.error?.message;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const busyRef = useRef(false);
  const upload = useCallback(
    async (file: File) => {
      if (busyRef.current) return;
      setError(null);
      const lower = file.name.toLowerCase();
      if (!lower.endsWith(".tex") && !lower.endsWith(".zip")) {
        setError(m.skills_upload_template_error());
        return;
      }
      if (file.size > MAX_UPLOAD_BYTES) {
        setError(m.skills_file_too_large({ size: fmtBytes(MAX_UPLOAD_BYTES) }));
        return;
      }
      busyRef.current = true;
      setBusy(true);
      try {
        await mutUploadLatexTemplate.runAsHeadlessPromise(workspace, {
          filename: file.name,
          contentBase64: await fileToBase64(file),
        }, {});
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        busyRef.current = false;
        setBusy(false);
      }
    },
    [],
  );

  return (
    <section className={CARD_CLASS_NAME}>
      <h3>{m.skills_tab_la_te_x_templates()}</h3>
      <p className={CARD_SUB_CLASS_NAME}>{m.skills_templates_description()}</p>

      <DropZone
        accept=".tex,.zip"
        busy={busy}
        prompt={<><span>{m.skills_drop_template()}</span><span className="block ps-4 mt-1 text-text">{m.templates_agent_alternative()}</span></>}
        onFile={(file) => void upload(file)}
      />

      {error && (
        <div role="alert" className="mt-2.5 text-base text-accent-red whitespace-pre-wrap">
          {error}
        </div>
      )}

      {loadError && (
        <div role="alert" className="pt-3 text-base text-accent-red">
          {m.skills_tab_could_not_load_templates()} {loadError}
        </div>
      )}
      {templates === undefined ? (loadError ? null : (
        <div className="flex items-center gap-2 pt-3 text-sm text-subtext">
          <Spinner /> {m.skills_tab_loading_templates()}
        </div>
      )) : templates.length === 0 ? (
        <div className="pt-3 text-sm text-subtext">{m.skills_tab_no_templates_yet()}</div>
      ) : (
        <div className="flex flex-col mt-1">
          {templates.map((t) => (
            <LatexTemplateRow key={t.name} template={t} />
          ))}
        </div>
      )}
    </section>
  );
}

function PluginRow({ plugin }: { plugin: PluginInfo }) {
  const workspace = useWorkspace();
  const { showConfirmDialog } = workspace.dialogs;
  const viewerExtensions = plugin.viewers.flatMap((v) => v.extensions);

  return (
    <div className={SKILL_ROW_CLASS_NAME}>
      <div className="mt-0.5 flex size-7 shrink-0 items-center justify-center rounded-md border border-border-variant bg-surface text-subtext">
        <Puzzle size={15} />
      </div>
      <div className="flex-1 min-w-0">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-base font-medium text-text">{plugin.displayName}</span>
          {plugin.version && <span className="text-xs text-muted">v{plugin.version}</span>}
          <Badge size="small">{plugin.builtin ? m.plugins_builtin() : plugin.source}</Badge>
          {plugin.skills.length > 0 && (
            <Badge size="small">{m.plugins_badge_skills({ count: fmtNumber(plugin.skills.length) })}</Badge>
          )}
          {plugin.rulesCount > 0 && (
            <Badge size="small">{m.plugins_badge_rules({ count: fmtNumber(plugin.rulesCount) })}</Badge>
          )}
          {plugin.mcpServers.length > 0 && (
            <Badge size="small">{m.plugins_badge_mcp({ count: fmtNumber(plugin.mcpServers.length) })}</Badge>
          )}
          {plugin.templates.length > 0 && (
            <Badge size="small">{m.plugins_badge_templates({ count: fmtNumber(plugin.templates.length) })}</Badge>
          )}
          {viewerExtensions.length > 0 && (
            <Badge size="small">{viewerExtensions.join(" · ")}</Badge>
          )}
        </div>
        {plugin.description && <p className={ROW_DETAIL_CLASS_NAME}>{plugin.description}</p>}
        {plugin.suggestedPrompts.length > 0 && plugin.enabled && (
          <div className="mt-2 flex flex-wrap gap-1.5">
            {plugin.suggestedPrompts.map((prompt) => (
              <Tooltip key={prompt} interactive content={m.plugins_prompts_copy()}>
                <button
                  type="button"
                  onClick={() => {
                    void copyToClipboard(prompt);
                    showAlert(m.common_copied(), "info");
                  }}
                  className="inline-flex max-w-full cursor-pointer items-center gap-1.5 rounded-md border border-border-variant bg-surface px-2 py-0.5 text-xs text-subtext hover:border-border hover:text-text"
                >
                  <Copy size={11} className="shrink-0" />
                  <span className="truncate">{prompt}</span>
                </button>
              </Tooltip>
            ))}
          </div>
        )}
      </div>
      <div className="flex shrink-0 items-center gap-2 pt-0.5">
        <Switch
          checked={plugin.enabled}
          aria-label={m.plugins_toggle_label({ name: ltr(plugin.displayName) })}
          onClick={() => mutTogglePlugin.run(workspace, plugin.id, !plugin.enabled)}
        />
        {!plugin.builtin && (
          <IconButton
            size="small"
            data-tip={m.plugins_remove_title()}
            data-tip-align="end"
            aria-label={m.plugins_remove_title()}
            onClick={() => {
              showConfirmDialog({
                title: m.plugins_remove_title(),
                description: m.plugins_remove_confirm({ name: ltr(plugin.displayName) }),
                destructive: true,
                confirmLabel: m.chat_panel_remove(),
                onConfirm: () => mutDeletePlugin.run(workspace, plugin.id),
                onCancel: "close",
              });
            }}
          >
            <Trash2 size={14} />
          </IconButton>
        )}
      </div>
    </div>
  );
}

function PluginsCard() {
  const workspace = useWorkspace();
  const { listPluginsQuery } = workspace.queries;
  const pluginsQuery = useQuery(listPluginsQuery());
  const plugins = pluginsQuery.data;
  const loadError = pluginsQuery.error?.message;
  const [source, setSource] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const busyRef = useRef(false);

  const installFromSource = async () => {
    const trimmed = source.trim();
    if (!trimmed || busyRef.current) return;
    setError(null);
    busyRef.current = true;
    setBusy(true);
    try {
      await mutInstallPlugin.runAsHeadlessPromise(workspace, { source: trimmed }, {});
      setSource("");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  };

  const uploadZip = useCallback(async (file: File) => {
    if (busyRef.current) return;
    setError(null);
    if (!file.name.toLowerCase().endsWith(".zip")) {
      setError("Upload a .zip plugin archive containing plugin.json.");
      return;
    }
    if (file.size > MAX_PLUGIN_UPLOAD_BYTES) {
      setError(m.skills_file_too_large({ size: fmtBytes(MAX_PLUGIN_UPLOAD_BYTES) }));
      return;
    }
    busyRef.current = true;
    setBusy(true);
    try {
      await mutInstallPlugin.runAsHeadlessPromise(
        workspace,
        { filename: file.name, contentBase64: await fileToBase64(file) },
        {},
      );
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }, []);

  return (
    <section className={CARD_CLASS_NAME}>
      <h3>{m.plugins_title()}</h3>
      <p className={CARD_SUB_CLASS_NAME}>{m.plugins_description()}</p>

      <form
        className="mb-2.5 flex items-center gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          void installFromSource();
        }}
      >
        <Input
          value={source}
          disabled={busy}
          placeholder={m.plugins_source_placeholder()}
          aria-label={m.plugins_source_placeholder()}
          onChange={(event) => setSource(event.target.value)}
          className="flex-1 text-sm"
        />
        <Button type="submit" variant="primary" disabled={busy || !source.trim()}>
          {busy && <Spinner />}
          {m.plugins_install_action()}
        </Button>
      </form>

      <DropZone
        accept=".zip"
        busy={busy}
        prompt={m.plugins_drop_zip()}
        onFile={(file) => void uploadZip(file)}
      />

      {error && (
        <div role="alert" className="mt-2.5 text-sm text-accent-red whitespace-pre-wrap">
          {error}
        </div>
      )}

      {loadError && (
        <div role="alert" className="pt-3 text-sm text-accent-red">
          {loadError}
        </div>
      )}

      {plugins === undefined ? (
        loadError ? null : (
          <div className="flex items-center gap-2 pt-3 text-sm text-subtext">
            <Spinner /> {m.skills_tab_loading_skills()}
          </div>
        )
      ) : (
        <div className="mt-2 flex flex-col">
          {plugins.map((plugin) => (
            <PluginRow key={plugin.id} plugin={plugin} />
          ))}
        </div>
      )}
    </section>
  );
}

/** What the agent brings to every session: plugins (skills, MCP servers, rules,
 * templates, and custom artifact viewers), standalone skills, and LaTeX templates. */
export function SkillsTab() {
  return <><PluginsCard /><SkillsCard /><LatexTemplatesCard /></>;
}
