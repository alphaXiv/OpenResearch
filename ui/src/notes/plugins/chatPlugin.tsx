import { lazy, Suspense } from "react";
import { MessagesSquare } from "lucide-react";
import { loadChatAppearance, resolveChatAppearance } from "./chat/chatAppearance";
import type { NotePlugin } from "../pluginTypes";

const LazyChatEmbedPluginView = lazy(() =>
  import("./chat/NotesChatEmbed").then((mod) => ({ default: mod.ChatEmbedPluginView })),
);

function buildChatBlockProps(overrideProps?: Record<string, unknown>): Record<string, string | number | boolean> {
  const base: Record<string, string | number | boolean> = {
    sessionId: "",
    projectId: "",
    title: "",
    customTitle: "",
    collapsed: false,
    sideMapOpen: false,
    showSideMapButton: true,
    showOpenBlockTabButton: true,
    showFloatButton: true,
    showFullscreenButton: true,
    showPinButton: true,
    widthPx: 0,
    heightPx: 420,
    mainPanePct: 0,
    mapPanePct: 0,
    assistantX: 0.985,
    assistantY: 0.78,
    assistantNotes: "",
    assistantOutputs: "",
    assistantSessionId: "",
    assistantWide: false,
    assistantQueue: "",
    assistantAutoDispatch: false,
    heightMode: "normal",
    ...resolveChatAppearance({ ...loadChatAppearance(), ...overrideProps }),
  };
  if (overrideProps) {
    for (const [k, v] of Object.entries(overrideProps)) {
      if (k in base && (typeof v === "string" || typeof v === "number" || typeof v === "boolean")) {
        base[k] = v;
      }
    }
  }
  return base;
}

export const chatPlugin: NotePlugin = {
  id: "chat",
  name: "嵌入对话 · 思维导图",
  layer: 1,
  description: "将 OpenResearch 对话嵌入笔记，支持 2D 思维导图分叉与结论摘录",
  nativeComponents: [
    {
      id: "chat-embed",
      blockType: "chatEmbed",
      name: "嵌入对话 · 思维导图",
      icon: "💬",
      slashCommand: "chat",
      badge: "Layer 1",
      description: "将 OpenResearch 对话活页嵌入笔记，支持思维导图分叉与结论摘录",
      keywords: ["chat", "chatembed", "orx", "对话", "会话", "思维导图"],
      defaultBlockProps: buildChatBlockProps(),
    },
  ],
  buildCoreBlock: (componentId, overrideProps) =>
    componentId === "chat-embed" || componentId === "chatEmbed"
      ? { type: "chatEmbed", props: buildChatBlockProps(overrideProps) }
      : null,
  blocks: {
    chatEmbed: (props) => (
      <Suspense fallback={<div className="my-1.5 rounded-lg border border-border bg-surface/35 px-3 py-2 text-xs text-muted">加载嵌入对话…</div>}>
        <LazyChatEmbedPluginView {...props} />
      </Suspense>
    ),
  },
  slashItems: (ctx) => [
    {
      title: "/chat",
      subtext: "嵌入 OpenResearch 对话",
      badge: "ORX",
      aliases: ["chat", "orx", "openresearch", "duihua", "对话", "会话", "嵌入对话"],
      group: "常用",
      icon: <MessagesSquare size={13} />,
      onItemClick: () => ctx.insertOrUpdateBlock({ type: "chatEmbed", props: buildChatBlockProps() }),
    },
  ],
};
