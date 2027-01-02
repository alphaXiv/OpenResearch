import { useCallback, useContext, useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { Popover } from "@base-ui/react/popover";
import { LinkToolbarExtension } from "@blocknote/core/extensions";
import {
  LinkToolbar, LinkToolbarController, useBlockNoteEditor, useEditorDOMElement,
  useEditorState, useExtension, type LinkToolbarProps,
} from "@blocknote/react";
import { Copy, ExternalLink, Link2Off, Pencil } from "lucide-react";
import { copyToClipboard } from "./notesClipboard";
import { Button, ButtonLink, IconButton, Textarea, Tooltip } from "./host";
import { EscapeScope } from "./host";
import { m } from "./host";
import { WorkspaceDomContext } from "./host";

export function webAddress(value: string) {
  const raw = value.trim();
  const href = /^https?:\/\//i.test(raw) ? raw : `https://${raw}`;
  if (/[\s\\]/.test(raw) || !/^https?:\/\/[^/?#]/i.test(href)) return null;
  try {
    const url = new URL(href);
    if (url.username || url.password || (href !== raw && !url.hostname.includes("."))) return null;
    return { href, host: url.host };
  } catch {
    return null;
  }
}

function webHost(url: string): string | undefined {
  if (!/^https?:\/\//i.test(url)) return undefined;
  const host = webAddress(url)?.host;
  if (host && !/(?:^|\.)(?:alphaxiv|arxiv)\.org(?::\d+)?$/i.test(host)) return host;
  return undefined;
}

function submitOnEnter(event: KeyboardEvent<HTMLTextAreaElement>) {
  if (event.key === "Enter" && !event.nativeEvent.isComposing && event.keyCode !== 229) {
    event.preventDefault();
    event.currentTarget.form?.requestSubmit();
  }
}

type WebLink = Pick<LinkToolbarProps, "url" | "text" | "range"> & { host: string; anchor: HTMLAnchorElement };

function WebLinkActions({ url, text, range, host, close, leave }: WebLink & { close: () => void; leave: () => void }) {
  const editor = useBlockNoteEditor();
  const { portalContainer } = useContext(WorkspaceDomContext);
  const labels = editor.dictionary.link_toolbar;
  const [open, setOpen] = useState(false);
  const [address, setAddress] = useState(url);
  const [title, setTitle] = useState(text);
  const urlInput = useRef<HTMLTextAreaElement>(null);
  const errorId = useId();
  const destination = webAddress(address);

  function changeOpen(next: boolean) {
    setOpen(next);
    if (next) {
      setAddress(url);
      setTitle(text);
    }
  }

  return (
    <div role="group" aria-label={labels.edit.text}
      onMouseLeave={(event) => { if (!open && !event.currentTarget.querySelector(":focus-visible")) leave(); }}
      className="notes-link-tools flex items-center gap-0.5 rounded-lg border border-border bg-background p-1 text-text shadow-menu">
      <Tooltip interactive content={url} className="min-w-0">
        <ButtonLink variant="ghost" size="small" className="min-w-0 max-w-44 shrink px-2 text-menu text-accent-blue-strong no-underline"
          href={url} target="_blank" rel="noopener noreferrer" aria-label={`${labels.open.tooltip} ${host}`}>
          <ExternalLink className="size-3.5 shrink-0" aria-hidden="true" />
          <bdi className="truncate">{host}</bdi>
        </ButtonLink>
      </Tooltip>
      <span className="mx-0.5 h-4 w-px shrink-0 bg-border" />
      <Popover.Root modal open={open} onOpenChange={changeOpen}>
        <Popover.Trigger render={<Button type="button" variant="ghost" size="small" className="px-2 text-menu" />}>
          <Pencil className="size-3.5" aria-hidden="true" />{labels.edit.text}
        </Popover.Trigger>
        <Popover.Portal container={portalContainer}>
          <Popover.Positioner side="top" align="end" sideOffset={8} collisionPadding={8} className="z-90">
            <Popover.Popup initialFocus={urlInput} aria-label={labels.edit.text}
              className="max-h-(--available-height) w-96 max-w-[calc(100vw-1rem)] overflow-y-auto rounded-xl border border-border bg-background p-3.5 text-text shadow-menu outline-none">
              <EscapeScope onEscape={() => changeOpen(false)} />
              <form className="flex flex-col gap-3" onSubmit={(event) => {
                event.preventDefault();
                if (!destination || !editor.isEditable) return;
                editor.editLink(destination.href, title.trim() ? title : destination.href, range.from);
                close();
              }}>
                <label className="flex flex-col gap-1.5 text-xs font-medium text-subtext">
                  {m.notes_link_address()}
                  <Textarea ref={urlInput} dir="ltr" name="url" rows={1} inputMode="url" autoComplete="off" spellCheck={false}
                    placeholder="https://example.org" value={address} onChange={(event) => setAddress(event.target.value)}
                    aria-invalid={!destination} aria-describedby={destination ? undefined : errorId} onKeyDown={submitOnEnter}
                    className="field-sizing-content max-h-28 min-h-8 resize-none wrap-anywhere text-menu leading-5" />
                </label>
                {!destination && <span id={errorId} role="alert" className="text-xs text-ink-red">{m.notes_link_check_url()}</span>}
                <label className="flex flex-col gap-1.5 text-xs font-medium text-subtext">
                  {m.notes_link_text()}
                  <Textarea dir="auto" name="title" rows={2} className="field-sizing-content max-h-32 min-h-14 resize-none text-menu leading-5"
                    value={title} placeholder={destination?.href} onChange={(event) => setTitle(event.target.value.replace(/\r?\n/g, " "))}
                    onKeyDown={submitOnEnter} />
                </label>
                <div className="flex justify-end gap-1.5">
                  <Popover.Close render={<Button variant="ghost" size="small" type="button" />}>{m.common_cancel()}</Popover.Close>
                  <Button variant="primary" size="small" type="submit" disabled={!destination}>{m.common_save()}</Button>
                </div>
              </form>
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
      <Tooltip interactive content={m.share_copy_link()}>
        <IconButton type="button" size="small" aria-label={m.share_copy_link()} onClick={() => void copyToClipboard(url, m.share_link_copied())}>
          <Copy className="size-3.5" aria-hidden="true" />
        </IconButton>
      </Tooltip>
      <Tooltip interactive content={labels.delete.tooltip}>
        <IconButton type="button" size="small" aria-label={labels.delete.tooltip} onClick={() => {
          editor.deleteLink(range.from);
          close();
        }}>
          <Link2Off className="size-3.5" aria-hidden="true" />
        </IconButton>
      </Tooltip>
    </div>
  );
}

function OtherLinkToolbar(props: LinkToolbarProps) {
  return webHost(props.url) ? null : <LinkToolbar {...props} />;
}

export function NotesLinkToolbar({ webOnly = false }: { webOnly?: boolean }) {
  const editor = useBlockNoteEditor();
  const root = useEditorDOMElement();
  const editable = useEditorState({ editor, selector: ({ editor }) => editor.isEditable });
  const links = useExtension(LinkToolbarExtension);
  const { portalContainer } = useContext(WorkspaceDomContext);
  const [link, setLink] = useState<WebLink>();
  const timer = useRef<number>(undefined);
  const cancelTimer = useCallback(() => window.clearTimeout(timer.current), []);
  const leave = useCallback(() => {
    cancelTimer();
    timer.current = window.setTimeout(() => setLink(undefined), 250);
  }, [cancelTimer]);

  useEffect(() => {
    if (!root || !editable) return undefined;
    function show(mark: ReturnType<typeof links.getLinkAtSelection>) {
      cancelTimer();
      const url = mark?.mark.attrs.href;
      const host = url && webHost(url);
      const anchor = mark && links.getLinkElementAtPos(mark.range.from);
      setLink(mark && url && host && anchor ? { url, host, anchor, range: mark.range, text: mark.text } : undefined);
    }
    function hover(event: MouseEvent) {
      const anchor = event.target instanceof Element && event.target.closest<HTMLAnchorElement>('a[data-inline-content-type="link"]');
      // A widget editor can be nested in the note editor; only its owner can resolve the range.
      if (!anchor || anchor.closest(".bn-editor") !== root) return;
      if (event.relatedTarget instanceof Node && anchor.contains(event.relatedTarget)) return;
      if (event.type === "mouseout") {  leave();; return; }
      cancelTimer();
      timer.current = window.setTimeout(() => {
        if (anchor.isConnected && anchor.matches(":hover")) show(links.getLinkAtElement(anchor));
      }, 200);
    }
    root.addEventListener("mouseover", hover);
    root.addEventListener("mouseout", hover);
    const unsubscribe = editor.onSelectionChange(() => show(links.getLinkAtSelection()));
    const changed = editor.onChange(() => show(undefined));
    return () => {
      cancelTimer();
      root.removeEventListener("mouseover", hover);
      root.removeEventListener("mouseout", hover);
      unsubscribe();
      changed();
      setLink(undefined);
    };
  }, [editor, editable, links, root, leave, cancelTimer]);

  const close = () => {
    cancelTimer();
    setLink(undefined);
  };
  return <>
    {!webOnly && <LinkToolbarController linkToolbar={OtherLinkToolbar} />}
    {editable && link && (
      <Popover.Root open onOpenChange={(open) => { if (!open) close(); }}>
        <Popover.Portal container={portalContainer}>
          <Popover.Positioner anchor={link.anchor} side="top" align="start" sideOffset={6} collisionPadding={8} className="z-80 data-anchor-hidden:invisible">
            <Popover.Popup initialFocus={false} finalFocus={false} role="presentation" onMouseEnter={cancelTimer}>
              <WebLinkActions {...link} key={link.range.from} close={close} leave={leave} />
            </Popover.Popup>
          </Popover.Positioner>
        </Popover.Portal>
      </Popover.Root>
    )}
  </>;
}
