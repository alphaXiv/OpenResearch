import { Sparkles } from "lucide-react";
import { Md } from "../../host";
import { splitPaperOverview } from "../../notesStore";

export function PaperOverview({ markdown }: { markdown: string }) {
  const { heading, summary, outline, article } = splitPaperOverview(markdown);
  const text = outline + article;
  return (
    <article className="orx-paper-overview orx-chat-embed-md mx-auto w-full select-text font-sans text-sm text-text">
      {summary && (
        <section className="mb-5 rounded-lg bg-accent-blue-subtle px-4 py-3">
          <h3 className="mb-1.5 flex items-center gap-1.5 text-menu font-semibold text-accent-blue-strong">
            <Sparkles size={14} aria-hidden="true" />
            {heading}
          </h3>
          <Md text={summary} />
        </section>
      )}
      {text.trim() && (
        <div className="px-2 pb-3">
          <Md text={text} />
        </div>
      )}
    </article>
  );
}
