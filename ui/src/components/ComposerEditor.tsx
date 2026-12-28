import { defaultKeymap, history, historyKeymap, insertNewlineAndIndent } from "@codemirror/commands";
import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { languages } from "@codemirror/language-data";
import {
  Compartment,
  EditorState,
  Prec,
  StateEffect,
  StateField,
  type Extension,
  type Range,
} from "@codemirror/state";
import {
  Decoration,
  EditorView,
  WidgetType,
  keymap,
  placeholder as placeholderText,
  type DecorationSet,
} from "@codemirror/view";
import { Folder, MessageSquare } from "lucide-react";
import {
  useContext,
  useEffect,
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type Ref,
} from "react";
import { createPortal } from "react-dom";
import { createRoot, type Root } from "react-dom/client";

import type { CitedMessage, HarnessId, SkillInfo } from "../api";
import { fmtBytes, ltr } from "../i18n";
import { CITED_ID, refLabel } from "../agentMessages";
import { commandDisplayName } from "../composerCommands";
import {
  ATTACHMENT_KINDS,
  ATTACHMENT_TOKEN,
  attachmentToken,
  isAudioType,
  isPdfType,
  isPictureType,
  isVideoType,
  readAttachmentText,
  type AttachmentUploads,
  type ComposerAttachment,
} from "../composerStash";
import { PAPER_LINK, splitMentionPath } from "../fileMentions";
import { livePreview, pointerSelection, revealChanged, revealedSpan } from "../markdownLivePreview";
import { m } from "../paraglide/messages.js";
import { useWorkspace, WorkspaceContext, type Workspace } from "../workspace";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { AttachmentModal } from "./AttachmentModal";
import { FileTypeIcon } from "./FileTypeIcon";
import { HarnessLogo } from "./HarnessLogo";
import { LitSourceLogo } from "./LitSourceLogo";
import { mediaUnavailable } from "./MediaUnavailable";
import { Picture } from "./Picture";
import { ResizeHandle } from "./ResizeHandle";
import { CommandIcon, SkillPreviewCard } from "./SkillChips";

export interface ChipSource {
  isCommand: (name: string) => boolean;
  skill: (name: string) => SkillInfo | undefined;
  message: (ref: string) => CitedMessage | undefined;
  chat: (id: string) => { title: string; harness: HarnessId } | undefined;
  isPath: (path: string) => boolean;
  attachment: (id: number) => ComposerAttachment | undefined;
  uploads?: AttachmentUploads;
}

type Chip =
  | { kind: "command"; name: string; previewable: boolean }
  | { kind: "file"; path: string }
  | { kind: "message"; ref: string; cited: CitedMessage }
  | { kind: "chat"; id: string; title: string; harness: HarnessId }
  | { kind: "paper"; title: string; url: string }
  | { kind: "attachment"; attachment: ComposerAttachment };

const CHIP_TOKEN = new RegExp(
  [
    String.raw`\[(?:${ATTACHMENT_KINDS}) #(?<attachment>\d+)\]`,
    PAPER_LINK.source,
    `(?<cited>${CITED_ID.source})`,
    String.raw`(?<=^|\s)(?:\/(?<command>[^\s/]+)|@"(?<quotedPath>[^"\n]+)"|@(?<path>\S+))(?=\s|$)`,
  ].join("|"),
  "g",
);

function findChips(text: string, source: ChipSource): { from: number; to: number; chip: Chip }[] {
  const chips: { from: number; to: number; chip: Chip }[] = [];
  for (const match of text.matchAll(CHIP_TOKEN)) {
    const groups: Partial<Record<string, string>> = match.groups ?? {};
    const { attachment: attachmentId, paperTitle, paperUrl, cited, command, quotedPath, path } = groups;
    let chip: Chip | null = null;
    if (attachmentId) {
      const attachment = source.attachment(Number(attachmentId));
      if (attachment) chip = { kind: "attachment", attachment };
    } else if (paperTitle && paperUrl) {
      chip = { kind: "paper", title: paperTitle, url: paperUrl };
    } else if (cited?.startsWith("msg_")) {
      const message = source.message(cited);
      if (message) chip = { kind: "message", ref: cited, cited: message };
    } else if (cited) {
      const chat = source.chat(cited);
      if (chat) chip = { kind: "chat", id: cited, ...chat };
    } else if (command) {
      const name = command.toLowerCase();
      if (source.isCommand(name)) chip = { kind: "command", name, previewable: source.skill(name) !== undefined };
    } else {
      const target = quotedPath ?? path;
      if (target !== undefined && source.isPath(target)) chip = { kind: "file", path: target };
    }
    if (chip) chips.push({ from: match.index, to: match.index + match[0].length, chip });
  }
  return chips;
}

function chipKey(chip: Chip): string {
  if (chip.kind === "command") return `/${chip.name}`;
  if (chip.kind === "file") return `@${chip.path}`;
  if (chip.kind === "message") return chip.ref;
  if (chip.kind === "chat") return chip.id;
  return chip.kind === "paper" ? chip.url : `#${chip.attachment.id}`;
}

const CHIP_CLASS =
  "mx-px mt-[3px] inline-flex h-5 max-w-64 items-center gap-1 rounded-md border px-1.5 align-top text-sm leading-4.5 whitespace-nowrap";

const isImageChip = (chip: Chip) => chip.kind === "attachment" && isPictureType(chip.attachment.mediaType);

function ChipContent({ chip }: { chip: Exclude<Chip, { kind: "attachment" }> }) {
  if (chip.kind === "command") {
    return (
      <>
        <CommandIcon name={chip.name} className="size-3.5 shrink-0" />
        <span className="min-w-0 truncate">{commandDisplayName(chip.name)}</span>
      </>
    );
  }
  if (chip.kind === "file") {
    const { name } = splitMentionPath(chip.path);
    return (
      <>
        {chip.path.endsWith("/") ? <Folder size={14} className="shrink-0 text-subtext" aria-hidden="true" /> : <FileTypeIcon name={name} />}
        <span className="min-w-0 truncate">{name}</span>
      </>
    );
  }
  if (chip.kind === "chat") {
    return (
      <>
        <HarnessLogo harness={chip.harness} size={14} />
        <span className="min-w-0 truncate">{chip.title}</span>
      </>
    );
  }
  if (chip.kind === "paper") {
    return (
      <>
        <LitSourceLogo source="alphaxiv" size={14} decorative />
        <span className="min-w-0 truncate">{chip.title}</span>
      </>
    );
  }
  return (
    <>
      {chip.cited.harness
        ? <HarnessLogo harness={chip.cited.harness} size={14} />
        : <MessageSquare size={14} className="shrink-0 text-subtext" aria-hidden="true" />}
      <span className="min-w-0 truncate">{chip.cited.preview || refLabel(chip.ref)}</span>
    </>
  );
}

const chipRoots = new WeakMap<HTMLElement, Root>();
const chipCleanups = new WeakMap<HTMLElement, () => void>();

class ChipWidget extends WidgetType {
  readonly chip: Chip;
  readonly workspace: Workspace;
  readonly uploads?: AttachmentUploads;

  constructor(chip: Chip, workspace: Workspace, uploads?: AttachmentUploads) {
    super();
    this.chip = chip;
    this.workspace = workspace;
    this.uploads = uploads;
  }

  override eq(other: ChipWidget) {
    return chipKey(other.chip) === chipKey(this.chip) && this.previewable === other.previewable;
  }

  get previewable() {
    return this.chip.kind === "command" && this.chip.previewable;
  }

  override toDOM(view: EditorView) {
    const span = document.createElement("span");
    span.className = `${CHIP_CLASS} ${
      this.chip.kind === "command"
        ? "cursor-default border-transparent bg-skill-blue-subtle text-skill-blue"
        : `${this.chip.kind === "attachment" ? "group relative cursor-pointer overflow-hidden" : "cursor-default"} border-border bg-surface text-text`
    }`;
    span.dataset.chip = chipKey(this.chip);
    if (this.chip.kind === "file") span.title = this.chip.path;
    if (this.chip.kind === "message") span.title = this.chip.cited.preview;
    if (this.chip.kind === "paper") span.title = this.chip.url;
    if (this.chip.kind === "command" && this.chip.previewable) {
      span.tabIndex = 0;
      span.role = "button";
      span.ariaLabel = m.a11y_preview_skill({ name: this.chip.name });
    }
    if (this.chip.kind === "attachment") {
      const { attachment } = this.chip;
      const name = attachment.name ?? m.chat_pasted_image();
      span.title = name;
      span.tabIndex = 0;
      span.role = "button";
      span.ariaLabel = m.run_media_open({ name: ltr(name) });
      span.setAttribute("aria-haspopup", "dialog");

      const lead = document.createElement("span");
      lead.className = "flex size-4 shrink-0 items-center justify-center";
      const root = createRoot(lead);
      root.render(isImageChip(this.chip)
        ? <WorkspaceContext value={this.workspace}><Picture src={attachment.previewUrl} alt="" className="size-4 rounded-xs object-cover" /></WorkspaceContext>
        : <FileTypeIcon name={name} />);
      chipRoots.set(span, root);
      const label = document.createElement("span");
      label.className = "min-w-0 truncate";
      label.textContent = name;
      const size = document.createElement("span");
      size.className = "group-hover:invisible";
      size.textContent = fmtBytes(attachment.size);
      const tail = document.createElement("span");
      tail.className = "relative flex min-w-6 shrink-0 justify-end text-xs text-subtext";
      tail.append(size, removeButton(view, span, name));
      span.append(lead, label, tail);
      const { uploads } = this;
      if (uploads) {
        const track = document.createElement("span");
        track.setAttribute("aria-hidden", "true");
        track.className = "pointer-events-none absolute inset-x-0 bottom-0 h-0.5 overflow-hidden";
        const fill = document.createElement("span");
        fill.className = "block h-full bg-accent-blue motion-safe:transition-[width] motion-safe:duration-120 motion-safe:ease-standard";
        track.append(fill);
        const sync = () => {
          const state = uploads.stateOf(attachment.id);
          if (state?.status === "uploading") {
            const pct = state.total > 0 ? Math.min(99, Math.round((state.loaded / state.total) * 100)) : 0;
            track.style.display = "block";
            fill.className = "block h-full bg-accent-blue motion-safe:transition-[width] motion-safe:duration-120 motion-safe:ease-standard";
            fill.style.width = `${Math.max(8, pct)}%`;
          } else if (state?.status === "error") {
            track.style.display = "block";
            fill.className = "block h-full bg-accent-red";
            fill.style.width = "100%";
          } else {
            track.style.display = "none";
          }
        };
        sync();
        chipCleanups.set(span, uploads.subscribe(sync));
        span.append(track);
      }
      return span;
    }
    const root = createRoot(span);
    root.render(<ChipContent chip={this.chip} />);
    chipRoots.set(span, root);
    return span;
  }

  override destroy(dom: HTMLElement) {
    chipCleanups.get(dom)?.();
    chipCleanups.delete(dom);
    const root = chipRoots.get(dom);
    // CodeMirror can destroy widgets inside a React commit, where a synchronous unmount warns.
    queueMicrotask(() => root?.unmount());
  }

  override ignoreEvent(event: Event) {
    return event.type.startsWith("key") || (event.target instanceof Element && event.target.closest("[data-chip-remove]") !== null);
  }
}

const ATTACHMENT_AT = new RegExp(`^${ATTACHMENT_TOKEN.source} ?`);

function removeAttachment(view: EditorView, chip: HTMLElement) {
  const from = view.posAtDOM(chip);
  const token = ATTACHMENT_AT.exec(view.state.doc.sliceString(from, from + 32));
  if (token) view.dispatch({ changes: { from, to: from + token[0].length } });
}

function removeButton(view: EditorView, chip: HTMLElement, name: string) {
  const button = document.createElement("button");
  button.type = "button";
  button.tabIndex = -1;
  button.dataset.chipRemove = "";
  const label = m.chat_remove_attachment({ name: ltr(name) });
  button.setAttribute("aria-label", label);
  button.title = label;
  button.className =
    "absolute -inset-y-1 inset-x-0 flex cursor-pointer items-center justify-center rounded-md text-subtext opacity-0 group-hover:opacity-100 hover:text-text motion-safe:transition-opacity motion-safe:duration-120 motion-safe:ease-standard";
  button.innerHTML =
    '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></svg>';
  button.addEventListener("mousedown", (event) => event.preventDefault());
  button.addEventListener("click", (event) => {
    event.preventDefault();
    removeAttachment(view, chip);
  });
  return button;
}

const refreshChips = StateEffect.define<null>();

function chipDecorations(state: EditorState, source: ChipSource, workspace: Workspace): DecorationSet {
  const ranges: Range<Decoration>[] = [];
  for (const { from, to, chip } of findChips(state.doc.toString(), source)) {
    if ((chip.kind === "command" || chip.kind === "file") && revealedSpan(state, from, to)) continue;
    ranges.push(Decoration.replace({ widget: new ChipWidget(chip, workspace, source.uploads) }).range(from, to));
  }
  return Decoration.set(ranges);
}

function chips(source: () => ChipSource, workspace: Workspace): Extension {
  const field = StateField.define<DecorationSet>({
    create: (state) => chipDecorations(state, source(), workspace),
    update: (value, transaction) =>
      revealChanged(transaction) || transaction.effects.some((effect: StateEffect<unknown>) => effect.is(refreshChips))
        ? chipDecorations(transaction.state, source(), workspace)
        : value,
    provide: (self) => [
      EditorView.decorations.from(self),
      EditorView.atomicRanges.of((view) => view.state.field(self)),
    ],
  });
  const deleteChipBehindSpace = (view: EditorView) => {
    const { state } = view;
    const { head, empty } = state.selection.main;
    if (!empty || !/^[ \t]$/.test(state.sliceDoc(head - 1, head))) return false;
    let chipFrom = -1;
    state.field(field).between(head - 1, head - 1, (from, to) => {
      if (to === head - 1) chipFrom = from;
    });
    if (chipFrom < 0) return false;
    view.dispatch({ changes: { from: chipFrom, to: head }, scrollIntoView: true, userEvent: "delete.backward" });
    return true;
  };
  return [pointerSelection, Prec.high(field), Prec.high(keymap.of([{ key: "Backspace", run: deleteChipBehindSpace }]))];
}

const composerTheme = EditorView.theme({
  "&": { color: "var(--text)", padding: "var(--editor-pad-y) 0" },
  "&.cm-focused": { outline: "none" },
  ".cm-scroller": { fontFamily: "inherit", lineHeight: "1.5", overflow: "auto" },
  // WebKit can retain an empty horizontal scrollbar gutter after the draft shrinks.
  ".cm-scroller::-webkit-scrollbar": { height: "0" },
  ".cm-content": { padding: "0 var(--editor-pad-x)", caretColor: "var(--text)", minWidth: "0" },
  ".cm-line": { padding: "0" },
  ".cm-placeholder": { color: "var(--muted)", maxWidth: "100%", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" },
  "&.cm-plain .cm-content": { fontFamily: "var(--mono)", fontSize: "0.875em" },
});

const markdownSource = markdown({
  addKeymap: false,
  base: markdownLanguage,
  codeLanguages: languages,
  completeHTMLTags: false,
  extensions: { remove: ["HTMLBlock", "HTMLTag"] },
});

class InlinePlaceholderWidget extends WidgetType {
  readonly text: string;

  constructor(text: string) {
    super();
    this.text = text;
  }

  override eq(other: InlinePlaceholderWidget) {
    return other.text === this.text;
  }

  override toDOM() {
    const span = document.createElement("span");
    span.className = "pointer-events-none select-none text-muted";
    span.setAttribute("aria-hidden", "true");
    span.textContent = this.text;
    return span;
  }
}

function inlinePlaceholderExtension(text?: string): Extension {
  if (!text) return [];
  const widget = Decoration.widget({ widget: new InlinePlaceholderWidget(text), side: 1 });
  return EditorView.decorations.compute(["doc"], (state) =>
    state.doc.length > 0 ? Decoration.set([widget.range(state.doc.length)]) : Decoration.none,
  );
}

function readOnlyExtension(readOnly: boolean): Extension {
  return readOnly ? [EditorState.readOnly.of(true), EditorState.changeFilter.of(() => false)] : [];
}

function modeExtension(plain: boolean): Extension {
  return plain ? EditorView.editorAttributes.of({ class: "cm-plain" }) : [markdownSource, livePreview];
}

function isComposing(event: KeyboardEvent): boolean {
  // WebKit can end composition before the confirming keydown (keyCode 229).
  return event.isComposing || event.keyCode === 229;
}

const MIN_HEIGHT = 44;

function storedHeight(key: string): number | null {
  try {
    const height = Number(localStorage.getItem(key) ?? NaN);
    return Number.isFinite(height) && height > MIN_HEIGHT ? height : null;
  } catch {
    return null;
  }
}

function maxHeight(dom: HTMLElement): number {
  const pane = dom.closest<HTMLElement>(".chat-pane");
  const composer = dom.closest<HTMLElement>(".composer");
  const chrome = composer ? composer.offsetHeight - dom.offsetHeight : 0;
  return Math.max(MIN_HEIGHT, Math.round(((pane?.clientHeight ?? window.innerHeight) - chrome) * 0.8));
}

export interface ComposerEditorHandle {
  readonly dom: HTMLElement | null;
  focus: (at?: "end") => void;
  setText: (text: string, cursor: number, options?: { resetHeight?: boolean }) => void;
  insertToken: (token: string) => void;
}

export function ComposerEditor({
  ref,
  value,
  onChange,
  onKeyDown,
  onSubmit,
  onFiles,
  onPaste,
  placeholder,
  inlinePlaceholder,
  plain,
  readOnly,
  chipSource,
  projectId,
  describedBy,
  draftKey,
  resizeKey,
  sentHistory,
}: {
  ref: Ref<ComposerEditorHandle>;
  value: string;
  onChange: (value: string, cursor: number, typed: boolean) => void;
  onKeyDown: (event: KeyboardEvent) => void;
  onSubmit: (event: KeyboardEvent) => void;
  onFiles: (transfer: DataTransfer) => void;
  onPaste: (event: ClipboardEvent) => void;
  placeholder: string;
  inlinePlaceholder?: string;
  plain: boolean;
  readOnly: boolean;
  chipSource: ChipSource;
  projectId: string;
  describedBy?: string;
  draftKey: string;
  resizeKey: string;
  sentHistory?: string[];
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const historyNavRef = useRef<{ index: number; stashed: string; recalled: string } | null>(null);
  const latest = useRef({ onChange, onKeyDown, onSubmit, onFiles, onPaste, chipSource, plain, readOnly, placeholder, inlinePlaceholder, describedBy, sentHistory });
  latest.current = { onChange, onKeyDown, onSubmit, onFiles, onPaste, chipSource, plain, readOnly, placeholder, inlinePlaceholder, describedBy, sentHistory };
  useEffect(() => {
    historyNavRef.current = null;
  }, [draftKey]);
  useEffect(() => {
    if (historyNavRef.current && value !== historyNavRef.current.recalled) {
      historyNavRef.current = null;
    }
  }, [value]);
  const [compartments] = useState(() => ({
    mode: new Compartment(),
    readOnly: new Compartment(),
    placeholder: new Compartment(),
    inlinePlaceholder: new Compartment(),
    aria: new Compartment(),
  }));
  const [hovered, setHovered] = useState<HTMLElement | null>(null);
  const [viewing, setViewing] = useState<ComposerAttachment | null>(null);
  const previewId = useId();
  const [height, setHeight] = useState(() => storedHeight(resizeKey));
  const [cap, setCap] = useState<number | null>(null);
  const [heightLimit, setHeightLimit] = useState(Number.POSITIVE_INFINITY);
  const closeTimer = useRef<number | null>(null);
  const workspace = useWorkspace();

  const ariaAttributes = () => ({
    "aria-label": latest.current.inlinePlaceholder ?? latest.current.placeholder,
    ...(latest.current.describedBy ? { "aria-describedby": latest.current.describedBy } : {}),
    spellcheck: "true",
    writingsuggestions: "false",
  });

  const createState = (doc: string) =>
    EditorState.create({
      doc,
      selection: { anchor: doc.length },
      extensions: [
        history(),
        Prec.highest(EditorView.domEventHandlers({
          keydown(event) {
            if (isComposing(event)) return false;
            latest.current.onKeyDown(event);
            return event.defaultPrevented;
          },
          paste(event) {
            latest.current.onPaste(event);
            return event.defaultPrevented;
          },
          dragover(event) {
            if (!event.dataTransfer?.types.includes("Files")) return false;
            event.preventDefault();
            return true;
          },
          drop(event, view) {
            const transfer = event.dataTransfer;
            if (!transfer?.types.includes("Files")) return false;
            event.preventDefault();
            const pos = view.posAtCoords({ x: event.clientX, y: event.clientY });
            if (pos !== null) view.dispatch({ selection: { anchor: pos } });
            latest.current.onFiles(transfer);
            return true;
          },
        })),
        compartments.mode.of(modeExtension(latest.current.plain)),
        compartments.readOnly.of(readOnlyExtension(latest.current.readOnly)),
        keymap.of([
          ...defaultKeymap.filter((binding) => !binding.key?.endsWith("Enter")),
          ...historyKeymap,
          { key: "Shift-Enter", run: insertNewlineAndIndent },
        ]),
        Prec.lowest(EditorView.domEventHandlers({
          keydown(event, view) {
            if (isComposing(event)) return false;
            if (event.key === "Enter" && !event.shiftKey) {
              historyNavRef.current = null;
              event.preventDefault();
              latest.current.onSubmit(event);
              return true;
            }
            if (
              (event.key === "ArrowUp" || event.key === "ArrowDown") &&
              !event.shiftKey &&
              !event.ctrlKey &&
              !event.altKey &&
              !event.metaKey
            ) {
              const items = latest.current.sentHistory;
              if (!items?.length || latest.current.readOnly) return false;
              const sel = view.state.selection.main;
              if (!sel.empty) return false;
              const line = view.state.doc.lineAt(sel.head);
              if (event.key === "ArrowUp") {
                if (line.number !== 1) return false;
                const { current } = historyNavRef;
                const nextIndex = current === null ? items.length - 1 : current.index - 1;
                if (nextIndex < 0) return false;
                const stashed = current === null ? view.state.doc.toString() : current.stashed;
                const nextText = items[nextIndex];
                historyNavRef.current = { index: nextIndex, stashed, recalled: nextText };
                view.dispatch({
                  changes: { from: 0, to: view.state.doc.length, insert: nextText },
                  selection: { anchor: nextText.length },
                });
                latest.current.onChange(nextText, nextText.length, false);
                event.preventDefault();
                return true;
              }
              if (line.number !== view.state.doc.lines) return false;
              const { current } = historyNavRef;
              if (current === null) return false;
              const nextIndex = current.index + 1;
              let nextText: string;
              if (nextIndex < items.length) {
                nextText = items[nextIndex];
                historyNavRef.current = { index: nextIndex, stashed: current.stashed, recalled: nextText };
              } else {
                nextText = current.stashed;
                historyNavRef.current = null;
              }
              view.dispatch({
                changes: { from: 0, to: view.state.doc.length, insert: nextText },
                selection: { anchor: nextText.length },
              });
              latest.current.onChange(nextText, nextText.length, false);
              event.preventDefault();
              return true;
            }
            return false;
          },
        })),
        chips(() => latest.current.chipSource, workspace),
        EditorView.lineWrapping,
        EditorView.perLineTextDirection.of(true),
        compartments.placeholder.of(placeholderText(latest.current.placeholder)),
        compartments.inlinePlaceholder.of(inlinePlaceholderExtension(latest.current.inlinePlaceholder)),
        compartments.aria.of(EditorView.contentAttributes.of(ariaAttributes())),
        EditorView.updateListener.of((update) => {
          if (update.docChanged && update.state.doc.length === 0) setCap(null);
          if (!update.docChanged && !update.selectionSet) return;
          const typed = update.transactions.some(
            (transaction) => transaction.isUserEvent("input") && !transaction.isUserEvent("input.type.compose"),
          );
          latest.current.onChange(update.state.doc.toString(), update.state.selection.main.head, typed);
        }),
        composerTheme,
      ],
    });

  const valueState = useRef(() => createState(value));
  valueState.current = () => createState(value);

  useLayoutEffect(() => {
    const view = new EditorView({ state: valueState.current(), parent: hostRef.current! });
    viewRef.current = view;
    return () => {
      viewRef.current = null;
      view.destroy();
    };
  }, []);

  const shownDraftKey = useRef(draftKey);
  useLayoutEffect(() => {
    const view = viewRef.current;
    if (!view || (view.state.doc.toString() === value && shownDraftKey.current === draftKey)) return;
    shownDraftKey.current = draftKey;
    view.setState(valueState.current());
    setCap(null);
    latest.current.onChange(value, value.length, false);
  }, [value, draftKey]);

  useEffect(() => {
    viewRef.current?.dispatch({ effects: compartments.mode.reconfigure(modeExtension(plain)) });
  }, [plain, compartments]);

  useEffect(() => {
    viewRef.current?.dispatch({ effects: compartments.readOnly.reconfigure(readOnlyExtension(readOnly)) });
  }, [readOnly, compartments]);

  useEffect(() => {
    viewRef.current?.dispatch({
      effects: [
        compartments.placeholder.reconfigure(placeholderText(placeholder)),
        compartments.inlinePlaceholder.reconfigure(inlinePlaceholderExtension(inlinePlaceholder)),
        compartments.aria.reconfigure(EditorView.contentAttributes.of(ariaAttributes())),
      ],
    });
  }, [placeholder, inlinePlaceholder, describedBy, compartments]);

  useEffect(() => {
    viewRef.current?.dispatch({ effects: refreshChips.of(null) });
  }, [chipSource]);

  useLayoutEffect(() => {
    const dom = viewRef.current?.dom;
    if (!dom) return;
    const clampedCap = cap === null ? null : Math.min(cap, heightLimit);
    const clampedFloor = height === null ? null : Math.min(height, clampedCap ?? heightLimit);
    dom.style.minHeight = clampedFloor === null ? "" : `${clampedFloor}px`;
    dom.style.maxHeight = `${clampedCap ?? heightLimit}px`;
  }, [height, cap, heightLimit]);

  useEffect(() => {
    try {
      if (height === null) localStorage.removeItem(resizeKey);
      else localStorage.setItem(resizeKey, String(height));
    } catch {
    }
  }, [resizeKey, height]);

  useLayoutEffect(() => {
    const dom = viewRef.current?.dom;
    if (!dom) return;
    const measure = () => setHeightLimit(maxHeight(dom));
    measure();
    const pane = dom.closest(".chat-pane");
    const composer = dom.closest(".composer");
    const observer = new ResizeObserver(measure);
    if (pane) observer.observe(pane);
    if (composer) observer.observe(composer);
    window.addEventListener("resize", measure);
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", measure);
    };
  }, []);

  const currentHeight = () => viewRef.current?.dom.getBoundingClientRect().height ?? MIN_HEIGHT;

  useImperativeHandle(ref, () => ({
    get dom() {
      return viewRef.current?.dom ?? null;
    },
    focus(at) {
      const view = viewRef.current;
      if (!view) return;
      view.focus();
      if (at === "end") view.dispatch({ selection: { anchor: view.state.doc.length }, scrollIntoView: true });
    },
    setText(text, cursor, options) {
      const view = viewRef.current;
      if (!view) return;
      if (options?.resetHeight) setCap(null);
      view.dispatch({
        changes: { from: 0, to: view.state.doc.length, insert: text },
        selection: { anchor: cursor },
        scrollIntoView: true,
      });
      view.focus();
    },
    insertToken(token) {
      const view = viewRef.current;
      if (!view) return;
      const at = view.state.selection.main.head;
      const before = view.state.sliceDoc(at - 1, at);
      const after = view.state.sliceDoc(at, at + 1);
      const insert = `${before && !/\s/.test(before) ? " " : ""}${token}${/\s/.test(after) ? "" : " "}`;
      view.dispatch({ changes: { from: at, insert }, selection: { anchor: at + insert.length }, scrollIntoView: true });
    },
  }), []);

  const keepOpen = () => {
    if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
    closeTimer.current = null;
  };
  const scheduleClose = () => {
    keepOpen();
    closeTimer.current = window.setTimeout(() => setHovered(null), 120);
  };
  useEffect(() => keepOpen, []);

  const hoveredKey = hovered?.isConnected ? hovered.dataset.chip ?? "" : "";
  const hoveredSkill = hoveredKey.startsWith("/") ? chipSource.skill(hoveredKey.slice(1)) : undefined;
  const attachmentFor = (key: string) => key.startsWith("#") ? chipSource.attachment(Number(key.slice(1))) : undefined;
  const hoveredAttachment = attachmentFor(hoveredKey);
  const openAttachment = (attachment: ComposerAttachment) => {
    setHovered(null);
    setViewing(attachment);
  };

  return (
    <div
      ref={hostRef}
      className="composer-editor min-w-0 flex-1 [--editor-pad-x:var(--composer-pad-x,12px)] [--editor-pad-y:10px]"
      onKeyDown={(event) => {
        if (isComposing(event.nativeEvent) || viewRef.current?.composing) {
          event.stopPropagation();
          return;
        }

        const chip = event.target instanceof HTMLElement && event.target.matches("[data-chip]") ? event.target : null;
        if (!chip) return;
        const scroll = { ArrowDown: 48, ArrowUp: -48, PageDown: 240, PageUp: -240 }[event.key];
        const attachment = attachmentFor(chip.dataset.chip ?? "");
        if (event.key === "Escape" && hovered === chip) {
          event.preventDefault();
          event.stopPropagation();
          setHovered(null);
        } else if (attachment && (event.key === "Enter" || event.key === " ")) {
          event.preventDefault();
          openAttachment(attachment);
        } else if (attachment && viewRef.current && (event.key === "Backspace" || event.key === "Delete")) {
          event.preventDefault();
          removeAttachment(viewRef.current, chip);
          viewRef.current.focus();
        } else if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          keepOpen();
          setHovered(chip);
        } else if (scroll !== undefined) {
          event.preventDefault();
          document.getElementById(previewId)?.scrollBy({ top: scroll, behavior: "smooth" });
        }
      }}
      onCopy={(event) => {
        const chip = event.target instanceof HTMLElement && event.target.matches("[data-chip]") ? event.target : null;
        const attachment = chip ? attachmentFor(chip.dataset.chip ?? "") : undefined;
        if (!attachment) return;
        event.preventDefault();
        event.clipboardData.setData("text/plain", attachmentToken(attachment));
      }}
      onCut={(event) => {
        const chip = event.target instanceof HTMLElement && event.target.matches("[data-chip]") ? event.target : null;
        const attachment = chip ? attachmentFor(chip.dataset.chip ?? "") : undefined;
        if (!chip || !attachment || !viewRef.current) return;
        event.preventDefault();
        event.clipboardData.setData("text/plain", attachmentToken(attachment));
        removeAttachment(viewRef.current, chip);
        viewRef.current.focus();
      }}
      onFocus={(event) => {
        if (!(event.target instanceof HTMLElement) || !event.target.matches("[data-chip]")) return;
        keepOpen();
        setHovered(event.target);
      }}
      onBlur={(event) => {
        if (event.target instanceof Element && event.target.matches("[data-chip]")) scheduleClose();
      }}
      onClick={(event) => {
        const target = event.target instanceof Element ? event.target : null;
        const chip = target?.closest<HTMLElement>("[data-chip]");
        const attachment = chip && !target?.closest("[data-chip-remove]") ? attachmentFor(chip.dataset.chip ?? "") : undefined;
        if (attachment) openAttachment(attachment);
      }}
      onMouseOver={(event) => {
        const chip = event.target instanceof Element ? event.target.closest<HTMLElement>("[data-chip]") : null;
        if (!chip) return;
        keepOpen();
        setHovered(chip);
      }}
      onMouseOut={(event) => {
        if (event.target instanceof Element && event.target.closest("[data-chip]")) scheduleClose();
      }}
    >
      {/* Rides the top edge of the composer box, or of the answer field under a question. */}
      <ResizeHandle
        label={m.chat_resize_composer()}
        height={cap ?? height}
        min={MIN_HEIGHT}
        max={heightLimit}
        measure={currentHeight}
        onChange={(next) => {
          if (next === null) {
            setHeight(null);
            setCap(null);
            return;
          }
          const view = viewRef.current;
          let overflowing = false;
          if (view !== null && view.state.doc.length > 0) {
            const style = getComputedStyle(view.dom);
            const chrome =
              (parseFloat(style.paddingTop) || 0)
              + (parseFloat(style.paddingBottom) || 0)
              + (parseFloat(style.borderTopWidth) || 0)
              + (parseFloat(style.borderBottomWidth) || 0);
            overflowing = next < Math.ceil(view.contentHeight + chrome) - 1;
          }
          if (overflowing) {
            setCap(next);
            setHeight((prev) => (prev !== null && prev > next ? (next <= MIN_HEIGHT ? null : next) : prev));
          } else {
            setCap(null);
            setHeight(next <= MIN_HEIGHT ? null : next);
          }
        }}
      />
      {hovered && hoveredSkill && (
        <SkillPreviewCard
          id={previewId}
          anchor={hovered}
          name={hoveredKey.slice(1)}
          skill={hoveredSkill}
          projectId={projectId}
          onMouseEnter={keepOpen}
          onMouseLeave={scheduleClose}
        />
      )}
      {hovered && hoveredAttachment && <AttachmentPreview anchor={hovered} attachment={hoveredAttachment} />}
      {viewing && <AttachmentModal attachment={viewing} onClose={() => setViewing(null)} />}
    </div>
  );
}

function AttachmentPreview({ anchor, attachment }: { anchor: HTMLElement; attachment: ComposerAttachment }) {
  const workspace = useWorkspace();
  const { portalContainer } = useContext(WorkspaceDomContext);
  const [position, setPosition] = useState<CSSProperties>({});
  useLayoutEffect(() => {
    const rect = anchor.getBoundingClientRect();
    setPosition({ left: Math.max(16, rect.left), bottom: window.innerHeight - rect.top + 8 });
  }, [anchor]);
  const picture = isPictureType(attachment.mediaType);
  const video = !picture && isVideoType(attachment.mediaType, attachment.name) && !mediaUnavailable();
  const skipText = picture || video || isPdfType(attachment.mediaType, attachment.name) || isAudioType(attachment.mediaType, attachment.name);
  const [excerpt, setExcerpt] = useState<string | null>(null);
  useEffect(() => {
    if (skipText) {
      setExcerpt(null);
      return;
    }
    let cancelled = false;
    void readAttachmentText(workspace, attachment, 1024).then((text) => {
      if (!cancelled) setExcerpt(text ? text.split("\n").slice(0, 12).join("\n") : null);
    }, () => {
      if (!cancelled) setExcerpt(null);
    });
    return () => { cancelled = true; };
  }, [skipText, attachment, workspace]);
  const shown = "pointer-events-none fixed z-100 max-w-80 rounded-md border border-border bg-background shadow-dropdown";
  return createPortal(
    picture ? (
      <Picture src={attachment.previewUrl} alt={attachment.name ?? m.chat_pasted_image()} style={position} className={`${shown} max-h-60 object-contain`} />
    ) : video ? (
      <video src={attachment.previewUrl} muted playsInline preload="auto" style={position} className={`${shown} max-h-52 bg-canvas object-contain`} />
    ) : excerpt ? (
      <pre dir="auto" style={position} className={`${shown} m-0 overflow-hidden p-2 font-mono text-xs text-text whitespace-pre`}>{excerpt}</pre>
    ) : null,
    portalContainer ?? document.body,
  );
}
