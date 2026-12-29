import { fillSentence } from "@/utils/runs/monitor/format";
import type { Tone } from "@/utils/runs/monitor/model";
import type { RunMonitor } from "@/api/runMonitorTypes";
import { Sentence } from "@/components/runs/Sentence";

export function Text({ monitor, template, tone }: { monitor: RunMonitor; template: string; tone: Tone }) {
  return <p className="m-0 wrap-anywhere leading-relaxed"><Sentence text={fillSentence(template, monitor.latest, monitor.view.signals)} tone={tone} /></p>;
}
