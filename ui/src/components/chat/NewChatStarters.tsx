import { BookOpen, FlaskConical, Pencil, Search, SquareTerminal } from "lucide-react";
import type { StarterPrompt, StarterPrompts } from "@/api/api.gen";
import { BrandMark } from "@/components/layout/Wordmark";
import { IconButton, LoadingRow, Spinner, Tooltip } from "@/components/ui";
import { m } from "@/paraglide/messages.js";

const STARTER_ICONS = [BookOpen, Search, SquareTerminal, FlaskConical];
const blankStarterPrompts = (): StarterPrompt[] => [
  { title: m.chat_panel_starter_blank_1_title(), prompt: m.chat_panel_starter_blank_1_prompt() },
  { title: m.chat_panel_starter_blank_2_title(), prompt: m.chat_panel_starter_blank_2_prompt() },
  { title: m.chat_panel_starter_blank_3_title(), prompt: m.chat_panel_starter_blank_3_prompt() },
  { title: m.chat_panel_starter_blank_4_title(), prompt: m.chat_panel_starter_blank_4_prompt() },
];
const STARTER_TONES = [
  { box: "border-accent-blue/45", icon: "text-accent-blue" },
  { box: "border-accent-green/45", icon: "text-accent-green" },
  { box: "border-accent-amber/45", icon: "text-accent-amber" },
  { box: "border-accent-purple/45", icon: "text-accent-purple" },
];
const STARTER_GRID_CLASS =
  "mt-7 grid w-full max-w-readable grid-cols-1 gap-3 sm:grid-cols-2";

export function NewChatStarters({ starters, loading, inert, onPick }: {
  starters: StarterPrompts | undefined;
  loading: boolean;
  inert: boolean;
  onPick: (prompt: string, index: number, edit: boolean) => void;
}) {
  const starterPrompts = starters?.blank ? blankStarterPrompts() : (starters?.prompts ?? null);
  return (
    <div className="chat-empty min-h-0 flex-1 flex flex-col items-center justify-center-safe overflow-y-auto text-text px-8 max-md:px-4 max-md:py-5 before:h-8 before:shrink-0 after:h-8 after:shrink-0 text-center [&_h2]:m-0 [&_h2]:text-5xl max-md:[&_h2]:text-mobile-title [&_h2]:font-medium [&_h2]:tracking-tight [&_h2]:text-text">
      <div className="chat-empty-mark w-10.5 h-10.5 mb-5.5 [&_svg]:block [&_svg]:w-full [&_svg]:h-full">
        <BrandMark />
      </div>
      <h2>{m.chat_panel_what_should_we_research()}</h2>
      {loading && (
        <>
          <div className={STARTER_GRID_CLASS} aria-hidden="true">
            {STARTER_ICONS.map((Icon, index) => (
              <div
                key={index}
                className={`flex min-h-22 animate-pulse flex-col items-start justify-center gap-2.5 rounded-xl border bg-background px-5 py-4 ${STARTER_TONES[index].box}`}
              >
                <span className={`flex w-full items-center gap-2.5 ${STARTER_TONES[index].icon}`}>
                  <Icon size={16} />
                  <span className="h-3.5 w-2/5 rounded-xs bg-panel" />
                </span>
                <span className="h-3 w-4/5 rounded-xs bg-panel" />
              </div>
            ))}
          </div>
          <LoadingRow className="mt-3" role="status">
            <Spinner />
            <span>{m.chat_panel_starter_generating()}</span>
          </LoadingRow>
        </>
      )}
      {starterPrompts && starterPrompts.length > 0 && (
        <div className={STARTER_GRID_CLASS} role="group" aria-label={m.chat_panel_starter_prompts()} inert={inert}>
          {starterPrompts.map((item, index) => {
            const Icon = STARTER_ICONS[index];
            const tone = STARTER_TONES[index];
            return (
              <div key={index} className="relative min-w-0">
                <button
                  type="button"
                  className={`flex h-full min-h-22 w-full min-w-0 cursor-pointer flex-col items-start justify-center gap-1.5 rounded-xl border bg-background py-4 ps-5 pe-11 text-start font-sans transition-colors duration-120 ease-standard hover:bg-surface ${tone.box}`}
                  onClick={() => onPick(item.prompt, index, false)}
                >
                  <span className="flex items-center gap-2.5 text-base font-medium text-text">
                    <Icon size={16} className={tone.icon} />
                    {item.title}
                  </span>
                  <span className="w-full truncate text-sm text-subtext">{item.prompt}</span>
                </button>
                <Tooltip interactive content={m.chat_panel_starter_edit({ title: item.title })} className="absolute end-2.5 top-2.5">
                  <IconButton
                    size="small"
                    className="[&:hover:not(:disabled)]:bg-surface-bright"
                    aria-label={m.chat_panel_starter_edit({ title: item.title })}
                    onClick={() => onPick(item.prompt, index, true)}
                  >
                    <Pencil size={14} />
                  </IconButton>
                </Tooltip>
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
