import { useRef, useState } from "react";
import {
  Button,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Spinner,
  Textarea,
  showAlert,
} from "./host";
import type { DialogContentProps } from "./host";
import { m } from "./host";
import { copyPromptTextWithFallback, PI_DEBUG_COPY_AI_PROMPT } from "./copyAiPrompt";

export function CopyAiPromptDialog({
  initialPrompt,
  confirm,
  cancel,
  cancelable,
  isDisabled,
  isPending,
  errorMessage,
}: DialogContentProps<string> & { initialPrompt: string }) {
  const [prompt, setPrompt] = useState(initialPrompt);
  const [clipboardError, setClipboardError] = useState<string | null>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const formRef = useRef<HTMLFormElement>(null);

  const activeError = errorMessage ?? clipboardError;
  const trimmedPrompt = prompt.trim();

  const handleCopyPreview = async () => {
    if (!trimmedPrompt) return;
    setClipboardError(null);
    try {
      await copyPromptTextWithFallback(trimmedPrompt, {
        container: formRef.current,
        unavailableMessage: m.file_tree_clipboard_unavailable(),
      });
      showAlert(m.common_copied(), "success");
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      setClipboardError(message);
      showAlert(message, "error");
    }
  };

  return (
    <DialogContent
      initialFocus={inputRef}
      className="max-h-[90dvh] w-xl overflow-y-auto"
      render={
        <form
          ref={formRef}
          action="#"
          onSubmit={(event) => {
            event.preventDefault();
            setClipboardError(null);
            confirm(prompt);
          }}
        />
      }
    >
      <DialogHeader>
        <DialogTitle>{m.notes_copy_ai_prompt()}</DialogTitle>
        <DialogDescription>{m.notes_copy_ai_prompt_description()}</DialogDescription>
      </DialogHeader>
      <div className="my-3 flex flex-wrap items-center justify-between gap-2">
        <Button
          type="button"
          disabled={isDisabled || prompt.includes(PI_DEBUG_COPY_AI_PROMPT)}
          onClick={() => {
            setClipboardError(null);
            setPrompt([prompt.trim(), PI_DEBUG_COPY_AI_PROMPT].filter(Boolean).join("\n\n"));
            inputRef.current?.focus();
          }}
        >
          {m.notes_copy_ai_prompt_pi()}
        </Button>
        <Button
          type="button"
          variant="ghost"
          disabled={isDisabled || trimmedPrompt.length === 0}
          onClick={() => {
            void handleCopyPreview();
          }}
        >
          {m.menu_copy()}
        </Button>
      </div>
      <Textarea
        ref={inputRef}
        aria-label={m.notes_copy_ai_prompt()}
        className="max-h-[45dvh] min-h-36"
        rows={9}
        disabled={isDisabled}
        value={prompt}
        onChange={(event) => {
          if (clipboardError) setClipboardError(null);
          setPrompt(event.target.value);
        }}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) return;
          if ((event.ctrlKey || event.metaKey) && event.key === "Enter") {
            event.preventDefault();
            formRef.current?.requestSubmit();
          }
        }}
      />
      {activeError != null && (
        <p role="alert" className="mt-3 mb-0 text-sm text-accent-red">
          {activeError}
        </p>
      )}
      <DialogFooter>
        {cancelable && (
          <Button type="button" disabled={isDisabled} onClick={cancel}>
            {m.common_cancel()}
          </Button>
        )}
        <Button type="submit" variant="primary" disabled={isDisabled}>
          {isPending && <Spinner />}
          {m.common_save()}
        </Button>
      </DialogFooter>
    </DialogContent>
  );
}
