export interface LatexCompletionItem {
  command: string;
  label: string;
  /** Snippet text where `$0` marks the desired cursor offset after insertion. */
  snippet: string;
  preview: string;
}

export const LATEX_COMPLETIONS: readonly LatexCompletionItem[] = [
  { command: "\\frac", label: "分式", snippet: "\\frac{$0}{}", preview: "a/b" },
  { command: "\\mathcal", label: "花体", snippet: "\\mathcal{$0}", preview: "𝓛" },
  { command: "\\mathbb", label: "黑板粗体", snippet: "\\mathbb{$0}", preview: "𝔼, ℝ" },
  { command: "\\mathbf", label: "粗体向量", snippet: "\\mathbf{$0}", preview: "x" },
  { command: "\\boldsymbol", label: "粗体希腊向量", snippet: "\\boldsymbol{$0}", preview: "τ, ω" },
  { command: "\\mathrm", label: "正体算符/李群", snippet: "\\mathrm{$0}", preview: "SE(3)" },
  { command: "\\text", label: "正体文本", snippet: "\\text{$0}", preview: "abc" },
  { command: "\\sum", label: "求和", snippet: "\\sum_{$0}^{}", preview: "∑" },
  { command: "\\prod", label: "连乘", snippet: "\\prod_{$0}^{}", preview: "∏" },
  { command: "\\int", label: "积分", snippet: "\\int_{$0}^{}", preview: "∫" },
  { command: "\\lim", label: "极限", snippet: "\\lim_{$0}", preview: "lim" },
  { command: "\\sqrt", label: "开方", snippet: "\\sqrt{$0}", preview: "√" },
  { command: "\\norm", label: "L2 范数", snippet: "\\left\\| $0 \\right\\|_2^2", preview: "‖·‖₂²" },
  { command: "\\abs", label: "绝对值", snippet: "\\left| $0 \\right|", preview: "|·|" },
  { command: "\\langle", label: "内积括号", snippet: "\\left\\langle $0 \\right\\rangle", preview: "⟨·⟩" },
  { command: "\\left", label: "自适应括号", snippet: "\\left( $0 \\right)", preview: "( )" },
  { command: "\\expect", label: "期望", snippet: "\\mathbb{E}_{$0}\\left[  \\right]", preview: "𝔼[·]" },
  { command: "\\var", label: "方差", snippet: "\\operatorname{Var}\\left[$0\\right]", preview: "Var[·]" },
  { command: "\\cov", label: "协方差", snippet: "\\operatorname{Cov}\\left($0, \\right)", preview: "Cov(·)" },
  { command: "\\kl", label: "KL 散度", snippet: "D_{\\mathrm{KL}}\\left($0 \\,\\|\\, \\right)", preview: "D_KL(p‖q)" },
  { command: "\\loss", label: "损失函数", snippet: "\\mathcal{L}_{$0}(\\theta)", preview: "𝓛(θ)" },
  { command: "\\argmin", label: "极小化自变量", snippet: "\\operatorname*{arg\\,min}_{$0}", preview: "argmin" },
  { command: "\\argmax", label: "极大化自变量", snippet: "\\operatorname*{arg\\,max}_{$0}", preview: "argmax" },
  { command: "\\softmax", label: "Softmax", snippet: "\\operatorname{softmax}\\left($0\\right)", preview: "softmax" },
  { command: "\\clip", label: "PPO 裁剪", snippet: "\\operatorname{clip}\\left($0, 1-\\epsilon, 1+\\epsilon\\right)", preview: "clip(·)" },
  { command: "\\tr", label: "矩阵迹", snippet: "\\operatorname{tr}\\left($0\\right)", preview: "tr(·)" },
  { command: "\\diag", label: "对角阵", snippet: "\\operatorname{diag}\\left($0\\right)", preview: "diag(·)" },
  { command: "\\binom", label: "组合数", snippet: "\\binom{$0}{}", preview: "C(n,k)" },
  { command: "\\alpha", label: "alpha", snippet: "\\alpha$0", preview: "α" },
  { command: "\\beta", label: "beta", snippet: "\\beta$0", preview: "β" },
  { command: "\\gamma", label: "gamma", snippet: "\\gamma$0", preview: "γ" },
  { command: "\\delta", label: "delta", snippet: "\\delta$0", preview: "δ" },
  { command: "\\epsilon", label: "epsilon", snippet: "\\epsilon$0", preview: "ϵ" },
  { command: "\\varepsilon", label: "varepsilon", snippet: "\\varepsilon$0", preview: "ε" },
  { command: "\\zeta", label: "zeta (阻尼比)", snippet: "\\zeta$0", preview: "ζ" },
  { command: "\\eta", label: "eta (学习率)", snippet: "\\eta$0", preview: "η" },
  { command: "\\theta", label: "theta", snippet: "\\theta$0", preview: "θ" },
  { command: "\\vartheta", label: "vartheta", snippet: "\\vartheta$0", preview: "ϑ" },
  { command: "\\kappa", label: "kappa (曲率)", snippet: "\\kappa$0", preview: "κ" },
  { command: "\\lambda", label: "lambda", snippet: "\\lambda$0", preview: "λ" },
  { command: "\\mu", label: "mu", snippet: "\\mu$0", preview: "μ" },
  { command: "\\nu", label: "nu", snippet: "\\nu$0", preview: "ν" },
  { command: "\\xi", label: "xi", snippet: "\\xi$0", preview: "ξ" },
  { command: "\\pi", label: "pi", snippet: "\\pi$0", preview: "π" },
  { command: "\\rho", label: "rho (重要性比率)", snippet: "\\rho$0", preview: "ρ" },
  { command: "\\sigma", label: "sigma", snippet: "\\sigma$0", preview: "σ" },
  { command: "\\tau", label: "tau (关节力矩)", snippet: "\\tau$0", preview: "τ" },
  { command: "\\phi", label: "phi", snippet: "\\phi$0", preview: "ϕ" },
  { command: "\\varphi", label: "varphi", snippet: "\\varphi$0", preview: "φ" },
  { command: "\\chi", label: "chi", snippet: "\\chi$0", preview: "χ" },
  { command: "\\psi", label: "psi (偏航角)", snippet: "\\psi$0", preview: "ψ" },
  { command: "\\omega", label: "omega (角速度)", snippet: "\\omega$0", preview: "ω" },
  { command: "\\Gamma", label: "Gamma", snippet: "\\Gamma$0", preview: "Γ" },
  { command: "\\Delta", label: "Delta", snippet: "\\Delta$0", preview: "Δ" },
  { command: "\\Theta", label: "Theta", snippet: "\\Theta$0", preview: "Θ" },
  { command: "\\Lambda", label: "Lambda", snippet: "\\Lambda$0", preview: "Λ" },
  { command: "\\Pi", label: "Pi", snippet: "\\Pi$0", preview: "Π" },
  { command: "\\Sigma", label: "Sigma", snippet: "\\Sigma$0", preview: "Σ" },
  { command: "\\Phi", label: "Phi", snippet: "\\Phi$0", preview: "Φ" },
  { command: "\\Psi", label: "Psi", snippet: "\\Psi$0", preview: "Ψ" },
  { command: "\\Omega", label: "Omega", snippet: "\\Omega$0", preview: "Ω" },
  { command: "\\nabla", label: "梯度算子", snippet: "\\nabla_{$0}", preview: "∇" },
  { command: "\\partial", label: "偏导", snippet: "\\partial $0", preview: "∂" },
  { command: "\\infty", label: "无穷", snippet: "\\infty$0", preview: "∞" },
  { command: "\\cdot", label: "点乘", snippet: "\\cdot $0", preview: "·" },
  { command: "\\times", label: "叉乘", snippet: "\\times $0", preview: "×" },
  { command: "\\odot", label: "Hadamard 逐元素乘", snippet: "\\odot $0", preview: "⊙" },
  { command: "\\otimes", label: "张量积/四元数积", snippet: "\\otimes $0", preview: "⊗" },
  { command: "\\oplus", label: "直和", snippet: "\\oplus $0", preview: "⊕" },
  { command: "\\top", label: "转置", snippet: "^\\top$0", preview: "ᵀ" },
  { command: "\\approx", label: "约等于", snippet: "\\approx $0", preview: "≈" },
  { command: "\\equiv", label: "恒等于", snippet: "\\equiv $0", preview: "≡" },
  { command: "\\propto", label: "正比于", snippet: "\\propto $0", preview: "∝" },
  { command: "\\sim", label: "服从分布", snippet: "\\sim $0", preview: "∼" },
  { command: "\\le", label: "小于等于", snippet: "\\le $0", preview: "≤" },
  { command: "\\ge", label: "大于等于", snippet: "\\ge $0", preview: "≥" },
  { command: "\\neq", label: "不等于", snippet: "\\neq $0", preview: "≠" },
  { command: "\\in", label: "属于", snippet: "\\in $0", preview: "∈" },
  { command: "\\subset", label: "真子集", snippet: "\\subset $0", preview: "⊂" },
  { command: "\\subseteq", label: "子集", snippet: "\\subseteq $0", preview: "⊆" },
  { command: "\\cup", label: "并集", snippet: "\\cup $0", preview: "∪" },
  { command: "\\cap", label: "交集", snippet: "\\cap $0", preview: "∩" },
  { command: "\\emptyset", label: "空集", snippet: "\\emptyset$0", preview: "∅" },
  { command: "\\mid", label: "条件竖线", snippet: "\\mid $0", preview: "|" },
  { command: "\\perp", label: "正交", snippet: "\\perp $0", preview: "⊥" },
  { command: "\\parallel", label: "平行", snippet: "\\parallel $0", preview: "∥" },
  { command: "\\forall", label: "任意", snippet: "\\forall $0", preview: "∀" },
  { command: "\\exists", label: "存在", snippet: "\\exists $0", preview: "∃" },
  { command: "\\rightarrow", label: "右箭头", snippet: "\\rightarrow $0", preview: "→" },
  { command: "\\Rightarrow", label: "推导箭头", snippet: "\\Rightarrow $0", preview: "⇒" },
  { command: "\\mapsto", label: "映射箭头", snippet: "\\mapsto $0", preview: "↦" },
  { command: "\\dot", label: "一阶时间导 (速度)", snippet: "\\dot{$0}", preview: "q̇" },
  { command: "\\ddot", label: "二阶时间导 (加速度)", snippet: "\\ddot{$0}", preview: "q̈" },
  { command: "\\hat", label: "上尖帽", snippet: "\\hat{$0}", preview: "x̂" },
  { command: "\\tilde", label: "波浪帽", snippet: "\\tilde{$0}", preview: "x̃" },
  { command: "\\bar", label: "均值横线", snippet: "\\bar{$0}", preview: "x̄" },
  { command: "\\overline", label: "长上划线", snippet: "\\overline{$0}", preview: "x̅" },
  { command: "\\underbrace", label: "下花括号标注", snippet: "\\underbrace{$0}_{}", preview: "⏟" },
  { command: "\\vec", label: "向量箭头", snippet: "\\vec{$0}", preview: "x⃗" },
  { command: "\\pmatrix", label: "圆括号矩阵", snippet: "\\begin{pmatrix}\n  $0 &  \\\\\n   & \n\\end{pmatrix}", preview: "(M)" },
  { command: "\\bmatrix", label: "方括号矩阵", snippet: "\\begin{bmatrix}\n  $0 &  \\\\\n   & \n\\end{bmatrix}", preview: "[M]" },
  { command: "\\cases", label: "分段函数", snippet: "\\begin{cases}\n  $0 & \\\\\n   & \n\\end{cases}", preview: "{cases" },
  { command: "\\aligned", label: "多行对齐公式", snippet: "\\begin{aligned}\n  $0 &=  \\\\\n   &= \n\\end{aligned}", preview: "aligned" },
];

export interface ActiveLatexTrigger {
  start: number;
  end: number;
  query: string;
  items: LatexCompletionItem[];
}

function countPrecedingBackslashes(text: string, index: number): number {
  let count = 0;
  for (let i = index - 1; i >= 0 && text[i] === "\\"; i -= 1) {
    count += 1;
  }
  return count;
}

/**
 * Inspect text up to `cursorPos` for an active unescaped `\<letters>` command token and
 * return ranked completion candidates (Safari 14 safe: no RegExp lookbehind).
 */
export function findLatexCompletions(
  text: string,
  cursorPos: number,
  limit = 7,
): ActiveLatexTrigger | null {
  if (!Number.isFinite(cursorPos) || limit <= 0) return null;
  const pos = Math.max(0, Math.min(text.length, Math.trunc(cursorPos)));
  const before = text.slice(0, pos);
  const match = /(\\[a-zA-Z]*)$/.exec(before);
  if (!match) return null;
  const token = match[1];
  const start = pos - token.length;
  // Ignore escaped backslashes such as LaTeX row breaks `\\` (`\\`, `\\\\`, etc.).
  if (countPrecedingBackslashes(before, start) % 2 === 1) return null;

  const lower = token.toLowerCase();
  const needle = lower.slice(1);
  const caseExactPrefixes: LatexCompletionItem[] = [];
  const caseFoldPrefixes: LatexCompletionItem[] = [];
  const containsMatches: LatexCompletionItem[] = [];

  for (const item of LATEX_COMPLETIONS) {
    const cmdLower = item.command.toLowerCase();
    if (item.command.startsWith(token)) {
      caseExactPrefixes.push(item);
    } else if (cmdLower.startsWith(lower)) {
      caseFoldPrefixes.push(item);
    } else if (
      needle.length > 0 &&
      (cmdLower.includes(needle) || item.label.toLowerCase().includes(needle))
    ) {
      containsMatches.push(item);
    }
  }

  const allPrefixes = [...caseExactPrefixes, ...caseFoldPrefixes];
  const items = [...allPrefixes, ...containsMatches].slice(0, limit);
  if (items.length === 0) return null;

  // Once the user has finished typing a complete literal symbol with no brace/template expansion
  // (e.g. `\beta`, `\epsilon`, `\Delta`) and no longer command shares that prefix, auto-hide the
  // popup so Enter/Escape behave naturally instead of trapping the cursor on substring matches.
  const exactLiteral = caseExactPrefixes.find(
    (item) => item.command === token && item.snippet.replace("$0", "").trim() === item.command,
  );
  if (
    exactLiteral &&
    !allPrefixes.some(
      (other) =>
        other.command.length > exactLiteral.command.length &&
        other.command.toLowerCase().startsWith(lower),
    )
  ) {
    return null;
  }

  return { start, end: pos, query: token, items };
}

/**
 * Replace `[trigger.start, trigger.end)` with `item.snippet` and return the
 * updated string + exact new caret index (placed at `$0`).
 */
export function applyLatexCompletion(
  text: string,
  trigger: Pick<ActiveLatexTrigger, "start" | "end">,
  item: LatexCompletionItem,
): { text: string; cursor: number } {
  const safeStart = Math.max(0, Math.min(text.length, trigger.start));
  const safeEnd = Math.max(safeStart, Math.min(text.length, trigger.end));
  const markerIdx = item.snippet.indexOf("$0");
  const inserted =
    markerIdx === -1
      ? item.snippet
      : `${item.snippet.slice(0, markerIdx)}${item.snippet.slice(markerIdx + 2)}`;
  const nextText = `${text.slice(0, safeStart)}${inserted}${text.slice(safeEnd)}`;
  const cursor = safeStart + (markerIdx === -1 ? inserted.length : markerIdx);
  return { text: nextText, cursor };
}

/**
 * When the user inserts a single unescaped `{`, append the matching `}` right
 * after the caret without interfering with native keydown/IME insertion.
 */
export function autoCloseMathBrace(
  prev: string,
  next: string,
  caret: number,
): { value: string; caret: number } | null {
  if (next.length !== prev.length + 1) return null;
  if (caret <= 0 || caret > next.length || next[caret - 1] !== "{") return null;
  if (next[caret] === "}") return null;
  if (`${next.slice(0, caret - 1)}${next.slice(caret)}` !== prev) return null;
  if (countPrecedingBackslashes(next, caret - 1) % 2 === 1) return null;
  return {
    value: `${next.slice(0, caret)}}${next.slice(caret)}`,
    caret,
  };
}
