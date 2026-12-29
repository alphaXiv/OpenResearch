import { useEffect, useRef, useState, type RefObject } from "react";
import { harnessModelLabel, type HarnessModel } from "@/api/api";
import type { ComposerEditorHandle } from "@/components/chat/ComposerEditor";
import { m } from "@/paraglide/messages.js";
import { readClipboardImage } from "@/utils/chat/clipboardImage";
import { attachmentToken, isAudioType, isPdfType, isPictureType, isVideoType } from "@/utils/chat/composerStash";
import { ltr } from "@/utils/i18n";
import type { ComposerDraft } from "./useComposerDraft";
import { useWorkspace } from "./useWorkspace";

const secureClipboard = (): Pick<Clipboard, "read"> | undefined => navigator.clipboard;

const isEmptyMedia = (file: File) =>
  file.size === 0 && (isPictureType(file.type) || isVideoType(file.type, file.name) || isAudioType(file.type, file.name) || isPdfType(file.type, file.name));

export type ComposerAttachments = ReturnType<typeof useComposerAttachments>;

export function useComposerAttachments({ composer, composerRef, selectedModel, embedded, blocked }: {
  composer: ComposerDraft;
  composerRef: RefObject<ComposerEditorHandle | null>;
  selectedModel: HarnessModel | undefined;
  embedded: boolean;
  blocked: boolean;
}) {
  const { composers, api: { uploadChatAttachment } } = useWorkspace();
  const { stashKey, cited, composerScopeRef, composerMountedRef } = composer;
  const [attachError, setAttachError] = useState<string | null>(null);
  const [imageRefusedFor, setImageRefusedFor] = useState<string | null>(null);
  // OpenCode reports a text-only model's image Read as both success and error, so refuse up front.
  const noImageInputError = selectedModel?.imageInput === false
    ? m.chat_model_no_image_input({ model: ltr(harnessModelLabel(selectedModel)) })
    : null;
  const imageInputBlocked =
    !!noImageInputError && cited.attachments.some((a) => isPictureType(a.mediaType));
  const imageRefused = !!selectedModel && imageRefusedFor === selectedModel.id;
  const imageInputError = imageInputBlocked || imageRefused ? noImageInputError : null;
  useEffect(() => setImageRefusedFor(null), [selectedModel?.id, stashKey]);

  function addFiles(
    files: File[],
    target?: { scope: typeof composerScopeRef.current; stashKey: string },
  ) {
    setAttachError(null);
    setImageRefusedFor(null);
    const scope = target?.scope ?? composerScopeRef.current;
    const attachmentStashKey = target?.stashKey ?? stashKey;
    for (const file of files) {
      if (isEmptyMedia(file)) {
        setAttachError(m.chat_attachment_empty({ name: ltr(file.name) }));
        continue;
      }
      if (noImageInputError && isPictureType(file.type)) {
        setImageRefusedFor(selectedModel?.id ?? null);
        continue;
      }
      const attachment = composers.uploads.start(file, uploadChatAttachment);
      const stash = composers.stashOf(attachmentStashKey);
      const reattached = stash.missing.indexOf(file.name);
      composers.edit(attachmentStashKey, {
        attachments: [...stash.attachments, attachment],
        missing: stash.missing.filter((_, index) => index !== reattached),
      });
      if (composerMountedRef.current && composerScopeRef.current.projectId === scope.projectId && composerScopeRef.current.activeId === scope.activeId && composerScopeRef.current.mainView === scope.mainView) {
        composerRef.current?.insertToken(attachmentToken(attachment));
        continue;
      }
      composers.edit(attachmentStashKey, { draft: [stash.draft, attachmentToken(attachment)].filter(Boolean).join(" ") });
    }
  }

  function addDropped(transfer: DataTransfer) {
    const files: File[] = [];
    const folders: string[] = [];
    for (const item of Array.from(transfer.items)) {
      if (item.kind !== "file") continue;
      const entry = typeof item.webkitGetAsEntry === "function" ? item.webkitGetAsEntry() : null;
      const file = item.getAsFile();
      if (entry?.isDirectory) folders.push(entry.name);
      else if (file) files.push(file);
    }
    addFiles(files);
    if (folders.length > 0) setAttachError((current) => current ?? m.chat_attachment_folder({ name: ltr(folders[0]) }));
  }

  const dropFiles = useRef<(transfer: DataTransfer) => void>(() => {});
  dropFiles.current = addDropped;
  const acceptsDrops = useRef<() => boolean>(() => false);
  acceptsDrops.current = () =>
    !blocked && composerRef.current !== null
    && document.querySelector('[role=dialog][aria-modal="true"], [role=alertdialog]') === null;
  const [draggingFiles, setDraggingFiles] = useState(false);
  useEffect(() => {
    let depth = 0;
    const carriesFiles = (e: DragEvent) => Boolean(e.dataTransfer?.types.includes("Files"));
    const claims = (e: DragEvent) => {
      if (!carriesFiles(e) || !acceptsDrops.current()) return false;
      const target = e.target instanceof Element ? e.target : null;
      if (target?.closest("[role=dialog], [role=alertdialog]")) return false;
      return (target?.closest("[data-side-chat]") != null) === embedded;
    };
    const dragenter = (e: DragEvent) => {
      if (carriesFiles(e)) depth += 1;
    };
    const dragleave = (e: DragEvent) => {
      if (!carriesFiles(e)) return;
      depth = Math.max(0, depth - 1);
      if (depth === 0) setDraggingFiles(false);
    };
    const dragover = (e: DragEvent) => {
      const claimed = claims(e);
      setDraggingFiles(claimed);
      if (!claimed || !e.dataTransfer) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
    };
    const drop = (e: DragEvent) => {
      depth = 0;
      setDraggingFiles(false);
      if (!e.dataTransfer || e.defaultPrevented || !claims(e)) return;
      e.preventDefault();
      dropFiles.current(e.dataTransfer);
    };
    window.addEventListener("dragenter", dragenter);
    window.addEventListener("dragleave", dragleave);
    document.addEventListener("dragover", dragover);
    document.addEventListener("drop", drop);
    return () => {
      window.removeEventListener("dragenter", dragenter);
      window.removeEventListener("dragleave", dragleave);
      document.removeEventListener("dragover", dragover);
      document.removeEventListener("drop", drop);
    };
  }, [embedded]);

  function onComposerPaste(e: ClipboardEvent) {
    const data = e.clipboardData;
    if (!data) return;
    const files = Array.from(data.items)
      .filter((item) => item.kind === "file")
      .map((item) => item.getAsFile())
      .filter((f): f is File => f !== null);
    // An empty picture or PDF is the clipboard's placeholder for one `readClipboardImage` can fetch.
    const usable = files.filter((file) => !isEmptyMedia(file));
    if (usable.length > 0) {
      e.preventDefault();
      addFiles(usable);
      return;
    }
    const types = Array.from(data.types);
    const hasImageType =
      types.some((type) => type.startsWith("image/")) ||
      files.some((file) => file.type.startsWith("image/"));
    const mayContainImage = hasImageType || types.length === 0 || types.includes("Files");
    const hasText =
      types.some((type) => type.startsWith("text/")) ||
      Boolean(data.getData("text/plain"));
    if (!mayContainImage || (hasText && !hasImageType)) {
      return;
    }
    if (!secureClipboard()?.read) {
      return;
    }
    e.preventDefault();
    const scope = composerScopeRef.current;
    const attachmentStashKey = stashKey;
    void (async () => {
      const file = await readClipboardImage();
      if (file) {
        addFiles([file], { scope, stashKey: attachmentStashKey });
      }
    })();
  }

  function clearAttachmentErrors() {
    setAttachError(null);
    setImageRefusedFor(null);
  }

  return {
    addFiles, addDropped, onComposerPaste, draggingFiles, imageInputBlocked,
    attachmentError: imageInputError ?? attachError, clearAttachmentErrors,
  };
}
