import { useState } from "react";
import { errorText } from "@/utils/errorText";

export function useAction<Name extends string = string>() {
  const [busy, setBusy] = useState<Name | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function run(name: Name, action: () => Promise<unknown>) {
    setBusy(name);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(null);
    }
  }

  return { busy, error, setError, run };
}
