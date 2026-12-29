import { useState } from "react";

export function useSwarmQuestions(shownSwarmId: string | null) {
  const [swarmQuestionsState, setSwarmQuestionsState] = useState<{ swarmId: string; hidden: boolean; focusId: string | null; focusNonce: number } | null>(null);
  const swarmQuestionsHidden = swarmQuestionsState?.swarmId === shownSwarmId && swarmQuestionsState.hidden;
  const focusedSwarmQuestionId = swarmQuestionsState?.swarmId === shownSwarmId ? swarmQuestionsState.focusId : null;
  const focusedSwarmQuestionNonce = swarmQuestionsState?.swarmId === shownSwarmId ? swarmQuestionsState.focusNonce : 0;
  const toggleSwarmQuestions = (swarmId: string) => {
    setSwarmQuestionsState((prev) =>
      prev?.swarmId === swarmId
        ? { ...prev, hidden: !prev.hidden }
        : { swarmId, hidden: true, focusId: null, focusNonce: 0 },
    );
  };
  const hideSwarmQuestions = (swarmId: string) => {
    setSwarmQuestionsState((prev) =>
      prev?.swarmId === swarmId
        ? { ...prev, hidden: true }
        : { swarmId, hidden: true, focusId: null, focusNonce: 0 },
    );
  };
  const focusSwarmQuestion = (swarmId: string, questionId: string) => {
    setSwarmQuestionsState((prev) => ({
      swarmId,
      hidden: false,
      focusId: questionId,
      focusNonce: (prev?.focusNonce ?? 0) + 1,
    }));
  };
  return { swarmQuestionsHidden, focusedSwarmQuestionId, focusedSwarmQuestionNonce, toggleSwarmQuestions, hideSwarmQuestions, focusSwarmQuestion };
}
