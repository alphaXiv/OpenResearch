import { useEffect, useRef, useState } from "react";
import { harnessModelLabel } from "@/api/api";
import type { AgentChoice } from "./useAgentSelection";
import type { Chat } from "./useChat";
import type { Composer } from "./useComposer";
import { useWorkspace } from "@/hooks/useWorkspace";
import { m } from "@/paraglide/messages.js";
import { readClipboardImage } from "@/utils/chat/clipboardImage";
import { attachmentToken, citedAttachments, isAudioType, isPdfType, isPictureType, isVideoType } from "@/utils/chat/composerStash";
import { ltr } from "@/utils/i18n";

export type ComposerAttachments = ReturnType<typeof useComposerAttachments>;

const secureClipboard = (): Pick<Clipboard, "read"> | undefined => navigator.clipboard;

const isEmptyMedia = (file: File) =>
  file.size === 0 && (isPictureType(file.type) || isVideoType(file.type, file.name) || isAudioType(file.type, file.name) || isPdfType(file.type, file.name));

const DIALOG = "[role=dialog], [role=alertdialog]";

export function useComposerAttachments(
  { embedded, scopeRef }: Chat,
  { stashKey, draft, attachments, composerRef, mountedRef }: Composer,
  { selectedModel }: AgentChoice,
  accepting: boolean,
) {
  const { api: { uploadChatAttachment }, composers } = useWorkspace();
  const [attachError, setAttachError] = useState<string | null>(null);
  const [imageRefusedFor, setImageRefusedFor] = useState<string | null>(null);
  useEffect(() => setImageRefusedFor(null), [selectedModel?.id, stashKey]);
  // OpenCode reports a text-only model's image Read as both success and error, so refuse up front.
  const noImageInputError = selectedModel?.imageInput === false
    ? m.chat_model_no_image_input({ model: ltr(harnessModelLabel(selectedModel)) })
    : null;
  const imageInputBlocked = !!noImageInputError
    && citedAttachments(draft, attachments, composers.uploads.get).attachments.some((attachment) => isPictureType(attachment.mediaType));
  const imageRefused = !!selectedModel && imageRefusedFor === selectedModel.id;
  const clearErrors = () => {
    setAttachError(null);
    setImageRefusedFor(null);
  };

  function addFiles(files: File[], scope = scopeRef.current) {
    clearErrors();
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
      const stash = composers.stashOf(stashKey);
      const reattached = stash.missing.indexOf(file.name);
      composers.edit(stashKey, {
        attachments: [...stash.attachments, attachment],
        missing: stash.missing.filter((_, index) => index !== reattached),
      });
      const { projectId, activeId, mainView } = scopeRef.current;
      if (mountedRef.current && projectId === scope.projectId && activeId === scope.activeId && mainView === scope.mainView) {
        composerRef.current?.insertToken(attachmentToken(attachment));
        continue;
      }
      composers.edit(stashKey, { draft: [stash.draft, attachmentToken(attachment)].filter(Boolean).join(" ") });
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

  const dropFiles = useRef(addDropped);
  dropFiles.current = addDropped;
  const acceptsDrops = useRef<() => boolean>(() => false);
  const ownDialog = useRef<() => Element | null>(() => null);
  ownDialog.current = () => composerRef.current?.dom?.closest(DIALOG) ?? null;
  acceptsDrops.current = () => accepting && composerRef.current !== null
    && (ownDialog.current() !== null || document.querySelector('[role=dialog][aria-modal="true"], [role=alertdialog]') === null);
  const [dragging, setDragging] = useState(false);
  useEffect(() => {
    let depth = 0;
    const carriesFiles = (e: DragEvent) => Boolean(e.dataTransfer?.types.includes("Files"));
    const claims = (e: DragEvent) => {
      if (!carriesFiles(e) || !acceptsDrops.current()) return false;
      const target = e.target instanceof Element ? e.target : null;
      const dialog = target?.closest(DIALOG) ?? null;
      if (dialog !== ownDialog.current()) return false;
      return (target?.closest("[data-side-chat]") != null) === embedded;
    };
    const dragenter = (e: DragEvent) => {
      if (carriesFiles(e)) depth += 1;
    };
    const dragleave = (e: DragEvent) => {
      if (!carriesFiles(e)) return;
      depth = Math.max(0, depth - 1);
      if (depth === 0) setDragging(false);
    };
    const dragover = (e: DragEvent) => {
      const claimed = claims(e);
      setDragging(claimed);
      if (!claimed || !e.dataTransfer) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
    };
    const drop = (e: DragEvent) => {
      depth = 0;
      setDragging(false);
      if (!e.dataTransfer || e.defaultPrevented || !claims(e)) return;
      e.preventDefault();
      dropFiles.current(e.dataTransfer);
    };
    const listeners = new AbortController();
    const { signal } = listeners;
    window.addEventListener("dragenter", dragenter, { signal });
    window.addEventListener("dragleave", dragleave, { signal });
    document.addEventListener("dragover", dragover, { signal });
    document.addEventListener("drop", drop, { signal });
    return () => listeners.abort();
  }, [embedded]);

  function onPaste(e: ClipboardEvent) {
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
    const hasImageType = [...types, ...files.map((file) => file.type)].some((type) => type.startsWith("image/"));
    const mayContainImage = hasImageType || types.length === 0 || types.includes("Files");
    const hasText = types.some((type) => type.startsWith("text/")) || Boolean(data.getData("text/plain"));
    if (!mayContainImage || (hasText && !hasImageType) || !secureClipboard()?.read) return;
    e.preventDefault();
    const scope = scopeRef.current;
    void readClipboardImage().then((file) => { if (file) addFiles([file], scope); });
  }

  return {
    addFiles, addDropped, onPaste, dragging, clearErrors, imageInputBlocked,
    error: ((imageInputBlocked || imageRefused) && noImageInputError) || attachError,
  };
}
