import type { ReactNode, Ref } from "react";

export function SettingsSection({ title, ref, children }: { title?: string; ref?: Ref<HTMLElement>; children: ReactNode }) {
  return (
    <section ref={ref} className="[&+&]:mt-6 [&>:last-child]:mb-0">
      {title && <h2 className="mt-0 mb-1.5 text-xl">{title}</h2>}
      {children}
    </section>
  );
}
