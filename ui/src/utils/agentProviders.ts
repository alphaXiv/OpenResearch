import type { HarnessId, OpenCodeProvider } from "@/api/api";
import { m } from "@/paraglide/messages.js";
import type { Brand } from "@/components/settings/HarnessLogo";

export type KeySignIn = { kind: "key"; id: string; platform: string; keyUrl?: string; plan?: string; harness?: "codex" };
export type OAuthSignIn = { kind: "oauth"; integration: string; method?: string; plan?: string; label?: string };

export type SignIn =
  | KeySignIn
  | OAuthSignIn
  | { kind: "opencode"; id: string; keyUrl?: string }
  | { kind: "profile"; harness: "claude-code" | "codex"; plan?: string }
  | { kind: "agent"; harness: HarnessId }
  | { kind: "endpoint"; guide?: true };

export type AgentTile = {
  id: string;
  name: string;
  mark: { brand: Brand } | { harness: HarnessId; logo?: string } | { icon: "endpoint" | "local" | "custom" } | { letter: string };
  blurb?: () => string;
  methods: SignIn[];
};

const CLAUDE: AgentTile = { id: "claude-code", name: "Claude Code", mark: { harness: "claude-code" }, blurb: m.add_agent_claude_blurb, methods: [{ kind: "profile", harness: "claude-code" }] };
const OPENAI_KEY: KeySignIn = { kind: "key", id: "openai", platform: "OpenAI", keyUrl: "https://platform.openai.com/api-keys" };
export const CODEX_KEY: KeySignIn = { ...OPENAI_KEY, harness: "codex" };
export const CODEX: AgentTile = {
  id: "codex", name: "Codex", mark: { harness: "codex" }, blurb: m.add_agent_codex_plan_or_key,
  methods: [{ kind: "profile", harness: "codex", plan: "ChatGPT" }, CODEX_KEY],
};
export const OPENCODE: AgentTile = { id: "opencode", name: "OpenCode", mark: { harness: "opencode" }, blurb: m.add_agent_opencode_blurb, methods: [] };
export const CURSOR: AgentTile = { id: "cursor", name: "Cursor", mark: { harness: "cursor" }, methods: [{ kind: "agent", harness: "cursor" }] };
export const ANTIGRAVITY: AgentTile = { id: "antigravity", name: "Antigravity", mark: { harness: "antigravity" }, methods: [{ kind: "agent", harness: "antigravity" }] };
export const LISTED_PRESETS = ["Grok Build", "Pi", "DeepSeek Harness", "ZCode"];
export const OPENCODE_OFF = "opencode:*";
export const OPENCODE_GO: AgentTile = {
  id: "opencode-go", name: "OpenCode Go", mark: { harness: "opencode" }, blurb: m.add_agent_opencode_go_blurb,
  methods: [
    { kind: "oauth", integration: "opencode", plan: "OpenCode account" },
    { kind: "key", id: "opencode-go", platform: "OpenCode Go", keyUrl: "https://opencode.ai/console" },
  ],
};
export const LABS: AgentTile[] = [
  {
    id: "deepseek", name: "DeepSeek", mark: { brand: "deepseek" },
    methods: [
      { kind: "key", id: "deepseek", platform: "DeepSeek", keyUrl: "https://platform.deepseek.com/api_keys" },
    ],
  },
  {
    id: "kimi", name: "Kimi", mark: { brand: "kimi" },
    methods: [
      { kind: "key", id: "kimi-code-plan-global", plan: "Kimi Code membership", platform: "Kimi", keyUrl: "https://www.kimi.ai/code/console" },
      { kind: "key", id: "moonshotai", platform: "Moonshot", keyUrl: "https://platform.kimi.ai/console/api-keys" },
    ],
  },
  {
    id: "grok", name: "Grok", mark: { brand: "grok" },
    methods: [
      { kind: "oauth", integration: "xai", plan: "SuperGrok or X Premium+" },
      { kind: "key", id: "xai", platform: "xAI", keyUrl: "https://console.x.ai" },
    ],
  },
  {
    id: "glm", name: "GLM", mark: { brand: "zai" },
    methods: [
      { kind: "key", id: "zai-coding-plan", plan: "GLM Coding Plan", platform: "Z.ai", keyUrl: "https://z.ai/subscribe" },
      { kind: "key", id: "zai", platform: "Z.ai", keyUrl: "https://z.ai/manage-apikey/apikey-list" },
    ],
  },
  {
    id: "qwen", name: "Qwen", mark: { brand: "qwen" },
    methods: [{ kind: "key", id: "alibaba", platform: "Alibaba Cloud", keyUrl: "https://modelstudio.console.alibabacloud.com/ap-southeast-1/settings/api-key" }],
  },
  {
    id: "minimax", name: "MiniMax", mark: { brand: "minimax" },
    methods: [
      { kind: "key", id: "minimax-coding-plan", plan: "MiniMax M Plan", platform: "MiniMax", keyUrl: "https://platform.minimax.io/console/plan" },
      { kind: "key", id: "minimax", platform: "MiniMax", keyUrl: "https://platform.minimax.io/console/keys" },
    ],
  },
  {
    id: "gemini", name: "Gemini", mark: { brand: "gemini" },
    methods: [
      { kind: "key", id: "google", platform: "Google AI Studio", keyUrl: "https://aistudio.google.com/apikey" },
    ],
  },
];
export const OPENROUTER: AgentTile = {
  id: "openrouter", name: "OpenRouter", mark: { brand: "openrouter" }, blurb: m.add_agent_openrouter_blurb,
  methods: [{ kind: "key", id: "openrouter", platform: "OpenRouter", keyUrl: "https://openrouter.ai/keys" }],
};
const listedTile = (id: string, name: string, mark: AgentTile["mark"], keyUrl?: string): AgentTile => ({ id, name, mark, methods: [{ kind: "opencode", id, keyUrl }] });
export const MORE_PROVIDERS = [
  listedTile("github-copilot", "GitHub Copilot", { brand: "github-copilot" }),
  { id: "openai", name: "OpenAI", mark: { harness: "codex" }, methods: [{ kind: "oauth", integration: "openai", plan: "ChatGPT" }, OPENAI_KEY] } satisfies AgentTile,
  listedTile("anthropic", "Anthropic", { brand: "anthropic" }, "https://platform.claude.com/settings/keys"),
  listedTile("huggingface", "Hugging Face", { brand: "huggingface" }, "https://huggingface.co/settings/tokens"),
  listedTile("amazon-bedrock", "Amazon Bedrock", { brand: "bedrock" }, "https://console.aws.amazon.com/bedrock/home#/api-keys"),
  listedTile("groq", "Groq", { brand: "groq" }, "https://console.groq.com/keys"),
  listedTile("cerebras", "Cerebras", { brand: "cerebras" }, "https://cloud.cerebras.ai"),
  listedTile("togetherai", "Together AI", { brand: "together" }, "https://api.together.ai/settings/api-keys"),
  listedTile("fireworks-ai", "Fireworks AI", { brand: "fireworks" }, "https://app.fireworks.ai/settings/users/api-keys"),
  listedTile("mistral", "Mistral", { brand: "mistral" }, "https://console.mistral.ai/api-keys"),
  listedTile("nvidia", "NVIDIA", { brand: "nvidia" }, "https://build.nvidia.com/settings/api-keys"),
  listedTile("vercel", "Vercel AI Gateway", { brand: "vercel" }, "https://vercel.com/d?to=%2F%5Bteam%5D%2F%7E%2Fai%2Fapi-keys"),
  listedTile("ollama-cloud", "Ollama Cloud", { brand: "ollama" }, "https://ollama.com/settings/keys"),
  listedTile("deepinfra", "DeepInfra", { brand: "deepinfra" }, "https://deepinfra.com/dash/keys"),
  listedTile("baseten", "Baseten", { brand: "baseten" }, "https://app.baseten.co/settings/api_keys"),
  {
    id: "thinkingmachines", name: "Thinking Machines", mark: { brand: "thinkingmachines" },
    methods: [{ kind: "key", id: "thinkingmachines", platform: "Tinker", keyUrl: "https://tinker-console.thinkingmachines.ai/keys" }],
  } satisfies AgentTile,
];
export const NAMED_LABS = ["grok", "deepseek", "kimi"].flatMap((id) => LABS.find((tile) => tile.id === id) ?? []);
const PROVIDER_TILES = [OPENCODE_GO, ...LABS, OPENROUTER, ...MORE_PROVIDERS];
export const RECOMMENDED_TILES = [CLAUDE, CODEX, OPENCODE];
const PROVIDER_MARKS: Record<string, AgentTile["mark"]> = {
  moonshotai: { brand: "moonshot" }, kimi: { brand: "kimi" }, zhipuai: { brand: "zai" }, alibaba: { brand: "qwen" }, minimax: { brand: "minimax" }, opencode: { harness: "opencode" },
};

export function providerIds(tile: AgentTile) {
  return tile.methods.flatMap((method) => (method.kind === "key" && !method.harness) || method.kind === "opencode" ? [method.id] : method.kind === "oauth" ? [method.integration] : []);
}

export function providerTile(provider: Pick<OpenCodeProvider, "id" | "canonical" | "name"> & Partial<Pick<OpenCodeProvider, "kind">>): { tile: AgentTile; key?: KeySignIn } {
  const id = provider.canonical ?? provider.id;
  const tile = PROVIDER_TILES.find((candidate) => providerIds(candidate).includes(id));
  if (!tile) {
    const variant = Object.entries(PROVIDER_MARKS).find(([base]) => id === base || id.startsWith(`${base}-`));
    return { tile: listedTile(id, provider.name, variant?.[1] ?? { letter: provider.name.slice(0, 1).toUpperCase() }) };
  }
  if (provider.kind !== "key") return { tile };
  const signIn = tile.methods.find((method) => ((method.kind === "key" && !method.harness) || method.kind === "opencode") && method.id === id);
  if (signIn?.kind === "opencode") return { tile, key: { kind: "key", id, platform: tile.name, keyUrl: signIn.keyUrl } };
  return { tile, key: signIn?.kind === "key" ? signIn : undefined };
}

export function providerRank(provider: Pick<OpenCodeProvider, "id" | "canonical">) {
  const id = provider.canonical ?? provider.id;
  const index = PROVIDER_TILES.findIndex((tile) => providerIds(tile).includes(id));
  return index < 0 ? Number.MAX_SAFE_INTEGER : index;
}

export function profileTile(harness: HarnessId) {
  return harness === "codex" ? CODEX : CLAUDE;
}

export function keyKind(method: KeySignIn) {
  return method.plan ? m.add_agent_subscription() : m.add_agent_api_key();
}

const ENV_VAR_PROVIDERS: Record<string, string> = {
  OPENAI_API_KEY: "openai",
  ANTHROPIC_API_KEY: "anthropic",
  OPENROUTER_API_KEY: "openrouter",
  GEMINI_API_KEY: "google",
  GOOGLE_API_KEY: "google",
  GOOGLE_GENERATIVE_AI_API_KEY: "google",
  DEEPSEEK_API_KEY: "deepseek",
  XAI_API_KEY: "xai",
  GROQ_API_KEY: "groq",
  MOONSHOT_API_KEY: "moonshotai",
  ZAI_API_KEY: "zai",
  ZHIPU_API_KEY: "zai",
  DASHSCOPE_API_KEY: "alibaba",
  MINIMAX_API_KEY: "minimax",
  HF_TOKEN: "huggingface",
  TINKER_API_KEY: "thinkingmachines",
  CEREBRAS_API_KEY: "cerebras",
  TOGETHER_API_KEY: "togetherai",
  FIREWORKS_API_KEY: "fireworks-ai",
  MISTRAL_API_KEY: "mistral",
  NVIDIA_API_KEY: "nvidia",
  AI_GATEWAY_API_KEY: "vercel",
  OLLAMA_API_KEY: "ollama-cloud",
  DEEPINFRA_API_KEY: "deepinfra",
  BASETEN_API_KEY: "baseten",
};

export function envVarProvider(envKey: string): string | undefined {
  return ENV_VAR_PROVIDERS[envKey];
}
