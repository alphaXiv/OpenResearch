import type { ReactNode } from "react";
import { RotateCcw } from "lucide-react";
import { m } from "@/paraglide/messages.js";
import { Badge, Button } from "@/components/ui";
import { SettingsRow, SettingsRowDescription } from "./SettingsRow";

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
    <SettingsRow className="items-start">
      <div className="min-w-0">
        <div className="flex items-center gap-2">
          <span dir="auto" className="text-base font-medium">{title}</span>
          {own && <Badge size="small">{m.project_setting_changed()}</Badge>}
        </div>
        <SettingsRowDescription>
          {own ? m.project_setting_default_is({ value: defaultValue }) : m.project_setting_uses_default()}
        </SettingsRowDescription>
        {own && (
          <Button type="button" variant="ghost" size="small" className="mt-2 -ms-2" onClick={onReset}>
            <RotateCcw size={12} />{m.project_setting_reset()}
          </Button>
        )}
      </div>
      <div className="flex min-w-0 shrink-0 justify-end">{children}</div>
    </SettingsRow>
  );
}
