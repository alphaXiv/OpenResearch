import { useCallback, useEffect, useRef, useState } from "react";
import { createReactBlockSpec, type ReactCustomBlockRenderProps } from "@blocknote/react";
import {
  BookmarkPlus, Download, ExternalLink, Film, Image as ImageIcon, ImageOff,
  IndentDecrease, IndentIncrease, Maximize2, MessageSquareText, Play, Trash2, X,
} from "lucide-react";
import { downloadUrl, ImageModal, isBackendApiPath, showAlert } from "./host";
import { applyBlockHierarchyAction, getBlockHierarchyInfo } from "./blockHierarchyHelpers";
import { detectSocialPlatform, parseSocialShareInput, type NoteBlockLike } from "./notesStore";
import { BlockFullscreenOverlay, BlockHoverPill, LatexFigureCaption, OpenBlockTabButton, ResizableEdgeHandles } from "./NotesUiPrimitives";
import { centeredResizableWidthStyle, startSymmetricalResize } from "./resizeHelpers";
export const SOCIAL_VIDEO_IFRAME_SANDBOX = "allow-scripts allow-same-origin allow-presentation allow-popups allow-popups-to-escape-sandbox";

const MEDIA_ASSET_BLOCK_CONFIG = {
  type: "mediaAsset",
  propSchema: {
    kind: { default: "image" as const, values: ["image", "video", "social"] as const },
    src: { default: "" }, linkUrl: { default: "" }, platform: { default: "" }, summary: { default: "" },
    name: { default: "" }, caption: { default: "" }, sourceLabel: { default: "" }, widthPx: { default: 0 },
    favorite: { default: false }, archived: { default: false }, tags: { default: "" }, folderPath: { default: "" },
  },
  content: "none",
} as const;

type MediaAssetBlockRenderProps = ReactCustomBlockRenderProps<typeof MEDIA_ASSET_BLOCK_CONFIG>;
type MediaEditor = MediaAssetBlockRenderProps["editor"];
type MediaEditorBlockId = Parameters<MediaEditor["updateBlock"]>[0];
type MediaEditorBlockUpdate = Parameters<MediaEditor["updateBlock"]>[1];
type MediaEditorPartialBlock = Parameters<MediaEditor["insertBlocks"]>[0][number];

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;
const toNoteBlocks = (blocks: readonly unknown[]): NoteBlockLike[] => blocks.filter((e): e is NoteBlockLike => typeof e === "object" && e !== null);
const isBlockId = (v: unknown): v is MediaEditorBlockId => typeof v === "string" || isRecord(v);
const isBlockUpdate = (v: unknown): v is MediaEditorBlockUpdate => isRecord(v);
const isPartialBlock = (v: unknown): v is MediaEditorPartialBlock => isRecord(v);
const pillBtn = "flex h-6 w-6 cursor-pointer items-center justify-center rounded-xs text-white/90 hover:bg-white/15 hover:text-white";

function MediaAssetBlockView(props: MediaAssetBlockRenderProps) {
  const { kind } = props.block.props;
  const src = props.block.props.src.trim();
  const linkUrl = props.block.props.linkUrl.trim() || src;
  const platform = props.block.props.platform.trim();
  const summary = props.block.props.summary.trim();
  const name = props.block.props.name.trim() || (kind === "video" ? "video.mp4" : kind === "social" ? "灵感收藏" : "image.png");
  const storedCaption = props.block.props.caption;
  const storedWidthPx = props.block.props.widthPx;
  const editable = props.editor.isEditable;

  const [editingCaption, setEditingCaption] = useState(false);
  const [urlDraft, setUrlDraft] = useState("");
  const [unfurling, setUnfurling] = useState(false);
  const [fullscreenOpen, setFullscreenOpen] = useState(false);
  const [embedPlaying, setEmbedPlaying] = useState(false);
  const [coverBroken, setCoverBroken] = useState(false);
  const [mediaBroken, setMediaBroken] = useState(false);
  const [dragWidthPx, setDragWidthPx] = useState<number | null>(null);
  const mediaBoxRef = useRef<HTMLDivElement>(null);
  const inlineVideoRef = useRef<HTMLVideoElement>(null);

  const openFullscreen = useCallback(() => { inlineVideoRef.current?.pause(); setFullscreenOpen(true); }, []);
  useEffect(() => { setCoverBroken(false); setMediaBroken(false); }, [src]);

  const hierarchyInfo = editable ? getBlockHierarchyInfo(toNoteBlocks(props.editor.document), props.block.id) : null;

  const handleStartWidthResize = useCallback((side: "left" | "right", event: React.PointerEvent<HTMLDivElement>) => {
    if (!editable) return;
    startSymmetricalResize({
      event, boxEl: mediaBoxRef.current, axis: side, minWidth: 200, onWidthPreview: setDragWidthPx,
      onCommit: ({ widthPx, maxWidthPx }) => {
        setDragWidthPx(null);
        if (widthPx !== undefined) props.editor.updateBlock(props.block, { props: { widthPx: Math.abs(widthPx - maxWidthPx) < 10 ? 0 : widthPx } });
      },
    });
  }, [editable, props.block, props.editor]);

  const handleCommitInput = async (rawText: string) => {
    const cleaned = rawText.trim();
    if (!cleaned) return;
    const isDirectVideo = /\.(mp4|webm|mov|m4v)(?:[?#].*)?$/i.test(cleaned);
    const isDirectImage = /\.(png|jpe?g|webp|gif|svg|avif)(?:[?#].*)?$/i.test(cleaned) || isBackendApiPath(cleaned) || cleaned.startsWith("/__notes/assets/");
    if (isDirectVideo || isDirectImage) {
      const fileName = cleaned.split(/[/?#]/).filter(Boolean).pop() || (isDirectVideo ? "video.mp4" : "image.png");
      props.editor.updateBlock(props.block, { props: { kind: isDirectVideo ? "video" : "image", src: cleaned, name: fileName } });
      return;
    }
    const parsedSocial = parseSocialShareInput(cleaned);
    if (!parsedSocial) { showAlert("请粘贴有效图片/视频 URL 或小红书/B站/网页分享链接", "error"); return; }
    setUnfurling(true);
    try {
      const r = await fetch(`/__notes/unfurl?url=${encodeURIComponent(parsedSocial.url)}`, { cache: "no-store" });
      const raw: unknown = await r.json();
      const rec = isRecord(raw) ? raw : {};
      const finalUrl = (typeof rec.resolvedUrl === "string" && rec.resolvedUrl) || parsedSocial.url;
      const meta = detectSocialPlatform(finalUrl);
      const finalTitle = parsedSocial.extractedTitle || (typeof rec.title === "string" ? rec.title.trim() : "") || `${meta.platformLabel} 灵感收藏`;
      const finalSummary = parsedSocial.summary || (typeof rec.description === "string" ? rec.description.trim() : "") || "";
      const cover = typeof rec.coverImage === "string" ? rec.coverImage.trim() : "";
      props.editor.updateBlock(props.block, {
        props: { kind: "social", src: cover || finalUrl, linkUrl: finalUrl, platform: meta.platformLabel, summary: finalSummary.slice(0, 220), name: finalTitle, caption: finalTitle },
      });
    } catch {
      const fallbackTitle = parsedSocial.extractedTitle || `${parsedSocial.platformLabel} 灵感收藏`;
      props.editor.updateBlock(props.block, {
        props: { kind: "social", src: parsedSocial.url, linkUrl: parsedSocial.url, platform: parsedSocial.platformLabel, summary: parsedSocial.summary, name: fallbackTitle, caption: fallbackTitle },
      });
    } finally { setUnfurling(false); }
  };

  const handleAddToBookmarkWidget = () => {
    const doc = toNoteBlocks(props.editor.document);
    const targetUrl = linkUrl || src;
    const title = storedCaption || name;
    const meta = detectSocialPlatform(targetUrl);
    const newItem = {
      id: `bm_${Date.now().toString(36)}`,
      groupId: meta.platform === "xiaohongshu" ? "xhs" : meta.platform === "bilibili" || meta.platform === "youtube" ? "video" : meta.platform === "github" ? "code" : "papers",
      platform: platform || meta.platformLabel, icon: meta.badgeIcon, title, url: targetUrl, note: summary, pinned: false,
    };
    const existing = doc.find((b) => b.type === "widget" && b.props?.componentId === "bookmark-tabs");
    if (existing?.id) {
      let curProps: Record<string, unknown> = {};
      try {
        const rawJson = typeof existing.props?.propsJson === "string" && existing.props.propsJson ? existing.props.propsJson : "{}";
        const parsed: unknown = JSON.parse(rawJson);
        curProps = isRecord(parsed) ? parsed : {};
      } catch { curProps = {}; }
      const curItems: unknown[] = Array.isArray(curProps.items) ? curProps.items : [];
      const patch: unknown = { props: { propsJson: JSON.stringify({ ...curProps, items: [newItem, ...curItems] }) } };
      if (isBlockId(existing.id) && isBlockUpdate(patch)) props.editor.updateBlock(existing.id, patch);
      showAlert("已归入当前页「浏览器收藏夹 · 标签组」", "success");
    } else {
      const inserted: readonly unknown[] = [{
        type: "widget",
        props: {
          componentId: "bookmark-tabs",
          propsJson: JSON.stringify({
            activeGroup: newItem.groupId,
            groups: [
              { id: "xhs", name: "小红书灵感", icon: "📕" }, { id: "papers", name: "论文 & 主页", icon: "📄" },
              { id: "code", name: "代码 & 文档", icon: "💻" }, { id: "video", name: "演示视频", icon: "🎬" },
            ],
            items: [newItem],
          }),
          collapsed: false,
        },
      }];
      props.editor.insertBlocks(inserted.filter(isPartialBlock), props.block, "after");
      showAlert("已新建并归入「浏览器收藏夹 · 标签组」", "success");
    }
  };

  const activeWidthPx = dragWidthPx ?? storedWidthPx;
  const socialMeta = detectSocialPlatform(linkUrl);

  const renderHoverActions = (isSocial: boolean) => (
    <BlockHoverPill className="orx-media-hover-bar">
      {editable && hierarchyInfo?.canOutdent && <button type="button" onClick={() => applyBlockHierarchyAction(props.editor, props.block.id, "outdent")} title="提升层级 (Shift+Tab)" aria-label="提升层级" className={pillBtn}><IndentDecrease size={12} /></button>}
      {editable && hierarchyInfo?.canIndent && <button type="button" onClick={() => applyBlockHierarchyAction(props.editor, props.block.id, "indent")} title="缩进子级 (Tab)" aria-label="缩进子级" className={pillBtn}><IndentIncrease size={12} /></button>}
      {isSocial && editable && <button type="button" onClick={handleAddToBookmarkWidget} title="收入收藏夹标签组" aria-label="收入收藏夹标签组" className={pillBtn}><BookmarkPlus size={12} /></button>}
      {!isSocial && editable && <button type="button" onClick={() => setEditingCaption(true)} title={storedCaption ? "编辑图注" : "添加图注"} aria-label="编辑素材说明" className={pillBtn}><MessageSquareText size={12} /></button>}
      {!isSocial && !mediaBroken && <button type="button" onClick={openFullscreen} title="全屏预览" aria-label="全屏预览素材" className={pillBtn}><Maximize2 size={12} /></button>}
      {!isSocial && <button type="button" onClick={() => downloadUrl(name, src)} title={`下载 ${name}`} aria-label="下载素材" className={pillBtn}><Download size={12} /></button>}
      <a href={isSocial ? linkUrl : src} target="_blank" rel="noopener noreferrer" title={isSocial ? "打开原帖链接" : "新窗口打开"} aria-label={isSocial ? "打开原帖链接" : "新窗口打开素材"} className={`${pillBtn} no-underline`}><ExternalLink size={12} /></a>
      {editable && <button type="button" onClick={() => props.editor.removeBlocks([props.block])} title="移除" aria-label="移除素材" className={pillBtn}><Trash2 size={12} /></button>}
      <OpenBlockTabButton blockId={props.block.id} className="text-white/90 hover:bg-white/15 hover:text-white" />
    </BlockHoverPill>
  );

  const resizeHandles = editable && (
    <ResizableEdgeHandles variant="media" enableHeight={false} dragWidthPx={dragWidthPx}
      sizeLabel={dragWidthPx !== null ? `${dragWidthPx}px` : undefined} hoverVisibilityClass="opacity-0 group-hover/media:opacity-100"
      leftAriaLabel="左侧拖拽调节素材宽度" rightAriaLabel="拖拽调节素材宽度"
      onResizeStart={(axis, e) => { if (axis === "left" || axis === "right") handleStartWidthResize(axis, e); }}
      onResetSize={() => props.editor.updateBlock(props.block, { props: { widthPx: 0 } })} />
  );

  if (!src && !linkUrl) {
    return (
      <div tabIndex={-1} contentEditable={false} className="orx-media-asset my-2 w-full rounded-md border border-dashed border-border bg-surface/35 p-2.5 text-xs" onKeyDown={(e) => e.stopPropagation()}>
        <div className="flex items-center gap-1.5">
          <ImageIcon size={13} className="shrink-0 text-muted" />
          <input autoFocus disabled={unfurling} value={urlDraft} onChange={(e) => setUrlDraft(e.target.value)}
            onKeyDown={(e) => {
              e.stopPropagation();
              if (e.key === "Enter" && !e.nativeEvent.isComposing && urlDraft.trim()) { e.preventDefault(); void handleCommitInput(urlDraft); }
              else if (e.key === "Escape" && editable) props.editor.removeBlocks([props.block]);
            }}
            placeholder="粘贴图片/视频 URL，或直接粘贴小红书口令 / B站 / 网页链接回车…"
            className="h-7 min-w-40 flex-1 rounded-xs border border-border-variant bg-background px-2 text-xs text-text outline-none focus:border-border" />
          <OpenBlockTabButton blockId={props.block.id} />
          {editable && <button type="button" aria-label="取消" onClick={() => props.editor.removeBlocks([props.block])} className="flex h-7 w-7 cursor-pointer items-center justify-center rounded-xs text-muted hover:bg-surface hover:text-text"><X size={13} /></button>}
        </div>
      </div>
    );
  }

  if (kind === "social") {
    const hasCover = Boolean(src) && src !== linkUrl && !coverBroken && /^https?:\/\//i.test(src);
    const isXhs = socialMeta.platform === "xiaohongshu" || platform === "小红书";
    return (
      <div tabIndex={-1} draggable={false} onDragStart={(e) => e.preventDefault()} contentEditable={false} data-media-asset-kind="social" className="orx-media-asset my-2 w-full min-w-0 outline-none">
        <div ref={mediaBoxRef} style={centeredResizableWidthStyle(activeWidthPx)} className={`group/media relative rounded-xl border border-border bg-surface/45 p-3 hover:border-border-strong ${activeWidthPx > 0 ? "" : "w-full"}`}>
          {embedPlaying && socialMeta.embedVideoUrl && (
            <div className="mb-2.5 overflow-hidden rounded-lg border border-border-variant bg-black">
              <iframe src={socialMeta.embedVideoUrl} title={storedCaption || name} sandbox={SOCIAL_VIDEO_IFRAME_SANDBOX} allowFullScreen className="h-[320px] w-full border-0" />
            </div>
          )}
          <div className="flex items-start gap-3">
            {hasCover ? (
              <a href={linkUrl} target="_blank" rel="noopener noreferrer" referrerPolicy="no-referrer" className="relative h-20 w-24 shrink-0 overflow-hidden rounded-lg border border-border-variant bg-background">
                <img src={src} alt={storedCaption || name} referrerPolicy="no-referrer" onError={() => setCoverBroken(true)} className="h-full w-full object-cover" />
              </a>
            ) : (
              <a href={linkUrl} target="_blank" rel="noopener noreferrer" className={`flex h-16 w-16 shrink-0 flex-col items-center justify-center rounded-lg border text-lg no-underline ${isXhs ? "border-border bg-accent-red-subtle text-ink-red" : "border-border-variant bg-background text-subtext"}`}>
                <span>{socialMeta.badgeIcon}</span>
                <span className="mt-0.5 text-2xs font-semibold text-muted">{platform || socialMeta.platformLabel}</span>
              </a>
            )}
            <div className="min-w-0 flex-1">
              <div className="mb-1 flex flex-wrap items-center gap-1.5">
                <span className="inline-flex items-center gap-1 rounded-full border border-border-variant bg-background px-2 py-0.5 text-2xs font-medium text-subtext"><span>{socialMeta.badgeIcon}</span><span>{platform || socialMeta.platformLabel}</span></span>
                {socialMeta.embedVideoUrl && (
                  <button type="button" onClick={() => setEmbedPlaying((v) => !v)} className="inline-flex cursor-pointer items-center gap-1 rounded-full border border-border-variant bg-background px-2 py-0.5 text-2xs text-text hover:bg-panel">
                    <Play size={10} /><span>{embedPlaying ? "收起播放器" : "内嵌播放"}</span>
                  </button>
                )}
              </div>
              <a href={linkUrl} target="_blank" rel="noopener noreferrer" className="line-clamp-2 block text-sm leading-snug font-semibold text-text no-underline hover:underline">{storedCaption || name}</a>
              {summary && <p className="mt-1 line-clamp-2 text-xs leading-relaxed text-subtext">{summary}</p>}
              <div className="mt-1.5 truncate font-mono text-2xs text-muted">{linkUrl}</div>
            </div>
          </div>
          {renderHoverActions(true)}
          {resizeHandles}
        </div>
      </div>
    );
  }

  return (
    <figure tabIndex={-1} draggable={false} onDragStart={(e) => e.preventDefault()} contentEditable={false} data-media-asset-kind={kind} className="orx-media-asset orx-latex-fig mx-0 my-3 w-full min-w-0 outline-none">
      <div ref={mediaBoxRef} style={centeredResizableWidthStyle(activeWidthPx)} className={`group/media relative ${activeWidthPx > 0 ? "" : "w-full"}`}>
        <div className="relative rounded-sm">
          {mediaBroken ? (
            <div className="flex min-h-36 w-full flex-col items-center justify-center gap-1.5 rounded-md border border-dashed border-border-variant bg-surface/35 px-4 py-6 text-center">
              {kind === "video" ? <Film size={20} className="text-muted" /> : <ImageOff size={20} className="text-muted" />}
              <span className="max-w-full truncate text-xs font-medium text-subtext">{storedCaption || name}</span>
              <span className="text-2xs text-muted">{kind === "video" ? "视频资源不可用或无法解码" : "图片资源不可用或无法加载"}</span>
              {src && <a href={src} target="_blank" rel="noopener noreferrer" className="mt-1 inline-flex items-center gap-1 rounded-xs border border-border-variant bg-background px-2 py-0.5 text-2xs text-text no-underline hover:bg-surface"><ExternalLink size={11} /><span>新窗口尝试打开</span></a>}
            </div>
          ) : kind === "video" ? (
            <video ref={inlineVideoRef} src={src} controls playsInline preload="metadata" aria-label={storedCaption || name} onError={() => setMediaBroken(true)} className="block max-h-[540px] w-full rounded-sm bg-black/90 object-contain" />
          ) : (
            <img src={src} alt={storedCaption || name} loading="lazy" referrerPolicy="no-referrer" onError={() => setMediaBroken(true)} onClick={openFullscreen} className="block max-h-[540px] w-full cursor-zoom-in rounded-sm object-contain" />
          )}
          {renderHoverActions(false)}
          {resizeHandles}
        </div>
        <LatexFigureCaption value={storedCaption} editable={editable} editing={editingCaption} onEditingChange={setEditingCaption}
          onCommit={(cleaned) => props.editor.updateBlock(props.block, { props: { caption: cleaned } })} />
      </div>
      {fullscreenOpen && kind === "image" && !mediaBroken && (
        <ImageModal src={src} alt={storedCaption || name} name={name} onError={() => { setMediaBroken(true); setFullscreenOpen(false); }} onClose={() => setFullscreenOpen(false)} />
      )}
      {fullscreenOpen && kind === "video" && !mediaBroken && (
        <BlockFullscreenOverlay ariaLabel="视频全屏预览" darkBackdrop onClose={() => setFullscreenOpen(false)}>
          <video src={src} controls autoPlay playsInline onError={() => { setMediaBroken(true); setFullscreenOpen(false); }} onClick={(e) => e.stopPropagation()} className="max-h-[90vh] max-w-[92vw] rounded-md bg-black shadow-modal" />
        </BlockFullscreenOverlay>
      )}
    </figure>
  );
}

export const createMediaAssetBlock = createReactBlockSpec(MEDIA_ASSET_BLOCK_CONFIG, {
  render: (props) => <MediaAssetBlockView {...props} />,
  toExternalHTML: (props) => {
    const { kind, src, linkUrl, caption, name } = props.block.props;
    if (kind === "social") return <p><a href={linkUrl || src}>{caption || name || linkUrl}</a></p>;
    return <figure>{kind === "video" ? <video src={src} controls /> : <img src={src} alt={caption || name} />}{caption && <figcaption>{caption}</figcaption>}</figure>;
  },
});
