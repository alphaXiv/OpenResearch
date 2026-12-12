import { useEffect, useRef, useState } from "react";
import * as m from "../paraglide/messages.js";
import { EscapeScope } from "./EscapeScope";

export function SessionTitleInput({ title, label = m.chat_panel_session_title(), className, onRename, onClose }: {
  title: string | null;
  label?: string;
  className: string;
  onRename: (title: string) => void;
  onClose: (restoreFocus: boolean) => void;
}) {
  const [draft, setDraft] = useState(title?.trim() || "");
  const inputRef = useRef<HTMLInputElement>(null);
  const finished = useRef(false);

  useEffect(() => {
    inputRef.current?.focus();
    inputRef.current?.select();
  }, []);

  function close(save: boolean, restoreFocus = false) {
    if (finished.current) return;
    finished.current = true;
    const next = draft.trim();
    onClose(restoreFocus);
    if (save && next && next !== (title?.trim() || "")) onRename(next);
  }

  return (
    <EscapeScope onEscape={() => close(false, true)}>
      <input
        ref={inputRef}
        className={className}
        aria-label={label}
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onClick={(event) => event.stopPropagation()}
        onDoubleClick={(event) => event.stopPropagation()}
        onBlur={() => close(true)}
        onKeyDown={(event) => {
          event.stopPropagation();
          if (event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229) return;
          if (event.key === "Enter") {
            event.preventDefault();
            close(true, true);
          } else if (event.key === "Escape") {
            event.preventDefault();
            close(false, true);
          }
        }}
      />
    </EscapeScope>
  );
}
