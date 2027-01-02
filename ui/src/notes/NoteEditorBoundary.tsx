import { Component, useMemo, type ErrorInfo, type ReactNode } from "react";
import { Button, m, showAlert } from "./host";
import { copyToClipboard } from "./notesClipboard";
import { prepareEditorTables } from "./blockActionHelpers";
import {
  formatDebugProvenance,
  measureElementSize,
  recordNotesTelemetryEvent,
  sanitizeTelemetryText,
} from "./debugTelemetry";
import type { NoteBlockLike } from "./notesStore";

export function useEditorTables(source: NoteBlockLike[]) {
  const blocks = useMemo(() => prepareEditorTables(source), [source]);
  const notice = blocks !== source
    ? <p role="status" className="mb-2 text-xs text-subtext">{m.notes_table_missing()}</p>
    : null;
  return { blocks, notice };
}

interface BoundaryState {
  failed: boolean;
  errorText: string;
  componentStack: string;
}

export class NoteEditorBoundary extends Component<{ id: string; children: ReactNode }, BoundaryState> {
  override state: BoundaryState = { failed: false, errorText: "", componentStack: "" };

  static getDerivedStateFromError(error: unknown): Partial<BoundaryState> {
    return { failed: true, errorText: sanitizeTelemetryText(error, 260) };
  }

  override componentDidCatch(error: unknown, info: ErrorInfo) {
    const stack = sanitizeTelemetryText(info.componentStack ?? "", 320);
    recordNotesTelemetryEvent("editor.crash", error, `noteId=${this.props.id}`);
    console.error("Failed to render note editor", this.props.id, error);
    this.setState({ componentStack: stack });
  }

  handleCopyDebug = () => {
    const payload = [
      "[ORX Note Editor Crash]",
      formatDebugProvenance({
        noteId: this.props.id,
        componentId: "note-editor",
        container: measureElementSize(null),
        error: this.state.errorText,
        componentStack: this.state.componentStack,
      }),
    ].filter(Boolean).join("\n");
    void copyToClipboard(payload, m.common_copied()).catch((err: unknown) => {
      showAlert(err instanceof Error ? err.message : String(err), "error");
    });
  };

  override render() {
    if (!this.state.failed) return this.props.children;
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-3 p-4 text-center text-sm text-subtext">
        <p role="alert">{m.notes_editor_failed()}</p>
        <div className="flex items-center gap-2">
          <Button size="small" onClick={() => this.setState({ failed: false, errorText: "", componentStack: "" })}>
            {m.app_retry()}
          </Button>
          <Button size="small" variant="ghost" onClick={this.handleCopyDebug}>
            Copy Debug Info
          </Button>
        </div>
      </div>
    );
  }
}
