import type { ReactNode } from "react";
import { cn } from "@/components/ui/cn";
import { RotateCcw } from "lucide-react";
import { m } from "@/paraglide/messages.js";
import { Badge, Button } from "@/components/ui";
import { PROJECT_DEFAULT_ROW_CLASS_NAME } from "./settingsClassNames";

export function ProjectSettingRow({
  title,
  own,
  defaultValue,
  onReset,
  children,
}: {
  title: string;
  own: boolean;
  defaultValue: string;
  onReset: () => void;
  children: ReactNode;
}) {
  return (
    <div className={cn(PROJECT_DEFAULT_ROW_CLASS_NAME, "items-start")}>
      <div className="min-w-0">
        <div className="flex items-center gap-2">
          <span dir="auto" className="project-default-title text-base font-medium">{title}</span>
          {own && <Badge size="small">{m.project_setting_changed()}</Badge>}
        </div>
        <p>
          {own ? m.project_setting_default_is({ value: defaultValue }) : m.project_setting_uses_default()}
        </p>
        {own && (
          <Button type="button" variant="ghost" size="small" className="mt-2 -ms-2" onClick={onReset}>
            <RotateCcw size={12} />{m.project_setting_reset()}
          </Button>
        )}
      </div>
      <div className="flex min-w-0 shrink-0 justify-end">{children}</div>
    </div>
  );
}
