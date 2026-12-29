import { MutationClient } from "@clo/react-mutation";
import { queryClientOptimisticHelpers } from "@clo/react-mutation/tanstack-query";
import type { QueryClient } from "@tanstack/react-query";

import { showAlert } from "@/utils/showAlert";

type Helpers = ReturnType<ReturnType<typeof queryClientOptimisticHelpers>>;

export const mutations = new MutationClient({
  context: {},
  getOptimisticHelpers: (events) => {
    const byClient = new Map<QueryClient, Helpers>();
    return (queryClient: QueryClient) => {
      const helpers = byClient.get(queryClient) ?? queryClientOptimisticHelpers(queryClient)(events);
      byClient.set(queryClient, helpers);
      return helpers;
    };
  },
  reportError: (_message, error) => showAlert(error instanceof Error ? error.message : String(error), "error"),
});
