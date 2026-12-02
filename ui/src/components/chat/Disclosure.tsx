import { createContext, useContext, useState } from "react";

export const DisclosureState = createContext<Map<string, boolean> | undefined>(undefined);

/** A `<details>` whose open state outlives its virtualized row. */
export function Disclosure({ id, ...props }: React.ComponentProps<"details"> & { id: string }) {
  const state = useContext(DisclosureState);
  const [open] = useState(() => state?.get(`details:${id}`) ?? false);
  return <details {...props} open={open} onToggle={(event) => state?.set(`details:${id}`, event.currentTarget.open)} />;
}
