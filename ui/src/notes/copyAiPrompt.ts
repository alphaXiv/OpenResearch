const COPY_AI_PROMPT_KEY = "openresearch-notes-copy-ai-prompt";

export const PI_DEBUG_COPY_AI_PROMPT = [
  "按 $pi-debug 工作流处理上面的请求。先读技能并确认目标仓库、工作树、实际入口、允许改动的范围和验收条件。按当前工作区默认模型执行，避免无故切换环境。",
  "1. 先复现：用 orx-debug doctor 确认服务，用真实 UI 和隔离笔记或 fixture 记录失败操作与预期。无法复现时说明证据和限制。",
  "2. 再定位：已有索引时优先用 CodeGraph 查调用链，再用 rg、ast-grep 和局部读取补证据。用 RTK 和 jq 精简输出，原始日志留在本地。",
  "3. 在请求授权的范围内做最小修复；仅要求排查时记录原因与建议。同一个问题续跑原 Pi 会话，保留证据和 diff。",
  "4. 用 Playwright 重走用户操作，断言实际结果，再运行相关回归和类型检查。汇报已验证与未验证项。需要核算费用时，用 orx-debug pi-audit 统计输入、缓存、输出 token 和估算费用，有条件时对照实际账单。",
].join("\n");

export function loadCopyAiPrompt(): string {
  return (localStorage.getItem(COPY_AI_PROMPT_KEY) ?? "").trim();
}

export function saveCopyAiPrompt(prompt: string): void {
  const trimmed = prompt.trim();
  if (!trimmed) {
    localStorage.removeItem(COPY_AI_PROMPT_KEY);
    return;
  }
  localStorage.setItem(COPY_AI_PROMPT_KEY, trimmed);
}

export function appendCopyAiPrompt(payload: string): string {
  let prompt: string;
  try {
    prompt = loadCopyAiPrompt().trim();
  } catch {
    // Copy still works when the browser blocks access to local storage.
    return payload;
  }
  return prompt ? `${payload}\n\n---\n\n${prompt}` : payload;
}

/**
 * Copy text using the Async Clipboard API first, falling back to `execCommand("copy")` inside
 * `container` (important inside focus-trapped modal portals) when `writeText` is unavailable or rejected.
 * Throws a user-actionable `Error` only when both paths fail.
 */
export async function copyPromptTextWithFallback(
  text: string,
  options?: { container?: HTMLElement | null; unavailableMessage?: string },
): Promise<void> {
  let primaryError: unknown = null;
  const clipboard: Partial<Clipboard> | undefined =
    typeof navigator !== "undefined" ? navigator.clipboard : undefined;
  if (clipboard && typeof clipboard.writeText === "function") {
    try {
      await clipboard.writeText(text);
      return;
    } catch (error) {
      primaryError = error;
    }
  }

  if (typeof document === "undefined") {
    throw primaryError instanceof Error
      ? primaryError
      : new Error(options?.unavailableMessage || "Clipboard is unavailable.");
  }

  const host = options?.container ?? (document.body as HTMLElement | null);
  if (!host) {
    throw primaryError instanceof Error
      ? primaryError
      : new Error(options?.unavailableMessage || "Clipboard is unavailable.");
  }

  const previousFocus = document.activeElement;
  const field = document.createElement("textarea");
  field.value = text;
  field.readOnly = true;
  field.setAttribute("aria-hidden", "true");
  field.style.cssText = "position:fixed;top:0;inset-inline-start:0;opacity:0;pointer-events:none";
  host.appendChild(field);
  try {
    field.focus({ preventScroll: true });
    field.select();
    field.setSelectionRange(0, text.length);
    const copied = typeof document.execCommand === "function" && document.execCommand("copy");
    if (!copied) {
      const reason =
        primaryError instanceof Error && primaryError.message
          ? primaryError.message
          : options?.unavailableMessage || "Clipboard is unavailable.";
      throw new Error(reason);
    }
  } finally {
    field.remove();
    if (previousFocus instanceof HTMLElement) {
      previousFocus.focus({ preventScroll: true });
    }
  }
}
