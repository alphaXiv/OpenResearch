import { Check, Copy, X } from "lucide-react";
import { useRef, useState } from "react";
import { formatForDisplay } from "@tanstack/react-hotkeys";
import { m } from "@/paraglide/messages.js";
import type { LatexCompile } from "@/hooks/useLatexCompile";
import { Button, IconButton } from "@/components/ui";

function CopyableCommand({ command }: { command: string }) {
  const [state, setState] = useState<"idle" | "copied" | "select">("idle");
  const codeRef = useRef<HTMLElement>(null);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(command);
      setState("copied");
      setTimeout(() => setState("idle"), 1500);
    } catch {
      const node = codeRef.current;
      if (node) {
        const range = document.createRange();
        range.selectNodeContents(node);
        const selection = window.getSelection();
        selection?.removeAllRanges();
        selection?.addRange(range);
      }
      setState("select");
      setTimeout(() => setState("idle"), 4000);
    }
  };

  return (
    <div className="mt-2 flex items-center gap-2">
      <code
        ref={codeRef}
        className="font-mono text-xs text-text bg-panel border border-border-variant rounded-xs py-1 px-2"
      >
        {command}
      </code>
      <IconButton
        data-tip={
          state === "copied"
            ? m.common_copied()
            : state === "select"
              ? m.file_viewer_selected_copy_shortcut({ shortcut: formatForDisplay("Mod+C") })
              : m.file_viewer_copy_command()
        }
        aria-label={m.file_viewer_copy_install_command()}
        onClick={() => void copy()}
      >
        {state === "copied" ? <Check size={14} /> : <Copy size={14} />}
      </IconButton>
    </div>
  );
}

export function LatexNotices({
  latex,
  compilable,
  showingPdf,
  overleafStale,
  onReloadFromOverleaf,
}: {
  latex: LatexCompile;
  compilable: boolean;
  showingPdf: boolean;
  overleafStale: boolean;
  onReloadFromOverleaf: () => void;
}) {
  return (
    <>
      {(latex.error || latex.log) && (
        <div className="file-view-note shrink-0 max-h-45 overflow-auto border-b border-b-border-variant py-2.5 px-4">
          <div className="flex items-start gap-2">
            <span
              className={`flex-1 min-w-0 text-sm ${
                latex.builtWithErrors ? "text-subtext" : "text-accent-red"
                }`}
            >
              {latex.error ??
                (latex.builtWithErrors
                  ? m.file_viewer_compiled_with_errors()
                  : m.file_viewer_compile_failed())}
            </span>
            <IconButton
              data-tip={m.file_viewer_dismiss()}
              data-tip-align="end"
              aria-label={m.file_viewer_dismiss_compile_message()}
              onClick={latex.dismiss}
            >
              <X size={14} />
            </IconButton>
          </div>
          {latex.log && (
            <pre className="mt-1.5 mb-0 font-mono text-xs text-subtext whitespace-pre-wrap wrap-anywhere">
              {latex.log}
            </pre>
          )}
        </div>
      )}
      {overleafStale && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 flex items-center flex-wrap gap-2 text-sm text-accent-amber">
          <span className="flex-1 min-w-0">
            {m.file_viewer_overleaf_apos_s_copy_of_this_file_was()}
          </span>
          <Button
            onClick={onReloadFromOverleaf}
          >
            {m.file_viewer_discard_my_edits_and_reload()}
          </Button>
        </div>
      )}
      {compilable && latex.engine === null && latex.installHint && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2.5 px-4 text-sm text-subtext">
          {latex.installHint}
          {latex.installCommand && <CopyableCommand command={latex.installCommand} />}
        </div>
      )}
      {latex.note && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2 px-4 text-sm text-accent-amber">
          {latex.note}
        </div>
      )}
      {showingPdf && latex.stale && (
        <div className="file-view-note shrink-0 border-b border-b-border-variant py-2 px-4 text-sm text-subtext">
          {m.file_viewer_this_pdf_was_compiled_from_an_earlier_version()}
        </div>
      )}
    </>
  );
}
