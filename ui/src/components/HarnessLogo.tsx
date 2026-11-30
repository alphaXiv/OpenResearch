// Brand mark for a harness/provider, rendered inline because the UI is
// rust-embedded and CSP-locked.

import type { ReactNode } from "react";
import type { HarnessId, HarnessModel } from "../api";
import { Box, Plug } from "lucide-react";
import ai2 from "../assets/harnesses/ai2.svg";
import ai21 from "../assets/harnesses/ai21.svg";
import aionlabs from "../assets/harnesses/aionlabs.svg";
import alephalpha from "../assets/harnesses/alephalpha.svg";
import amazon from "../assets/harnesses/amazon.png";
import anthropic from "../assets/harnesses/anthropic.svg";
import arcee from "../assets/harnesses/arcee.svg";
import baichuan from "../assets/harnesses/baichuan.svg";
import baidu from "../assets/harnesses/baidu.svg";
import baseten from "../assets/harnesses/baseten.svg";
import bedrock from "../assets/harnesses/bedrock.svg";
import bytedance from "../assets/harnesses/bytedance.svg";
import cerebras from "../assets/harnesses/cerebras.svg";
import cohere from "../assets/harnesses/cohere.svg";
import dbrx from "../assets/harnesses/dbrx.svg";
import deepcogito from "../assets/harnesses/deepcogito.svg";
import deepinfra from "../assets/harnesses/deepinfra.svg";
import deepseek from "../assets/harnesses/deepseek.svg";
import devin from "../assets/harnesses/devin.svg";
import dotsstudio from "../assets/harnesses/dotsstudio.svg";
import doubao from "../assets/harnesses/doubao.svg";
import emojiBread from "../assets/harnesses/emoji-bread.svg";
import emojiCat from "../assets/harnesses/emoji-cat.svg";
import emojiChick from "../assets/harnesses/emoji-chick.svg";
import emojiCucumber from "../assets/harnesses/emoji-cucumber.svg";
import emojiHeart from "../assets/harnesses/emoji-heart.svg";
import emojiIce from "../assets/harnesses/emoji-ice.svg";
import emojiLaptop from "../assets/harnesses/emoji-laptop.svg";
import emojiPlanet from "../assets/harnesses/emoji-planet.svg";
import emojiRabbit from "../assets/harnesses/emoji-rabbit.svg";
import essentialai from "../assets/harnesses/essentialai.svg";
import fireworks from "../assets/harnesses/fireworks.svg";
import fx from "../assets/harnesses/fx.svg";
import gemini from "../assets/harnesses/gemini.svg";
import githubCopilot from "../assets/harnesses/github-copilot.svg";
import google from "../assets/harnesses/google.svg";
import grok from "../assets/harnesses/grok-build.svg";
import groq from "../assets/harnesses/groq.svg";
import huggingface from "../assets/harnesses/huggingface.svg";
import hunyuan from "../assets/harnesses/hunyuan.svg";
import ibm from "../assets/harnesses/ibm.svg";
import inception from "../assets/harnesses/inception.svg";
import inclusionai from "../assets/harnesses/inclusionai.png";
import inference from "../assets/harnesses/inference.svg";
import inflection from "../assets/harnesses/inflection.svg";
import internlm from "../assets/harnesses/internlm.svg";
import kwaipilot from "../assets/harnesses/kwaipilot.svg";
import ling from "../assets/harnesses/ling.svg";
import liquid from "../assets/harnesses/liquid.svg";
import longcat from "../assets/harnesses/longcat.svg";
import meituan from "../assets/harnesses/meituan.png";
import meta from "../assets/harnesses/meta.svg";
import microsoft from "../assets/harnesses/microsoft.svg";
import minimax from "../assets/harnesses/minimax.svg";
import mistral from "../assets/harnesses/mistral.svg";
import moondream from "../assets/harnesses/moondream.png";
import moonshot from "../assets/harnesses/moonshot.svg";
import morph from "../assets/harnesses/morph.svg";
import nousresearch from "../assets/harnesses/nousresearch.svg";
import nova from "../assets/harnesses/nova.svg";
import nvidia from "../assets/harnesses/nvidia.svg";
import ollama from "../assets/harnesses/ollama.svg";
import openrouter from "../assets/harnesses/openrouter.svg";
import oxalpha from "../assets/harnesses/oxalpha.svg";
import perceptron from "../assets/harnesses/perceptron.svg";
import perplexity from "../assets/harnesses/perplexity.svg";
import pi from "../assets/harnesses/pi-acp.svg";
import poolside from "../assets/harnesses/poolside.svg";
import qwen from "../assets/harnesses/qwen.svg";
import recursive from "../assets/harnesses/recursive.png";
import reflection from "../assets/harnesses/reflection.svg";
import reka from "../assets/harnesses/reka.svg";
import relace from "../assets/harnesses/relace.svg";
import sakana from "../assets/harnesses/sakana.svg";
import sensenova from "../assets/harnesses/sensenova.svg";
import sensetime from "../assets/harnesses/sensetime.png";
import skywork from "../assets/harnesses/skywork.svg";
import stepfun from "../assets/harnesses/stepfun.svg";
import tencent from "../assets/harnesses/tencent.svg";
import thinkingmachines from "../assets/harnesses/thinkingmachines.svg";
import tii from "../assets/harnesses/tii.svg";
import together from "../assets/harnesses/together.svg";
import upstage from "../assets/harnesses/upstage.svg";
import vercel from "../assets/harnesses/vercel.svg";
import wenxin from "../assets/harnesses/wenxin.svg";
import writer from "../assets/harnesses/writer.png";
import xai from "../assets/harnesses/xai.svg";
import xiaomi from "../assets/harnesses/xiaomi.svg";
import yi from "../assets/harnesses/yi.svg";
import zai from "../assets/harnesses/zai.svg";
import zcode from "../assets/harnesses/zcode.png";

/** Vendor marks, and emoji standing in for models no lab owns; monochrome ones take the text colour, so they hold up in either theme. */
const BRANDS = {
  ai2: { image: ai2, colour: true, name: "Ai2" },
  ai21: { image: ai21, colour: false, name: "AI21 Labs" },
  aionlabs: { image: aionlabs, colour: true, name: "Aion Labs" },
  alephalpha: { image: alephalpha, colour: false, name: "Aleph Alpha" },
  amazon: { image: amazon, colour: true, name: "Amazon" },
  anthropic: { image: anthropic, colour: false, name: "Anthropic" },
  arcee: { image: arcee, colour: true, name: "Arcee AI" },
  baichuan: { image: baichuan, colour: true, name: "Baichuan" },
  baidu: { image: baidu, colour: true, name: "Baidu" },
  baseten: { image: baseten, colour: false, name: "Baseten" },
  bedrock: { image: bedrock, colour: false, name: "Amazon Bedrock" },
  bread: { image: emojiBread, colour: true },
  bytedance: { image: bytedance, colour: true, name: "ByteDance" },
  cat: { image: emojiCat, colour: true },
  cerebras: { image: cerebras, colour: false, name: "Cerebras" },
  chick: { image: emojiChick, colour: true },
  cohere: { image: cohere, colour: true, name: "Cohere" },
  cucumber: { image: emojiCucumber, colour: true },
  dbrx: { image: dbrx, colour: true, name: "Databricks" },
  deepcogito: { image: deepcogito, colour: true, name: "Deep Cogito" },
  deepinfra: { image: deepinfra, colour: false, name: "DeepInfra" },
  deepseek: { image: deepseek, colour: true, name: "DeepSeek" },
  devin: { image: devin, colour: false, name: "Devin" },
  dotsstudio: { image: dotsstudio, colour: false, name: "Dots Studio" },
  doubao: { image: doubao, colour: true, name: "Doubao" },
  essentialai: { image: essentialai, colour: false, name: "Essential AI" },
  fireworks: { image: fireworks, colour: false, name: "Fireworks AI" },
  fx: { image: fx, colour: false, name: "fx" },
  gemini: { image: gemini, colour: true, name: "Gemini" },
  "github-copilot": { image: githubCopilot, colour: false, name: "GitHub Copilot" },
  google: { image: google, colour: true, name: "Google" },
  grok: { image: grok, colour: false, name: "Grok" },
  groq: { image: groq, colour: false, name: "Groq" },
  heart: { image: emojiHeart, colour: true },
  huggingface: { image: huggingface, colour: true, name: "Hugging Face" },
  hunyuan: { image: hunyuan, colour: true, name: "Hunyuan" },
  ibm: { image: ibm, colour: false, name: "IBM" },
  ice: { image: emojiIce, colour: true },
  inception: { image: inception, colour: false, name: "Inception" },
  inclusionai: { image: inclusionai, colour: true, name: "inclusionAI" },
  inference: { image: inference, colour: false, name: "Inference.net" },
  inflection: { image: inflection, colour: false, name: "Inflection AI" },
  internlm: { image: internlm, colour: false, name: "InternLM" },
  kwaipilot: { image: kwaipilot, colour: false, name: "Kwaipilot" },
  laptop: { image: emojiLaptop, colour: true },
  ling: { image: ling, colour: true, name: "Ling" },
  liquid: { image: liquid, colour: false, name: "Liquid AI" },
  longcat: { image: longcat, colour: true, name: "LongCat" },
  meituan: { image: meituan, colour: true, name: "Meituan" },
  meta: { image: meta, colour: true, name: "Meta" },
  microsoft: { image: microsoft, colour: true, name: "Microsoft" },
  minimax: { image: minimax, colour: true, name: "MiniMax" },
  mistral: { image: mistral, colour: true, name: "Mistral" },
  moondream: { image: moondream, colour: true, name: "Moondream" },
  moonshot: { image: moonshot, colour: false, name: "Moonshot AI" },
  morph: { image: morph, colour: true, name: "Morph" },
  nousresearch: { image: nousresearch, colour: false, name: "Nous Research" },
  nova: { image: nova, colour: true, name: "Amazon Nova" },
  nvidia: { image: nvidia, colour: true, name: "NVIDIA" },
  ollama: { image: ollama, colour: false, name: "Ollama" },
  openrouter: { image: openrouter, colour: false, name: "OpenRouter" },
  oxalpha: { image: oxalpha, colour: false },
  perceptron: { image: perceptron, colour: false, name: "Perceptron" },
  perplexity: { image: perplexity, colour: true, name: "Perplexity" },
  pi: { image: pi, colour: false, name: "Pi" },
  planet: { image: emojiPlanet, colour: true },
  poolside: { image: poolside, colour: true, name: "Poolside" },
  qwen: { image: qwen, colour: true, name: "Qwen" },
  rabbit: { image: emojiRabbit, colour: true },
  recursive: { image: recursive, colour: false, name: "Recursive" },
  reflection: { image: reflection, colour: false, name: "Reflection AI" },
  reka: { image: reka, colour: false, name: "Reka" },
  relace: { image: relace, colour: false, name: "Relace" },
  sakana: { image: sakana, colour: true, name: "Sakana AI" },
  sensenova: { image: sensenova, colour: true, name: "SenseNova" },
  sensetime: { image: sensetime, colour: true, name: "SenseTime" },
  skywork: { image: skywork, colour: true, name: "Skywork" },
  stepfun: { image: stepfun, colour: true, name: "StepFun" },
  tencent: { image: tencent, colour: true, name: "Tencent" },
  thinkingmachines: { image: thinkingmachines, colour: false, name: "Thinking Machines" },
  tii: { image: tii, colour: false, name: "TII" },
  together: { image: together, colour: true, name: "Together AI" },
  upstage: { image: upstage, colour: false, name: "Upstage" },
  vercel: { image: vercel, colour: false, name: "Vercel" },
  wenxin: { image: wenxin, colour: true, name: "ERNIE" },
  writer: { image: writer, colour: false, name: "Writer" },
  xai: { image: xai, colour: false, name: "xAI" },
  xiaomi: { image: xiaomi, colour: true, name: "Xiaomi" },
  yi: { image: yi, colour: false, name: "01.AI" },
  zai: { image: zai, colour: false, name: "Z.ai" },
  zcode: { image: zcode, colour: true, name: "ZCode" },
} satisfies Record<string, { image: string; colour: boolean; name?: string }>;
export type Brand = keyof typeof BRANDS | "kimi" | "oh-my-pi";
const isBrandKey = (slug: string): slug is keyof typeof BRANDS => Object.hasOwn(BRANDS, slug);

/** Every vendor mark with a name, for the logo picker; stealth models' emoji have none. */
export const NAMED_BRANDS: { brand: Brand; name: string }[] = [
  ...Object.entries(BRANDS).flatMap(([brand, entry]) => isBrandKey(brand) && "name" in entry ? [{ brand, name: entry.name }] : []),
  { brand: "kimi", name: "Kimi" },
  { brand: "oh-my-pi", name: "oh-my-pi" },
];

/** Agents' own marks, pinned by these names; every other logo goes by its brand's. */
const AGENT_LOGOS: { slug: string; name: string; harness: HarnessId }[] = [
  { slug: "claude", name: "Claude", harness: "claude-code" },
  { slug: "openai", name: "OpenAI", harness: "codex" },
  { slug: "opencode", name: "OpenCode", harness: "opencode" },
  { slug: "cursor", name: "Cursor", harness: "cursor" },
  { slug: "antigravity", name: "Antigravity", harness: "antigravity" },
];

/** Every logo a row can pin, by name. */
export const LOGOS: { slug: string; name: string }[] = [
  ...AGENT_LOGOS.map(({ slug, name }) => ({ slug, name })),
  ...NAMED_BRANDS.map(({ brand, name }) => ({ slug: brand, name })),
].sort((a, b) => a.name.localeCompare(b.name));

/** A logo's slug or name with case, spaces and punctuation gone, as `thinking-machines` and `Thinking Machines` both read. */
export const squashName = (text: string) => text.toLowerCase().replace(/[^a-z0-9]/g, "");

/** The mark a pinned logo draws, by its slug or name, or nothing for one no logo has. */
export function logoMark(pin: string | undefined): ((size: number) => ReactNode) | undefined {
  if (!pin) return undefined;
  const slug = (LOGOS.find((logo) => logo.slug === pin) ?? LOGOS.find((logo) => squashName(logo.slug) === squashName(pin) || squashName(logo.name) === squashName(pin)))?.slug;
  const agent = AGENT_LOGOS.find((entry) => entry.slug === slug);
  if (agent) return (size) => <HarnessLogo harness={agent.harness} size={size} />;
  if (slug && (isBrandKey(slug) || slug === "kimi" || slug === "oh-my-pi")) return (size) => <BrandMark brand={slug} size={size} />;
  return undefined;
}

const ACP_LOGOS: Record<string, Brand> = { dsh: "deepseek", kimi: "kimi", mcode: "minimax", "zcode-acp-server": "zcode", "pi-acp": "pi", devin: "devin", grok: "grok", omp: "oh-my-pi", fx: "fx" };
const ACP_PRESET_LOGOS: Record<string, Brand> = {
  "acp:dee4a440-fd64-4217-a4a7-1d4c148c0dd1": "deepseek",
  "acp:a8b48911-e95c-42cb-bc35-bab3aa83e5e2": "kimi",
  "acp:1dba9897-707b-4cd8-b595-c8c26115f563": "minimax",
  "acp:2f1639e0-3f0f-4594-bb5b-a4078c36d5a4": "zcode",
  "acp:467b1900-c3c3-47c1-8b87-09389e1c44b5": "pi",
  "acp:565e351e-62c7-488f-a58a-914d30cc5776": "devin",
  "acp:ac7f713b-b520-40d2-9b56-75deca1574c7": "grok",
  "acp:3d392186-692e-4b90-93b4-bb398f40007a": "oh-my-pi",
  "acp:c33b22bc-6d2e-44c6-a5d6-117dd6722f7f": "fx",
};

export function HarnessLogo({ harness, logo, size = 16 }: { harness: HarnessId; logo?: string; size?: number }) {
  const brand = (logo && ACP_LOGOS[logo]) || ACP_PRESET_LOGOS[harness];
  if (brand) return <BrandMark brand={brand} size={size} />;
  if (harness.startsWith("acp:")) return <Plug size={size} className="block shrink-0" aria-hidden="true" />;
  const cls = "block shrink-0";
  if (harness === "claude-code") {
    return (
      <svg className={cls} width={size} height={size} viewBox="0 0 24 24" fill="#d97757" aria-hidden="true">
        <path d="m4.7144 15.9555 4.7174-2.6471.079-.2307-.079-.1275h-.2307l-.7893-.0486-2.6956-.0729-2.3375-.0971-2.2646-.1214-.5707-.1215-.5343-.7042.0546-.3522.4797-.3218.686.0608 1.5179.1032 2.2767.1578 1.6514.0972 2.4468.255h.3886l.0546-.1579-.1336-.0971-.1032-.0972L6.973 9.8356l-2.55-1.6879-1.3356-.9714-.7225-.4918-.3643-.4614-.1578-1.0078.6557-.7225.8803.0607.2246.0607.8925.686 1.9064 1.4754 2.4893 1.8336.3643.3035.1457-.1032.0182-.0728-.164-.2733-1.3539-2.4467-1.445-2.4893-.6435-1.032-.17-.6194c-.0607-.255-.1032-.4674-.1032-.7285L6.287.1335 6.6997 0l.9957.1336.419.3642.6192 1.4147 1.0018 2.2282 1.5543 3.0296.4553.8985.2429.8318.091.255h.1579v-.1457l.1275-1.706.2368-2.0947.2307-2.6957.0789-.7589.3764-.9107.7468-.4918.5828.2793.4797.686-.0668.4433-.2853 1.8517-.5586 2.9021-.3643 1.9429h.2125l.2429-.2429.9835-1.3053 1.6514-2.0643.7286-.8196.85-.9046.5464-.4311h1.0321l.759 1.1293-.34 1.1657-1.0625 1.3478-.8804 1.1414-1.2628 1.7-.7893 1.36.0729.1093.1882-.0183 2.8535-.607 1.5421-.2794 1.8396-.3157.8318.3886.091.3946-.3278.8075-1.967.4857-2.3072.4614-3.4364.8136-.0425.0304.0486.0607 1.5482.1457.6618.0364h1.621l3.0175.2247.7892.522.4736.6376-.079.4857-1.2142.6193-1.6393-.3886-3.825-.9107-1.3113-.3279h-.1822v.1093l1.0929 1.0686 2.0035 1.8092 2.5075 2.3314.1275.5768-.3218.4554-.34-.0486-2.2039-1.6575-.85-.7468-1.9246-1.621h-.1275v.17l.4432.6496 2.3436 3.5214.1214 1.0807-.17.3521-.6071.2125-.6679-.1214-1.3721-1.9246L14.38 17.959l-1.1414-1.9428-.1397.079-.674 7.2552-.3156.3703-.7286.2793-.6071-.4614-.3218-.7468.3218-1.4753.3886-1.9246.3157-1.53.2853-1.9004.17-.6314-.0121-.0425-.1397.0182-1.4328 1.9672-2.1796 2.9446-1.7243 1.8456-.4128.164-.7164-.3704.0667-.6618.4008-.5889 2.386-3.0357 1.4389-1.882.929-1.0868-.0062-.1579h-.0546l-6.3385 4.1164-1.1293.1457-.4857-.4554.0608-.7467.2307-.2429 1.9064-1.3114Z" />
      </svg>
    );
  }
  if (harness === "opencode") {
    return (
      <svg className={cls} width={size} height={size} viewBox="0 0 24 24" fill="currentColor" aria-hidden="true">
        <path d="M22 24H2V0h20zM17 4.8H7v14.4h10z" />
        <path d="M17 9.6H7v9.6h10z" fillOpacity={0.3} />
      </svg>
    );
  }
  if (harness === "cursor") {
    // Official 2.5D cube + inset cursor (Cursor brand kit). The 2D silhouette
    // collapses to a diamond at the 14px picker size.
    return (
      <svg className={cls} width={size} height={size} viewBox="388 395 191 191" fill="none" aria-hidden="true">
        <path
          fill="#72716D"
          d="M483.395 490.5L566 538.297C565.493 539.178 564.757 539.93 563.845 540.456L486.636 585.13C484.632 586.29 482.159 586.29 480.154 585.13L402.945 540.456C402.034 539.93 401.297 539.178 400.79 538.297L483.395 490.5Z"
        />
        <path
          fill="#55544F"
          d="M483.395 395V490.5L400.79 538.297C400.282 537.416 400 536.398 400 535.346V445.654C400 443.545 401.122 441.6 402.945 440.544L480.15 395.87C481.154 395.29 482.273 395 483.391 395H483.395Z"
        />
        <path
          fill="#43413C"
          d="M565.996 442.703C565.489 441.822 564.752 441.07 563.841 440.544L486.632 395.87C485.632 395.29 484.513 395 483.395 395V490.5L566 538.297C566.507 537.416 566.789 536.398 566.789 535.346V445.654C566.789 444.598 566.511 443.588 566 442.703H565.996Z"
        />
        <path
          fill="#D6D5D2"
          d="M560.218 446.049C560.686 446.858 560.751 447.896 560.218 448.82L485.235 578.974C484.732 579.855 483.392 579.493 483.392 578.479V492.713C483.392 492.029 483.209 491.37 482.877 490.794L560.215 446.045H560.218V446.049Z"
        />
        <path
          fill="#FFFFFF"
          d="M560.218 446.049L482.88 490.797C482.552 490.224 482.073 489.737 481.48 489.394L407.369 446.511C406.49 446.006 406.851 444.663 407.862 444.663H557.824C558.889 444.663 559.754 445.239 560.218 446.049Z"
        />
      </svg>
    );
  }
  if (harness === "antigravity") {
    // Official Google Antigravity levitation arch (Google brand assets).
    return (
      <svg className={cls} width={size} height={size} viewBox="13 18 85 80" fill="#3186FF" aria-hidden="true">
        <path d="M89.6992 93.695C94.3659 97.195 101.366 94.8617 94.9492 88.445C75.6992 69.7783 79.7825 18.445 55.8659 18.445C31.9492 18.445 36.0325 69.7783 16.7825 88.445C9.78251 95.445 17.3658 97.195 22.0325 93.695C40.1159 81.445 38.9492 59.8617 55.8659 59.8617C72.7825 59.8617 71.6159 81.445 89.6992 93.695Z" />
      </svg>
    );
  }
  return (
    <svg className={cls} width={size} height={size} viewBox="146 227 268 265" fill="currentColor" aria-hidden="true">
      <path d="M249.176 323.434V298.276C249.176 296.158 249.971 294.569 251.825 293.509L302.406 264.381C309.29 260.409 317.5 258.555 325.973 258.555C357.75 258.555 377.877 283.185 377.877 309.399C377.877 311.253 377.877 313.371 377.611 315.49L325.178 284.771C322.001 282.919 318.822 282.919 315.645 284.771L249.176 323.434ZM367.283 421.415V361.301C367.283 357.592 365.694 354.945 362.516 353.092L296.048 314.43L317.763 301.982C319.617 300.925 321.206 300.925 323.058 301.982L373.639 331.112C388.205 339.586 398.003 357.592 398.003 375.069C398.003 395.195 386.087 413.733 367.283 421.412V421.415ZM233.553 368.452L211.838 355.742C209.986 354.684 209.19 353.095 209.19 350.975V292.718C209.19 264.383 230.905 242.932 260.301 242.932C271.423 242.932 281.748 246.641 290.49 253.26L238.321 283.449C235.146 285.303 233.555 287.951 233.555 291.659V368.455L233.553 368.452ZM280.292 395.462L249.176 377.985V340.913L280.292 323.436L311.407 340.913V377.985L280.292 395.462ZM300.286 475.968C289.163 475.968 278.837 472.259 270.097 465.64L322.264 435.449C325.441 433.597 327.03 430.949 327.03 427.239V350.445L349.011 363.155C350.865 364.213 351.66 365.802 351.66 367.922V426.179C351.66 454.514 329.679 475.965 300.286 475.965V475.968ZM237.525 416.915L186.944 387.785C172.378 379.31 162.582 361.305 162.582 343.827C162.582 323.436 174.763 305.164 193.563 297.485V357.861C193.563 361.571 195.154 364.217 198.33 366.071L264.535 404.467L242.82 416.915C240.967 417.972 239.377 417.972 237.525 416.915ZM234.614 460.343C204.689 460.343 182.71 437.833 182.71 410.028C182.71 407.91 182.976 405.792 183.238 403.672L235.405 433.863C238.582 435.715 241.763 435.715 244.938 433.863L311.407 395.466V420.622C311.407 422.742 310.612 424.331 308.758 425.389L258.179 454.519C251.293 458.491 243.083 460.343 234.611 460.343H234.614ZM300.286 491.854C332.329 491.854 359.073 469.082 365.167 438.892C394.825 431.211 413.892 403.406 413.892 375.073C413.892 356.535 405.948 338.529 391.648 325.552C392.972 319.991 393.766 314.43 393.766 308.87C393.766 271.003 363.048 242.666 327.562 242.666C320.413 242.666 313.528 243.723 306.644 246.109C294.725 234.457 278.307 227.042 260.301 227.042C228.258 227.042 201.513 249.815 195.42 280.004C165.761 287.685 146.694 315.49 146.694 343.824C146.694 362.362 154.638 380.368 168.938 393.344C167.613 398.906 166.819 404.467 166.819 410.027C166.819 447.894 197.538 476.231 233.024 476.231C240.172 476.231 247.058 475.173 253.943 472.788C265.859 484.441 282.278 491.854 300.286 491.854Z" />
    </svg>
  );
}

/**
 * Model families by the lab that makes them, in the order the model picker lists labs, with the name the lab goes by
 * for its section and its own logo where its models wear another mark. A model nothing here names lists under Other
 * models.
 */
const MODEL_LABS: [pattern: RegExp, lab: Brand | "claude" | "openai" | "cursor", name: string, logo?: Brand][] = [
  [/claude|opus|sonnet|haiku|mythos|fable/, "claude", "Anthropic", "anthropic"],
  [/chatgpt|\bgpt|\bo\d\b|codex|dall-?e/, "openai", "OpenAI"],
  [/gemini|gemma|imagen|\bveo\b|lyria|nano-?banana/, "gemini", "Google", "google"],
  [/grok|\bxai\b/, "grok", "xAI", "xai"],
  [/deepseek/, "deepseek", "DeepSeek"],
  [/kimi|moonshot/, "kimi", "Moonshot AI", "moonshot"],
  [/glm|zai|z-ai|zhipu/, "zai", "Z.ai"],
  [/qwen|qwq/, "qwen", "Qwen"],
  [/minimax/, "minimax", "MiniMax"],
  [/mimo|xiaomi/, "xiaomi", "Xiaomi"],
  [/composer/, "cursor", "Cursor"],
  [/hunyuan|\bhy[\d-]/, "hunyuan", "Tencent", "tencent"],
  [/longcat|meituan/, "longcat", "Meituan", "meituan"],
  [/stepfun|\bstep[- ]\d/, "stepfun", "StepFun"],
  [/nemotron|nvidia/, "nvidia", "NVIDIA"],
  [/\bmuse\b|llama|\bmeta\b/, "meta", "Meta"],
  [/mistral|mixtral|codestral|devstral|magistral|ministral|pixtral|voxtral|leanstral/, "mistral", "Mistral AI"],
  [/cohere|\bcommand[- ]?[ar](\b|\d)|\baya\b|\bnorth\b/, "cohere", "Cohere"],
  [/\bnova\b/, "nova", "Amazon", "amazon"],
  [/doubao|bytedance|\bseed\b/, "bytedance", "ByteDance Seed"],
  [/ernie|wenxin/, "wenxin", "Baidu", "baidu"],
  [/inclusionai|\b(ling|ring)\b/, "ling", "inclusionAI", "inclusionai"],
  [/\bphi\b|\bphi-?\d|\bmai\b|wizardlm/, "microsoft", "Microsoft"],
  [/granite|\bibm\b/, "ibm", "IBM"],
  [/jamba|ai21/, "ai21", "AI21 Labs"],
  [/sonar|perplexity/, "perplexity", "Perplexity"],
  [/\blfm|liquid/, "liquid", "Liquid AI"],
  [/mercury|inception/, "inception", "Inception"],
  [/\breka\b/, "reka", "Reka"],
  [/reflection|\bbeam\b/, "reflection", "Reflection AI"],
  [/poolside|laguna/, "poolside", "Poolside"],
  [/arcee|\btrinity\b|\bafm\b/, "arcee", "Arcee AI"],
  [/sakana|\bfugu\b|namazu/, "sakana", "Sakana AI"],
  [/upstage|\bsolar\b/, "upstage", "Upstage"],
  [/\baion/, "aionlabs", "Aion Labs"],
  [/\bnous\b|nousresearch|hermes/, "nousresearch", "Nous Research"],
  [/kwaipilot|\bkat-(coder|dev)/, "kwaipilot", "Kwaipilot"],
  [/internlm|intern-?s1|internvl/, "internlm", "InternLM"],
  [/olmo|\btulu|molmo|allenai|\bai2\b/, "ai2", "Ai2"],
  [/cogito/, "deepcogito", "Deep Cogito"],
  [/baichuan/, "baichuan", "Baichuan"],
  [/falcon|\btii\b/, "tii", "TII"],
  [/\byi[- ]|01-ai|01\.ai/, "yi", "01.AI"],
  [/skywork/, "skywork", "Skywork"],
  [/sensenova|sensechat/, "sensenova", "SenseTime", "sensetime"],
  [/perceptron/, "perceptron", "Perceptron"],
  [/essential|\brnj\b/, "essentialai", "Essential AI"],
  [/\binflection\b/, "inflection", "Inflection AI"],
  [/dbrx|databricks/, "dbrx", "Databricks"],
  [/aleph|pharia|luminous/, "alephalpha", "Aleph Alpha"],
  [/inkling|thinking-?machines/, "thinkingmachines", "Thinking Machines"],
  [/writer|palmyra/, "writer", "Writer"],
  [/moondream/, "moondream", "Moondream"],
  [/\bdots[.-]|dots-studio/, "dotsstudio", "Dots Studio"],
  [/schematron|inference-net/, "inference", "Inference.net"],
  [/\bember-?\d/, "fireworks", "Fireworks AI"],
  [/\bmorph\b/, "morph", "Morph"],
  [/relace/, "relace", "Relace"],
  [/recursive|\bflint\b/, "recursive", "Recursive"],
  [/\bopenrouter\b/, "openrouter", "OpenRouter"],
];

export type Lab = (typeof MODEL_LABS)[number][1];

export const LABS = MODEL_LABS.map(([, lab, name]) => ({ lab, name }));

/**
 * The lab behind a model; one its lab's own agent lists under a name no pattern knows is still that lab's. An id's
 * first segment is OpenCode's provider, which hosts other labs' models, so only the rest decides.
 */
export function modelLab(model: Pick<HarnessModel, "id" | "displayName">, harness?: HarnessId): Lab | undefined {
  const name = modelName(model);
  return MODEL_LABS.find(([pattern]) => pattern.test(name))?.[1] ?? (harness ? agentLab(harness) : undefined);
}

/** The lab a provider's or brand's name points at, read as a model's name would be. */
export function labNamed(text: string): Lab | undefined {
  const name = text.toLowerCase();
  return MODEL_LABS.find(([pattern]) => pattern.test(name))?.[1];
}

function modelName(model: Pick<HarnessModel, "id" | "displayName">) {
  return `${model.id.split("/").slice(1).join(" ") || model.id} ${model.displayName ?? ""}`.toLowerCase();
}

/** The lab an agent belongs to, when it is that lab's own: Claude Code is Anthropic's, DeepSeek Harness DeepSeek's. */
export function agentLab(harness: HarnessId, logo?: string): Lab | undefined {
  if (harness === "claude-code") return "claude";
  if (harness === "codex") return "openai";
  if (harness === "cursor") return "cursor";
  if (harness === "antigravity") return "gemini";
  const brand = (logo && ACP_LOGOS[logo]) || ACP_PRESET_LOGOS[harness];
  return brand === "zcode" ? "zai" : MODEL_LABS.find(([, lab]) => lab === brand)?.[1];
}

/** Models whose mark isn't their lab's: Doubao's own, and emoji for stealth models, which no lab owns. */
const MODEL_MARKS: [pattern: RegExp, brand: Brand][] = [
  [/doubao/, "doubao"],
  [/\box[- ]alpha/, "oxalpha"],
  [/iceman/, "ice"],
  [/cat[- ]jam/, "cat"],
  [/space[- ]bunny/, "rabbit"],
  [/big[- ]pickle/, "cucumber"],
  [/crouton/, "bread"],
  [/pulse[- ]alpha/, "heart"],
  [/fledge/, "chick"],
  [/\bexo\b/, "planet"],
  [/\bll[- ]alpha/, "laptop"],
];

type MarkedModel = Pick<HarnessModel, "id" | "displayName" | "icon">;

const iconUrl = ({ type, data }: NonNullable<HarnessModel["icon"]>) => `data:${type};base64,${data}`;

export function ModelMark({ model, harness, size }: { model: MarkedModel; harness?: HarnessId; size: number }) {
  if (model.icon) return <img src={iconUrl(model.icon)} width={size} height={size} className="block shrink-0 object-contain" alt="" aria-hidden="true" />;
  const own = MODEL_MARKS.find(([pattern]) => pattern.test(modelName(model)))?.[1];
  return own ? <BrandMark brand={own} size={size} /> : <FamilyMark lab={modelLab(model, harness)} size={size} />;
}

/** The lab's own logo: Anthropic's, not Claude's. */
export function LabMark({ lab, size }: { lab: Lab | undefined; size: number }) {
  const logo = MODEL_LABS.find(([, entry]) => entry === lab)?.[3];
  return logo ? <BrandMark brand={logo} size={size} /> : <FamilyMark lab={lab} size={size} />;
}

/** The mark a lab's models share, using Claude Code's, Codex's and Cursor's own for theirs; a neutral one for no lab. */
function FamilyMark({ lab, size }: { lab: Lab | undefined; size: number }) {
  if (lab === "claude") return <HarnessLogo harness="claude-code" size={size} />;
  if (lab === "openai") return <HarnessLogo harness="codex" size={size} />;
  if (lab === "cursor") return <HarnessLogo harness="cursor" size={size} />;
  if (lab) return <BrandMark brand={lab} size={size} />;
  return <Box size={size} className="block shrink-0 text-muted" aria-hidden="true" />;
}

export function BrandMark({ brand, size }: { brand: Brand; size: number }) {
  if (brand === "kimi") {
    // Kimi's K follows the text colour; its dot keeps the brand blue.
    return (
      <svg className="block shrink-0" width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
        <path fill="#1783FF" d="M21.846 0a1.923 1.923 0 110 3.846H20.15a.226.226 0 01-.227-.226V1.923C19.923.861 20.784 0 21.846 0z" />
        <path fill="currentColor" d="M11.065 11.199l7.257-7.2c.137-.136.06-.41-.116-.41H14.3a.164.164 0 00-.117.051l-7.82 7.756c-.122.12-.302.013-.302-.179V3.82c0-.127-.083-.23-.185-.23H3.186c-.103 0-.186.103-.186.23V19.77c0 .128.083.23.186.23h2.69c.103 0 .186-.102.186-.23v-3.25c0-.069.025-.135.069-.178l2.424-2.406a.158.158 0 01.205-.023l6.484 4.772a7.677 7.677 0 003.453 1.283c.108.012.2-.095.2-.23v-3.06c0-.117-.07-.212-.164-.227a5.028 5.028 0 01-2.027-.807l-5.613-4.064c-.117-.078-.132-.279-.028-.381z" />
      </svg>
    );
  }
  if (brand === "oh-my-pi") {
    // The π follows the text colour; its plug keeps the brand orange.
    return (
      <svg className="block shrink-0" width={size} height={size} viewBox="8 -7 104 104" aria-hidden="true">
        <path fill="currentColor" d="M12 8h96a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H87v35H75V20H37v60a2 2 0 0 1-2 2h-8a2 2 0 0 1-2-2V20H12a2 2 0 0 1-2-2v-8a2 2 0 0 1 2-2Z" />
        <path fill="#f97316" fillRule="evenodd" d="M74 55h14a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H74a3 3 0 0 1-3-3V58a3 3 0 0 1 3-3Zm3 4a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h1a1 1 0 0 0 1-1v-6a1 1 0 0 0-1-1Zm6 0a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h1a1 1 0 0 0 1-1v-6a1 1 0 0 0-1-1Z" />
        <circle cx="18" cy="14" r="2" fill="#f97316" opacity={0.8} />
        <circle cx="102" cy="14" r="2" fill="#f97316" opacity={0.8} />
      </svg>
    );
  }
  const { image, colour } = BRANDS[brand];
  if (colour) return <img src={image} width={size} height={size} className="block shrink-0 object-contain" alt="" aria-hidden="true" />;
  return <Glyph image={image} size={size} />;
}

/** A model's maker mark in the current colour, whatever colours its logo has. */
export function ModelGlyph({ model, size }: { model: MarkedModel; size: number }) {
  if (model.icon) return <Glyph image={iconUrl(model.icon)} size={size} />;
  const lab = modelLab(model);
  if (lab === "openai") return <HarnessLogo harness="codex" size={size} />;
  const logo = MODEL_LABS.find(([, entry]) => entry === lab)?.[3] ?? lab;
  if (!logo || !isBrandKey(logo)) return <Box size={size} className="block shrink-0" aria-hidden="true" />;
  return <Glyph image={BRANDS[logo].image} size={size} />;
}

/** `image`'s shape filled with the current colour. */
function Glyph({ image, size }: { image: string; size: number }) {
  return <span className="block shrink-0 bg-current" style={{ width: size, height: size, maskImage: `url(${JSON.stringify(image)})`, maskSize: "contain", maskPosition: "center", maskRepeat: "no-repeat" }} aria-hidden="true" />;
}
