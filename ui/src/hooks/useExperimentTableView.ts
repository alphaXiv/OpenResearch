import { useState } from "react";
import type { HistoryOrder } from "@/components/runs/ExperimentLineage";

export function useExperimentTableView() {
  const [showTableLineage, setShowTableLineage] = useState(false);
  const [tableOrder, setTableOrder] = useState<HistoryOrder>("lineage");
  const [showArchivedExperiments, setShowArchivedExperiments] = useState(false);
  return { showTableLineage, setShowTableLineage, tableOrder, setTableOrder, showArchivedExperiments, setShowArchivedExperiments };
}
