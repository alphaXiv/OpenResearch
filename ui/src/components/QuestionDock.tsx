import { Check } from "lucide-react";
import { useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import type { ChatPart } from "../api";
import type { RespondReq } from "../api.gen";
import { m } from "../paraglide/messages.js";
import { WorkspaceDomContext } from "../WorkspaceDom";
import { ResizeHandle } from "./ResizeHandle";

interface Answer {
  picked: string[];
  note: string;
}

const UNANSWERED: Answer = { picked: [], note: "" };

const ADVANCE_DELAY_MS = 200;

/** What the question dock takes of the chat pane before it is dragged. */
const PANEL_FRACTION = 0.6;

/** Enough for the header and a short question, so a tight window still shows something. */
const MIN_PANEL_HEIGHT = 120;

/** The question never shrinks below the header plus two lines of text. */
const MIN_QUESTION_HEIGHT = 72;

/** Of the panel, so a long question cannot push the options out of view on its own. */
const QUESTION_FRACTION = 0.4;

export function useQuestions(scope: string | null, pending: ChatPart[], respond: (answer: RespondReq) => Promise<boolean>) {
  const [answers, setAnswers] = useState<Record<string, Answer>>({});
  const [currentId, setCurrentId] = useState<string | null>(null);
  const [delivered, setDelivered] = useState<ReadonlySet<string>>(new Set());
  const [delivering, setDelivering] = useState<ChatPart[] | null>(null);
  const advanceTimer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(advanceTimer.current), [scope]);

  const [shownScope, setShownScope] = useState(scope);
  if (shownScope !== scope) {
    setShownScope(scope);
    setAnswers({});
    setCurrentId(null);
    setDelivering(null);
  }

  const open = delivering ?? pending.filter((part) => !delivered.has(part.id));
  const index = Math.max(0, open.findIndex((part) => part.id === currentId));
  const part = open.at(index) ?? null;
  const answer = (part && answers[part.id]) ?? UNANSWERED;
  const answered = answer.picked.length > 0 || answer.note.trim() !== "";

  const latestAnswers = useRef(answers);
  latestAnswers.current = answers;
  const edit = (next: Answer) => {
    if (!part) return;
    latestAnswers.current = { ...latestAnswers.current, [part.id]: next };
    setAnswers(latestAnswers.current);
  };

  const deliver = async () => {
    const all = latestAnswers.current;
    setDelivering(open);
    try {
      for (const question of open) {
        const { picked, note } = all[question.id] ?? UNANSWERED;
        const text = note.trim();
        const sent = await respond(
          picked.length > 0 || text
            ? { promptId: question.id, answers: picked, note: text || undefined }
            : { promptId: question.id, approve: false },
        );
        if (!sent) {
          setCurrentId(question.id);
          return;
        }
        setDelivered((ids) => new Set(ids).add(question.id));
      }
    } finally {
      setDelivering(null);
    }
  };

  const advance = (from: ChatPart) => {
    window.clearTimeout(advanceTimer.current);
    const next = open.at(open.indexOf(from) + 1);
    if (next) setCurrentId(next.id);
    else void deliver();
  };

  return {
    part,
    index,
    total: open.length,
    last: index === open.length - 1,
    answer,
    answered,
    busy: delivering !== null,
    show: setCurrentId,
    setNote: (note: string) => edit({ ...answer, note }),
    pick: (label: string) => {
      if (!part || delivering) return;
      if (part.prompt?.multiSelect) {
        const picked = answer.picked.includes(label) ? answer.picked.filter((item) => item !== label) : [...answer.picked, label];
        edit({ ...answer, picked });
        return;
      }
      edit({ ...answer, picked: [label] });
      window.clearTimeout(advanceTimer.current);
      advanceTimer.current = window.setTimeout(() => advance(part), ADVANCE_DELAY_MS);
    },
    next: () => {
      if (part && !delivering && answered) advance(part);
    },
    skip: () => {
      if (!part || delivering) return;
      edit(UNANSWERED);
      advance(part);
    },
    back: () => {
      window.clearTimeout(advanceTimer.current);
      if (!delivering && index > 0) setCurrentId(open[index - 1].id);
    },
  };
}

export function QuestionDock({
  part,
  index,
  total,
  picked,
  disabled,
  hotkeys,
  hotkeyScope = "pane",
  searchTarget,
  header,
  footnote,
  onPick,
}: {
  part: ChatPart;
  index: number;
  total: number;
  picked: string[];
  disabled: boolean;
  hotkeys: boolean;
  hotkeyScope?: "pane" | "dock";
  searchTarget: boolean;
  header?: ReactNode;
  footnote?: ReactNode;
  onPick: (label: string) => void;
}) {
  const { id: elementId } = useContext(WorkspaceDomContext);
  const root = useRef<HTMLDivElement>(null);
  /** The panel height once the user drags it; the next question starts at the default again. */
  const [height, setHeight] = useState<number | null>(null);
  /** How far the panel may grow before it reaches the chat header. */
  const [room, setRoom] = useState(Number.POSITIVE_INFINITY);
  /** What the panel takes of the pane until it is dragged. */
  const [defaultHeight, setDefaultHeight] = useState(Number.POSITIVE_INFINITY);
  const { prompt } = part;
  const options = prompt?.options ?? [];
  const questionId = elementId(`question-${part.id}`);

  useLayoutEffect(() => {
    const dock = root.current;
    const pane = dock?.closest(".chat-pane");
    const composer = dock?.closest<HTMLElement>(".composer");
    if (!dock || !pane) return;
    const measure = () => {
      // The panel grows upward from the composer, so its room is what is left
      // between its bottom edge and the chat header, less anything the composer
      // stacks above it.
      const top = pane.querySelector(".chat-header")?.getBoundingClientRect().bottom ?? pane.getBoundingClientRect().top;
      const above = dock.parentElement && composer
        ? Math.max(0, dock.parentElement.getBoundingClientRect().top - composer.getBoundingClientRect().top)
        : 0;
      const limit = Math.max(MIN_PANEL_HEIGHT, Math.round(dock.getBoundingClientRect().bottom - top - above));
      setRoom(limit);
      setDefaultHeight(Math.max(MIN_PANEL_HEIGHT, Math.min(Math.round(pane.clientHeight * PANEL_FRACTION), limit)));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(pane);
    // The answer field below the panel makes the room; growing it moves the panel's bottom edge.
    if (dock.parentElement) observer.observe(dock.parentElement);
    return () => observer.disconnect();
  }, []);

  const panelHeight = height === null ? defaultHeight : Math.min(height, room);
  // Without options the question owns the whole panel; with them it keeps a share
  // so the options stay visible while it scrolls.
  const questionLimit = Math.max(
    MIN_QUESTION_HEIGHT,
    Math.round(panelHeight * (options.length > 0 ? QUESTION_FRACTION : 1)),
  );

  const latest = useRef({ options, onPick });
  latest.current = { options, onPick };
  useEffect(() => {
    if (!hotkeys || disabled) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      const { target } = event;
      if (!(target instanceof HTMLElement) || target.isContentEditable || target.matches("input, textarea, select")) return;
      if (hotkeyScope === "dock") {
        if (!root.current?.contains(target)) return;
      } else if (target !== document.body && !root.current?.closest(".chat-pane")?.contains(target)) {
        return;
      }
      const option = /^[1-9]$/.test(event.key) ? latest.current.options[Number(event.key) - 1] : undefined;
      if (!option) return;
      event.preventDefault();
      latest.current.onPick(option.label);
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [hotkeys, hotkeyScope, disabled]);

  return (
    <div
      ref={root}
      className="chat-prompt-questions relative flex min-h-0 flex-col border-b border-b-border-variant"
      style={{ maxHeight: Number.isFinite(panelHeight) ? panelHeight : undefined }}
    >
      <ResizeHandle
        label={m.chat_resize_question()}
        height={height}
        min={MIN_PANEL_HEIGHT}
        max={room}
        // The cap, not the rendered height: the dock is content-sized until it
        // overflows, and measuring that would shrink a dragged panel's question.
        measure={() => (Number.isFinite(panelHeight) ? panelHeight : MIN_PANEL_HEIGHT)}
        onChange={setHeight}
      />
      <div
        className="flex min-h-0 flex-1 flex-col outline-none"
        role="group"
        aria-labelledby={questionId}
        data-part-id={part.id}
        data-search-target={searchTarget || undefined}
        tabIndex={-1}
      >
        <div
          tabIndex={0}
          className="shrink-0 overflow-y-auto px-1.5 pt-3 pb-2 outline-none focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-solid focus-visible:outline-focus"
          style={{ maxHeight: Number.isFinite(questionLimit) ? questionLimit : undefined }}
        >
          <div className="flex items-center gap-2 px-2.5 text-sm text-subtext">
            <span className="flex min-w-0 flex-1 items-center gap-1.5 truncate">{header ?? (prompt?.header || m.chat_question())}</span>
            {total > 1 && (
              <span className="shrink-0 text-xs tabular-nums" aria-label={m.chat_question_progress({ current: index + 1, total })}>
                {index + 1}/{total}
              </span>
            )}
          </div>
          <div id={questionId} className="mt-1 px-2.5 text-base leading-snug text-text whitespace-pre-line wrap-anywhere">
            {prompt?.question?.replace(/\n\s*\n/g, "\n")}
          </div>
          {footnote && <div className="mt-1 px-2.5 text-xs text-subtext whitespace-pre-line wrap-anywhere">{footnote}</div>}
          {prompt?.multiSelect && <div className="px-2.5 pt-0.5 text-sm text-subtext">{m.chat_question_choose_any()}</div>}
        </div>
        {options.length > 0 && (
          <div className="flex min-h-0 shrink flex-col gap-1 overflow-y-auto px-1.5 pb-1.5">
            {options.map((option, optionIndex) => {
              const selected = picked.includes(option.label);
              return (
                <button
                  type="button"
                  key={option.label}
                  aria-pressed={selected}
                  disabled={disabled}
                  className={`flex w-full items-start gap-3 rounded-md px-2.5 py-2 text-start text-text cursor-pointer transition-colors duration-120 ease-standard focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-solid focus-visible:outline-focus disabled:cursor-default ${selected ? "bg-highlight" : "bg-surface enabled:hover:bg-panel"}`}
                  onClick={() => onPick(option.label)}
                >
                  <span className="flex min-w-0 flex-1 flex-col">
                    <span className="text-base font-medium">{option.label}</span>
                    {option.description && option.description !== option.label && (
                      <span className="text-sm text-subtext">{option.description}</span>
                    )}
                  </span>
                  {(selected || optionIndex < 9) && (
                    <span
                      className={`mt-0.5 flex size-5 shrink-0 items-center justify-center rounded-xs border text-xs tabular-nums ${selected ? "border-transparent" : "border-border text-subtext"}`}
                      aria-hidden="true"
                    >
                      {selected ? <Check size={16} /> : optionIndex + 1}
                    </span>
                  )}
                </button>
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
