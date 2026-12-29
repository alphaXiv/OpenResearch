import type { RunModel } from "@/utils/runs/monitor/model";
import { Sentence } from "./Sentence";

export function Captions({ model }: { model: RunModel }) {
  return (
    <div className="flex flex-wrap justify-between gap-x-5 gap-y-0.5 text-xs tabular-nums text-ink-subtext">
      <span><Sentence text={model.progress} tone={model.tone} /></span>
      <span>
        {model.etaStrong ? <span className="font-medium text-text">{model.eta}</span> : model.eta}
        {model.eta && model.etaDetail ? " · " : ""}
        {model.etaDetail}
      </span>
      {model.cost && <span>{model.cost}</span>}
    </div>
  );
}
