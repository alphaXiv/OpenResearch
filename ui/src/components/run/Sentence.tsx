import { Fragment } from "react";
import { TONE_INK, type Tone } from "../../runMonitor/model";

/** A sentence whose `**figure**`s draw bold in the run's tone; a figure still pending (`—`) stays muted. */
export function Sentence({ text, tone }: { text: string; tone: Tone }) {
  return (
    <span className="tabular-nums">
      {text.split(/(\*\*[^*]+\*\*)/).map((part, index) => {
        if (!part.startsWith("**") || !part.endsWith("**") || part.length <= 4) return <Fragment key={index}>{part}</Fragment>;
        const figure = part.slice(2, -2);
        // A null value's dash arrives wrapped in direction isolates.
        return figure.replace(/[\u2066-\u2069]/g, "") === "—"
          ? <span key={index} className="text-ink-subtext">—</span>
          : <strong key={index} className={`font-semibold ${TONE_INK[tone]}`}>{figure}</strong>;
      })}
    </span>
  );
}
