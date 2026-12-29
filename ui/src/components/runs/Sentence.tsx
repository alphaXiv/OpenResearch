import { Fragment } from "react";
import { TONE_INK, type Tone } from "@/utils/runs/monitor/model";

export function Sentence({ text, tone }: { text: string; tone: Tone }) {
  return (
    <span className="tabular-nums">
      {text.split(/(\*\*[^*]+\*\*)/).map((part, index) => {
        if (!part.startsWith("**") || !part.endsWith("**") || part.length <= 4) return <Fragment key={index}>{part}</Fragment>;
        const figure = part.slice(2, -2);
        return figure.replace(/[\u2066-\u2069]/g, "") === "—"
          ? <span key={index} className="text-ink-subtext">—</span>
          : <strong key={index} className={`font-semibold ${TONE_INK[tone]}`}>{figure}</strong>;
      })}
    </span>
  );
}
