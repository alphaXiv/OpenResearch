import { useQuery, type QueryKey, type UseQueryOptions } from "@tanstack/react-query";
import { useEffect, useEffectEvent, useRef, useState } from "react";
import { useAction } from "@/hooks/useAction";

export function useSettingsForm<T extends object, Draft extends Record<string, string | boolean>, Key extends QueryKey>(options: UseQueryOptions<T, Error, T, Key>, toDraft: (settings: T | null) => Draft, clean = (draft: Draft) => draft) {
  const query = useQuery(options);
  const settings = query.data ?? null;
  const [draft, setDraft] = useState(() => toDraft(null));
  const cleaned = clean(draft);
  const matches = (saved: T) => {
    const values = toDraft(saved);
    return Object.keys(values).every((key) => cleaned[key] === values[key]);
  };
  const show = (saved: T) => setDraft(toDraft(saved));

  const previousSettings = useRef<T | null>(null);
  const followSettings = useEffectEvent((saved: T) => {
    if (!previousSettings.current || matches(previousSettings.current)) show(saved);
  });
  useEffect(() => {
    if (settings) followSettings(settings);
    previousSettings.current = settings;
  }, [settings]);

  return {
    ...useAction<"save" | "check">(),
    settings,
    loadError: settings ? null : query.error?.message ?? null,
    draft,
    cleaned,
    unchanged: settings !== null && matches(settings),
    change: <Field extends keyof Draft>(field: Field, value: Draft[Field]) => setDraft((current) => ({ ...current, [field]: value })),
    show,
  };
}
