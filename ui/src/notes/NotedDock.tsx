import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Columns2, Maximize2, Minimize2, NotebookText, X } from "lucide-react";
import { IconButton, Spinner, Tooltip } from "./host";
import { m } from "./host";
import type { NotesTabProps, OpenNoteBlockTab } from "./NotesTab";

const Editor = lazy(() => import("./NotesTab").then(module => ({ default: module.NotesTab })));
const request = "noted:open";
const query = new URLSearchParams(window.location.search);
const link = query.get("ref");
const mode = query.get("notes");
const fromLink = Boolean(link || (mode && mode !== "0" && mode !== "false"));
const keyOf = (block: OpenNoteBlockTab) => `${block.noteId  }#${  block.blockId}`;

export function openNoted() {
  window.dispatchEvent(new Event(request));
}

export function NotedDock(props: NotesTabProps) {
  const [visible, setVisible] = useState(fromLink);
  const [started, setStarted] = useState(fromLink);
  const [wide, setWide] = useState(mode !== "split");
  const [blocks, setBlocks] = useState<OpenNoteBlockTab[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [split, setSplit] = useState<string | null>(null);
  const dock = useRef<HTMLElement>(null);
  const active = blocks.find(block => keyOf(block) === selected) ?? null;
  const secondary = blocks.find(block => keyOf(block) === split) ?? null;
  const openBlock = useCallback((block: OpenNoteBlockTab) => {
    const key = keyOf(block);
    setBlocks(old => [...old.filter(item => keyOf(item) !== key), block]);
    setSelected(key);
    setSplit(old => old === key ? null : old);
  }, []);
  const home = useCallback(() => setSelected(null), []);
  useEffect(() => {
    const open = () => { setStarted(true); setVisible(true); };
    window.addEventListener(request, open);
    return () => window.removeEventListener(request, open);
  }, []);
  useLayoutEffect(() => {
    const el = dock.current;
    if (!visible || !el) return undefined;
    const behind = Array.from(el.parentElement?.children ?? []).filter(
      (child): child is HTMLElement => child !== el && child instanceof HTMLElement && !child.inert,
    );
    if (wide) behind.forEach(child => { child.inert = true; });
    el.focus({ preventScroll: true });
    return () => { if (wide) behind.forEach(child => { child.inert = false; }); };
  }, [visible, wide]);

  if (!started) return null;
  const zoom = wide ? m.app_restore_panel() : m.app_expand_panel();
  const splitLabel = secondary ? m.notes_split_close() : m.notes_split_open();
  const tabStyle = "flex h-8 items-center gap-1.5 rounded-md px-2 text-menu text-subtext hover:bg-hover aria-pressed:bg-surface aria-pressed:text-text";
  return (
    <aside ref={dock} data-noted-dock="" tabIndex={-1} aria-label={m.notes_tab_title()}
      className={!visible ? "hidden" : `flex min-h-0 min-w-0 flex-col overflow-hidden border-s border-border bg-background outline-none ${ 
        wide ? "absolute inset-0 z-50 max-md:z-[66]" : "relative z-30 w-[55%] max-md:absolute max-md:inset-0 max-md:w-full max-md:z-[66]"}`}>
      <header className="flex h-10 shrink-0 items-center gap-1 border-b border-border px-2">
        <div className="flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
          <button type="button" className={tabStyle} aria-pressed={!active} onClick={home}>
            <NotebookText size={15} aria-hidden="true" />{m.notes_tab_title()}
          </button>
          {blocks.map(block => {
            const key = keyOf(block);
            return (
              <div key={key} className="flex shrink-0 items-center">
                <button type="button" className={tabStyle} aria-pressed={active === block}
                  onClick={() => { setSelected(key); if (split === key) setSplit(null); }}>
                  <span className="max-w-48 truncate">{block.label}</span>
                </button>
                <IconButton size="small" aria-label={m.closable_tab_close_tab()} onClick={() => {
                  setBlocks(old => old.filter(item => keyOf(item) !== key));
                  if (split === key) setSplit(null);
                  if (selected === key) home();
                }}><X size={13} /></IconButton>
              </div>
            );
          })}
        </div>
        {(active || secondary) && <Tooltip interactive content={splitLabel}>
          <IconButton size="small" aria-label={splitLabel} aria-pressed={Boolean(secondary)}
            onClick={() => { setSplit(secondary ? null : selected); home(); }}><Columns2 size={15} /></IconButton>
        </Tooltip>}
        <Tooltip interactive content={zoom}>
          <IconButton size="small" className="max-md:hidden" aria-label={zoom} onClick={() => setWide(prev => !prev)}>
            {wide ? <Minimize2 size={15} /> : <Maximize2 size={15} />}
          </IconButton>
        </Tooltip>
        <Tooltip interactive content={m.app_close_panel()}>
          <IconButton size="small" aria-label={m.app_close_panel()} onClick={() => setVisible(false)}><X size={15} /></IconButton>
        </Tooltip>
      </header>
      <Suspense fallback={<Spinner />}>
        <Editor {...props} initialNoteRef={link} activeBlockTab={active} splitBlockTab={secondary}
          onOpenBlockTab={openBlock} onShowSourceNote={home}
          onOpenSession={(sid, pid) => { setVisible(false); props.onOpenSession?.(sid, pid); }}
          onOpenFile={(...args) => { setVisible(false); props.onOpenFile?.(...args); }} />
      </Suspense>
    </aside>
  );
}
