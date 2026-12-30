import { m } from "@/paraglide/messages.js";
import { ltr } from "@/utils/i18n";
import { isImeKey } from "@/utils/imeKey";
import { ChevronDown, CornerDownLeft, ScrollText } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { tabOpenGestureHandlers, type TabOpenIntent } from "@/utils/tabPreview";
import { Button, MenuItem } from "@/components/ui";

const PROMPT_ACTIONS_CLASS_NAME = "prompt-actions plan-strip-actions flex flex-wrap justify-end gap-x-2 gap-y-1.5";

export function PlanStrip({
  synthesized,
  agentLabel,
  onView,
  onApprove,
  showResumeModes,
  onReject,
  onRevise,
}: {
  synthesized: boolean;
  agentLabel: string;
  onView: (intent: TabOpenIntent) => void;
  onApprove: (resumeMode?: "auto" | "bypassPermissions") => void;
  showResumeModes: boolean;
  onReject: () => void;
  onRevise: (note: string) => void;
}) {
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [revising, setRevising] = useState(false);
  const [note, setNote] = useState("");
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    if (!menuOpen) return undefined;
    const close = (e: PointerEvent) => {
      if (e.target instanceof Node && menuRef.current && !menuRef.current.contains(e.target)) setMenuOpen(false);
    };
    window.addEventListener("pointerdown", close);
    return () => window.removeEventListener("pointerdown", close);
  }, [menuOpen]);

  useEffect(() => {
    if (revising) textareaRef.current?.focus();
  }, [revising]);

  const submitRevision = () => {
    // A blank submit still means "revise": the wire distinguishes reject
    // (no note) from revise (note), so an empty field gets a generic nudge
    // rather than accidentally reading as a hard rejection. (The backend
    // wraps it as "Keep refining the plan: <note>", so word it to read well
    // there.)
    onRevise(note.trim() || "no specific feedback — use your judgment");
    setNote("");
    setRevising(false);
  };

  return (
    <div className="plan-strip relative w-full mt-0 mx-0 mb-2.5 py-3 px-3.5 flex flex-col items-stretch gap-2.5 border border-accent-blue-border rounded-lg bg-accent-blue-subtle">
      <div className="plan-strip-info flex items-baseline gap-2 min-w-0">
        <ScrollText size={14} className="plan-strip-icon text-accent-blue shrink-0 self-center" />
        <span dir="auto" className="plan-strip-title text-sm font-semibold whitespace-nowrap">
          {synthesized
            ? m.plan_strip_agent_ready({ agent: ltr(agentLabel) })
            : m.plan_strip_agent_proposed({ agent: ltr(agentLabel) })}
        </span>
        <button
          className="plan-strip-open ms-auto p-0 border-0 bg-none bg-transparent text-accent-blue text-sm cursor-pointer whitespace-nowrap shrink-0 [&:hover]:underline"
          {...tabOpenGestureHandlers<HTMLButtonElement>(onView)}
        >
          {m.plan_strip_open_plan()}
        </button>
      </div>
      {revising ? (
        <>
          <textarea
            dir="auto"
            {...{ writingsuggestions: "false" }}
            ref={textareaRef}
            className="plan-strip-revise-input w-full resize-none border border-border rounded-md py-2 px-3 text-sm font-[inherit] bg-background text-text [&:focus]:border-focus-border"
            placeholder={m.plan_strip_what_should_change_optional()}
            rows={2}
            value={note}
            onChange={(e) => setNote(e.target.value)}
            onKeyDown={(e) => {
              if (isImeKey(e.nativeEvent)) {
                e.stopPropagation();
                return;
              }
              if (e.key === "Escape") {
                e.preventDefault();
                setNote("");
                setRevising(false);
              } else if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                submitRevision();
              }
            }}
         />
          <div className={PROMPT_ACTIONS_CLASS_NAME}>
            <Button
              size="small"
              onClick={() => {
                setNote("");
                setRevising(false);
              }}
            >
              {m.plan_strip_back()}
            </Button>
            <span className="plan-strip-spacer flex-1" />
            <Button size="small" variant="primary" onClick={submitRevision}>
              {m.plan_strip_revise()}
              <CornerDownLeft size={14} />
            </Button>
          </div>
        </>
      ) : (
        <div className={PROMPT_ACTIONS_CLASS_NAME}>
          <Button size="small" onClick={onReject}>
            {m.plan_strip_reject()}
          </Button>
          <Button size="small" onClick={() => setRevising(true)}>
            {m.plan_strip_revise_05bacc9()}
          </Button>
          <span className="plan-strip-spacer flex-1" />
          {showResumeModes ? (
            <div className="plan-strip-approve relative flex" ref={menuRef}>
              <Button size="small" variant="primary" className="rounded-e-none" onClick={() => onApprove("auto")}>
                {m.plan_strip_accept_and_auto_mode()}
              </Button>
              <Button
                size="small"
                variant="primary"
                className="rounded-s-none border-s-plan-caret px-1.5"
                aria-label={m.plan_strip_more_approval_options()}
                onClick={() => setMenuOpen((o) => !o)}
              >
                <ChevronDown size={14} />
              </Button>
              {menuOpen && (
                <div className="plan-strip-menu absolute end-0 bottom-[calc(100%_+_4px)] flex min-w-47.5 flex-col rounded-md border border-border bg-background p-1 shadow-menu z-6">
                  <MenuItem
                    onClick={() => {
                      setMenuOpen(false);
                      onApprove("bypassPermissions");
                    }}
                  >
                    {m.plan_strip_accept_and_bypass_all()}
                  </MenuItem>
                </div>
              )}
            </div>
          ) : (
            <Button size="small" variant="primary" onClick={() => onApprove()}>
              {m.plan_strip_accept_plan()}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}
