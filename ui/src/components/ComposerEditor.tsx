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
  useMemo,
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
import { ATTACHMENT_KINDS, ATTACHMENT_TOKEN, attachmentText, isPictureType, type ComposerAttachment } from "../composerStash";
import { PAPER_LINK, splitMentionPath } from "../fileMentions";
import { livePreview, pointerSelection, revealChanged, revealedSpan } from "../markdownLivePreview";
import { m } from "../paraglide/messages.js";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { AttachmentModal } from "./AttachmentModal";
import { FileTypeIcon } from "./FileTypeIcon";
import { HarnessLogo } from "./HarnessLogo";
import { LitSourceLogo } from "./LitSourceLogo";
import { ResizeHandle } from "./ResizeHandle";
import { CommandIcon, SkillPreviewCard } from "./SkillChips";

/** What the draft's tokens resolve to; a token that resolves to nothing stays text. */
export interface ChipSource {
  isCommand: (name: string) => boolean;
  /** The skill a command chip previews, if any. */
  skill: (name: string) => SkillInfo | undefined;
  /** Who wrote the message a `msg_` ref cites, and its first words. */
  message: (ref: string) => CitedMessage | undefined;
  /** A chat in this project, by id. */
  chat: (id: string) => { title: string; harness: HarnessId } | undefined;
  isPath: (path: string) => boolean;
  attachment: (id: number) => ComposerAttachment | undefined;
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

/** 20px tall and 3px down in the editor's 24px line, so the label sits on the
 * prose baseline without growing the line. */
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

class ChipWidget extends WidgetType {
  readonly chip: Chip;

  constructor(chip: Chip) {
    super();
    this.chip = chip;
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
        : `${this.chip.kind === "attachment" ? "group cursor-pointer" : "cursor-default"} border-border bg-surface text-text`
    }`;
    span.dataset.chip = chipKey(this.chip);
    if (this.chip.kind === "file") span.title = this.chip.path;
    if (this.chip.kind === "message") span.title = this.chip.cited.preview;
    if (this.chip.kind === "paper") span.title = this.chip.url;
    if (this.chip.kind === "command" && this.chip.previewable) {
      // A tab stop, so keyboard users can open the preview that hover shows.
      span.tabIndex = 0;
      span.role = "button";
      span.ariaLabel = m.a11y_preview_skill({ name: this.chip.name });
    }
    if (this.chip.kind === "attachment") {
      const name = this.chip.attachment.name ?? m.chat_pasted_image();
      span.title = name;
      // A tab stop, so keyboard users can open the viewer that a click opens.
      span.tabIndex = 0;
      span.role = "button";
      span.ariaLabel = m.run_media_open({ name: ltr(name) });
      span.setAttribute("aria-haspopup", "dialog");

      // Built directly rather than through a React root, which would mount a frame after the chip.
      let lead: HTMLElement;
      if (isImageChip(this.chip)) {
        const thumbnail = document.createElement("img");
        thumbnail.src = this.chip.attachment.dataUrl;
        thumbnail.alt = "";
        thumbnail.className = "size-4 shrink-0 rounded-xs object-cover";
        lead = thumbnail;
      } else {
        lead = document.createElement("span");
        lead.className = "flex size-4 shrink-0 items-center justify-center";
        const root = createRoot(lead);
        root.render(<FileTypeIcon name={name} />);
        chipRoots.set(span, root);
      }
      const label = document.createElement("span");
      label.className = "min-w-0 truncate";
      label.textContent = name;
      const size = document.createElement("span");
      size.className = "group-hover:invisible";
      size.textContent = fmtBytes(this.chip.attachment.size);
      const tail = document.createElement("span");
      tail.className = "relative flex min-w-6 shrink-0 justify-end text-xs text-subtext";
      tail.append(size, removeButton(view, span, name));
      span.append(lead, label, tail);
      return span;
    }
    const root = createRoot(span);
    root.render(<ChipContent chip={this.chip} />);
    chipRoots.set(span, root);
    return span;
  }

  override destroy(dom: HTMLElement) {
    const root = chipRoots.get(dom);
    // CodeMirror can destroy widgets inside a React commit, where a synchronous unmount warns.
    queueMicrotask(() => root?.unmount());
  }

  /** Pointer events place the caret, except on the remove button; keys typed on a focused chip stay with it. */
  override ignoreEvent(event: Event) {
    return event.type.startsWith("key") || (event.target instanceof Element && event.target.closest("[data-chip-remove]") !== null);
  }
}

const ATTACHMENT_AT = new RegExp(`^${ATTACHMENT_TOKEN.source} ?`);

/** Deletes an attachment chip's token, and with it the attachment. */
function removeAttachment(view: EditorView, chip: HTMLElement) {
  const from = view.posAtDOM(chip);
  const token = ATTACHMENT_AT.exec(view.state.doc.sliceString(from, from + 32));
  if (token) view.dispatch({ changes: { from, to: from + token[0].length } });
}

/** The X on an attachment chip. */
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
  // Lucide's X, inlined: the chip is built without a React root.
  button.innerHTML =
    '<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M18 6 6 18"/><path d="m6 6 12 12"/></svg>';
  // Keeps focus and the caret where they are.
  button.addEventListener("mousedown", (event) => event.preventDefault());
  button.addEventListener("click", (event) => {
    event.preventDefault();
    removeAttachment(view, chip);
  });
  return button;
}

const refreshChips = StateEffect.define<null>();

function chipDecorations(state: EditorState, source: ChipSource): DecorationSet {
  const ranges: Range<Decoration>[] = [];
  for (const { from, to, chip } of findChips(state.doc.toString(), source)) {
    // Typed tokens reveal under the caret so they stay editable; inserted ones never do.
    if ((chip.kind === "command" || chip.kind === "file") && revealedSpan(state, from, to)) continue;
    ranges.push(Decoration.replace({ widget: new ChipWidget(chip) }).range(from, to));
  }
  return Decoration.set(ranges);
}

/** Chips over `/command`, `@path` and attachment tokens. Shown chips are atomic,
 * so the caret steps over them and Backspace takes one whole — also from just
 * past the space that follows one. */
function chips(source: () => ChipSource): Extension {
  const field = StateField.define<DecorationSet>({
    create: (state) => chipDecorations(state, source()),
    update: (value, transaction) =>
      revealChanged(transaction) || transaction.effects.some((effect: StateEffect<unknown>) => effect.is(refreshChips))
        ? chipDecorations(transaction.state, source())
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
  // `minWidth` lets WebKit shrink the content below the placeholder's one-line width.
  // Padding on the content, not each line: CodeMirror draws a wrapped selection from the content's padding edge.
  ".cm-content": { padding: "0 var(--editor-pad-x)", caretColor: "var(--text)", minWidth: "0" },
  ".cm-line": { padding: "0" },
  // One line however narrow the box, so an empty draft keeps the one-line height.
  ".cm-placeholder": { color: "var(--muted)", maxWidth: "100%", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" },
  "&.cm-plain .cm-content": { fontFamily: "var(--mono)", fontSize: "0.875em" },
});

// Its keymap would continue lists on Enter, which sends; `livePreview` binds Shift+Enter instead.
const markdownSource = markdown({
  addKeymap: false,
  base: markdownLanguage,
  codeLanguages: languages,
  completeHTMLTags: false,
  extensions: { remove: ["HTMLBlock", "HTMLTag"] },
});

/** Read-only refuses every change, including the editor's own commands that skip the `readOnly` facet. */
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

/** One 24px line plus the 10px padding above and below; a shorter box would scroll an empty draft. */
const MIN_HEIGHT = 44;

function storedHeight(key: string): number | null {
  try {
    const height = Number(localStorage.getItem(key) ?? NaN);
    return Number.isFinite(height) && height >= MIN_HEIGHT ? height : null;
  } catch {
    return null;
  }
}

/** The draft grows, and can be dragged, up to this height, then scrolls inside the box. */
function maxHeight(dom: HTMLElement): number {
  const pane = dom.closest<HTMLElement>(".chat-pane");
  const composer = dom.closest<HTMLElement>(".composer");
  const chrome = composer ? composer.offsetHeight - dom.offsetHeight : 0;
  return Math.max(MIN_HEIGHT, ((pane?.clientHeight ?? window.innerHeight) - chrome) * 0.8);
}

export interface ComposerEditorHandle {
  readonly dom: HTMLElement | null;
  focus: (at?: "end") => void;
  /** An undoable edit replacing the draft, with the caret at `cursor`. */
  setText: (text: string, cursor: number) => void;
  /** Insert a chip token at the caret, spaced from its neighbors. */
  insertToken: (token: string) => void;
}

/**
 * The composer's CodeMirror markdown editor. `value` is controlled: a value the
 * editor did not produce replaces the document and its undo history, as when
 * the composer switches chats.
 */
export function ComposerEditor({
  ref,
  value,
  onChange,
  onKeyDown,
  onSubmit,
  onFiles,
  onPaste,
  placeholder,
  plain,
  readOnly,
  chipSource,
  projectId,
  describedBy,
  draftKey,
  resizeKey,
}: {
  ref: Ref<ComposerEditorHandle>;
  value: string;
  /** Every document or caret change; `typed` marks text the user typed or pasted. */
  onChange: (value: string, cursor: number, typed: boolean) => void;
  /** Runs before the editor's own keys; call `preventDefault` to claim the key. */
  onKeyDown: (event: KeyboardEvent) => void;
  /** Enter without Shift, outside a code block. */
  onSubmit: (event: KeyboardEvent) => void;
  /** Dropped files. */
  onFiles: (transfer: DataTransfer) => void;
  /** Runs before the editor's own paste; call `preventDefault` to claim it. */
  onPaste: (event: ClipboardEvent) => void;
  placeholder: string;
  /** Shell commands: monospace, no markdown or chips. */
  plain: boolean;
  /** Keeps focus and the text but takes no edits, as while the text is being sent. */
  readOnly: boolean;
  chipSource: ChipSource;
  projectId: string;
  describedBy?: string;
  /** Which draft `value` belongs to; a new key starts a fresh undo history even when the text matches. */
  draftKey: string;
  /** Where the height the user drags to is remembered. */
  resizeKey: string;
}) {
  const hostRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const latest = useRef({ onChange, onKeyDown, onSubmit, onFiles, onPaste, chipSource, plain, readOnly, placeholder, describedBy });
  latest.current = { onChange, onKeyDown, onSubmit, onFiles, onPaste, chipSource, plain, readOnly, placeholder, describedBy };
  const [compartments] = useState(() => ({ mode: new Compartment(), readOnly: new Compartment(), placeholder: new Compartment(), aria: new Compartment() }));
  const [hovered, setHovered] = useState<HTMLElement | null>(null);
  const [viewing, setViewing] = useState<ComposerAttachment | null>(null);
  const previewId = useId();
  /** A height the user dragged to, which the draft can still grow past; null keeps the natural height. */
  const [height, setHeight] = useState(() => storedHeight(resizeKey));
  /** Whether a drag holds the box at `height` though the draft is taller; the next edit that grows the draft lifts it. */
  const [capped, setCapped] = useState(false);
  /** The draft's laid-out height, so an edit can tell whether it grew the draft. */
  const contentHeight = useRef(0);
  const [heightLimit, setHeightLimit] = useState(Number.POSITIVE_INFINITY);
  const closeTimer = useRef<number | null>(null);

  const ariaAttributes = () => ({
    "aria-label": latest.current.placeholder,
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
          // Enter belongs to send; Shift+Enter breaks the line.
          ...defaultKeymap.filter((binding) => !binding.key?.endsWith("Enter")),
          ...historyKeymap,
          { key: "Shift-Enter", run: insertNewlineAndIndent },
        ]),
        Prec.lowest(EditorView.domEventHandlers({
          keydown(event) {
            if (event.key !== "Enter" || event.shiftKey || isComposing(event)) return false;
            event.preventDefault();
            latest.current.onSubmit(event);
            return true;
          },
        })),
        chips(() => latest.current.chipSource),
        EditorView.lineWrapping,
        EditorView.perLineTextDirection.of(true),
        compartments.placeholder.of(placeholderText(latest.current.placeholder)),
        compartments.aria.of(EditorView.contentAttributes.of(ariaAttributes())),
        EditorView.updateListener.of((update) => {
          if (update.docChanged || update.geometryChanged) {
            // Measured rather than `view.contentHeight`, which estimates wrapped lines right after an edit.
            const edited = update.docChanged;
            update.view.requestMeasure({
              read: (view) => view.contentDOM.getBoundingClientRect().height,
              write: (measured) => {
                if (edited && measured > contentHeight.current) setCapped(false);
                contentHeight.current = measured;
              },
            });
          }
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
    // Created once; later props flow through `latest` and the compartments.
  }, []);

  const shownDraftKey = useRef(draftKey);
  useLayoutEffect(() => {
    const view = viewRef.current;
    if (!view || (view.state.doc.toString() === value && shownDraftKey.current === draftKey)) return;
    shownDraftKey.current = draftKey;
    view.setState(valueState.current());
    setCapped(false);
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
        compartments.aria.reconfigure(EditorView.contentAttributes.of(ariaAttributes())),
      ],
    });
  }, [placeholder, describedBy, compartments]);

  useEffect(() => {
    viewRef.current?.dispatch({ effects: refreshChips.of(null) });
  }, [chipSource]);

  useLayoutEffect(() => {
    const dom = viewRef.current?.dom;
    if (!dom) return;
    const clamped = height === null ? null : Math.min(height, heightLimit);
    dom.style.minHeight = clamped === null ? "" : `${clamped}px`;
    dom.style.maxHeight = `${clamped !== null && capped ? clamped : heightLimit}px`;
  }, [height, heightLimit, capped]);

  useEffect(() => {
    try {
      if (height === null) localStorage.removeItem(resizeKey);
      else localStorage.setItem(resizeKey, String(height));
    } catch {
      // Storage can be unavailable; the height then lasts until reload.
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
    setText(text, cursor) {
      const view = viewRef.current;
      if (!view) return;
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
      // At the caret, never over a selection: files land after an async read, when the selection may be new.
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
        // CodeMirror skips its handlers while an IME composes; keep those keys
        // (an Escape that cancels a candidate) from reaching page shortcuts.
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
        height={height}
        min={MIN_HEIGHT}
        max={heightLimit}
        measure={currentHeight}
        onChange={(next) => {
          setHeight(next);
          setCapped(next !== null);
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

/** What hovering an attachment shows: a picture, or the start of a text file. A PDF or binary file shows nothing. */
function AttachmentPreview({ anchor, attachment }: { anchor: HTMLElement; attachment: ComposerAttachment }) {
  const { portalContainer } = useContext(WorkspaceDomContext);
  const [position, setPosition] = useState<CSSProperties>({});
  useLayoutEffect(() => {
    const rect = anchor.getBoundingClientRect();
    setPosition({ left: Math.max(16, rect.left), bottom: window.innerHeight - rect.top + 8 });
  }, [anchor]);
  const picture = isPictureType(attachment.mediaType);
  const excerpt = useMemo(() => picture ? null : attachmentText(attachment, 1024)?.split("\n").slice(0, 12).join("\n"), [picture, attachment]);
  const shown = "pointer-events-none fixed z-100 max-w-80 rounded-md border border-border bg-background shadow-dropdown";
  return createPortal(
    picture ? (
      <img src={attachment.dataUrl} alt={attachment.name ?? m.chat_pasted_image()} style={position} className={`${shown} max-h-60 object-contain`} />
    ) : excerpt ? (
      <pre dir="auto" style={position} className={`${shown} m-0 overflow-hidden p-2 font-mono text-xs text-text whitespace-pre`}>{excerpt}</pre>
    ) : null,
    portalContainer ?? document.body,
  );
}
