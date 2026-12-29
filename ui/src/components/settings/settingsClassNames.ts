import { cn } from "@/components/ui/cn";

export const SETTINGS_CARD_CLASS_NAME = [
  "settings-card [&_>_.error]:text-accent-red [&_>_.error]:text-base",
  "[&_>_.error]:whitespace-pre-wrap bg-background border border-border",
  "rounded-lg py-4 px-4.5 mb-4 [&_h3]:mt-0 [&_h3]:mx-0 [&_h3]:mb-2.5",
  "[&_h3]:text-base [&_h3]:font-semibold [&_h3]:text-text",
  "[&_.settings-sub]:mb-3 [&_.kv]:gap-y-1.5 [&_.kv]:gap-x-4.5",
  "[&_>_.project-default-row:first-child]:pt-0 [&_>_.project-default-row:first-child]:border-t-0",
].join(" ");

export const AGENT_ROW_CLASS_NAME = "flex min-h-15.5 items-center gap-3 rounded-lg px-3.75 py-2";
export const AGENT_CARD_CLASS_NAME = cn(SETTINGS_CARD_CLASS_NAME, "mb-3 p-0");

export const KV_CLASS_NAME = [
  "kv grid grid-cols-[auto_1fr] items-baseline gap-y-1 gap-x-3.5 text-base",
  "[&_.k]:text-sm [&_.k]:text-subtext [&_.v]:text-base [&_.v]:text-text",
  "[&_.v]:wrap-anywhere",
].join(" ");

export const COMPUTE_DIAGNOSTIC_CLASS_NAME =
  "mt-3 mx-0 mb-0 ps-3 border-s-2 border-s-accent-red font-sans text-base leading-relaxed text-text whitespace-pre-wrap";

export const SETTINGS_NOTE_CLASS_NAME = [
  "settings-note mt-2.5 mx-0 mb-0 text-base py-2 px-2.5",
  "border border-accent-amber rounded-md bg-accent-amber-subtle",
  "text-accent-amber font-medium",
].join(" ");

export const SECTION_CLASS_NAME = "mt-5 mb-2 text-sm font-medium text-subtext";

export const FORM_CLASS_NAME = [
  "form font-sans text-sm text-text [&_.form-seg]:self-start [&_.form-seg]:mb-0.5",
  "[&_.form-seg_button]:py-[5px] [&_.form-seg_button]:px-3",
  "[&_.repo-hint]:font-normal [&_.repo-hint]:text-sm",
  "[&_.repo-hint]:text-muted [&_.repo-hint.ok]:text-accent-teal",
  "[&_.folder-picker-control]:flex [&_.folder-picker-control]:items-center",
  "[&_.folder-picker-control]:gap-2 [&_.folder-picker-control]:w-full",
  "[&_.folder-picker-control]:min-w-0 [&_.folder-picker-control]:py-2 [&_.folder-picker-control]:px-2.5",
  "[&_.folder-picker-control]:overflow-hidden [&_.folder-picker-control]:bg-background",
  "[&_.folder-picker-control]:border [&_.folder-picker-control]:border-border",
  "[&_.folder-picker-control]:rounded-md [&_.folder-picker-control]:cursor-pointer",
  "[&_.folder-picker-control]:text-start",
  "[&_.folder-picker-control]:transition-[border-color,box-shadow] [&_.folder-picker-control]:duration-120 [&_.folder-picker-control]:ease-standard",
  "[&_.folder-picker-control:hover:not(:disabled)]:border-muted",
  "[&_.folder-picker-control:hover:not(:disabled)]:shadow-control-subtle",
  "[&_.folder-picker-control:focus-visible]:outline-2 [&_.folder-picker-control:focus-visible]:outline-solid [&_.folder-picker-control:focus-visible]:outline-focus",
  "[&_.folder-picker-control:focus-visible]:outline-offset-2 [&_.folder-picker-control_span]:flex-1",
  "[&_.folder-picker-control_span]:min-w-0 [&_.folder-picker-control_span]:overflow-hidden",
  "[&_.folder-picker-control_span]:text-ellipsis [&_.folder-picker-control_span]:whitespace-nowrap",
  "[&_.folder-picker-control_.placeholder]:text-muted [&_.folder-picker-icon]:flex-none",
  "[&_.folder-picker-icon]:text-current [&_.folder-picker-chevron]:flex-none",
  "[&_.folder-picker-chevron]:text-muted",
  "[&_.folder-picker-control:hover:not(:disabled)_.folder-picker-chevron]:text-subtext",
  "[&_.folder-picker-hint]:text-subtext [&_.folder-picker-hint]:text-sm",
  "[&_.folder-picker-hint]:font-normal [&_.folder-picker-hint]:leading-snug",
  "[&_.project-location-field]:flex [&_.project-location-field]:flex-col",
  "[&_.project-location-field]:gap-2 [&_.project-location-label]:text-text",
  "[&_.project-location-label]:text-base",
  "[&_.project-location-label]:font-medium [&_.project-field-label]:text-text",
  "[&_.project-field-label]:text-base [&_.project-field-label]:font-medium",
  "[&_.folder-picker-control:disabled]:cursor-default [&_.folder-picker-control:disabled]:opacity-65",
  "[&_.paper-destination]:flex [&_.paper-destination]:items-center",
  "[&_.paper-destination]:gap-2.5 [&_.paper-destination]:pt-2 [&_.paper-destination]:pe-2 [&_.paper-destination]:pb-2 [&_.paper-destination]:ps-3",
  "[&_.paper-destination]:border [&_.paper-destination]:border-border [&_.paper-destination]:rounded-md",
  "[&_.paper-destination]:bg-background [&_.paper-destination_code]:flex-1",
  "[&_.paper-destination_code]:min-w-0 [&_.paper-destination_code]:overflow-hidden",
  "[&_.paper-destination_code]:text-text [&_.paper-destination_code]:text-sm",
  "[&_.paper-destination_code]:font-normal",
  "[&_.paper-destination_code]:text-ellipsis [&_.paper-destination_code]:whitespace-nowrap",
  "[&_.paper-destination_.btn]:flex-none [&_.project-path-notice]:py-2 [&_.project-path-notice]:px-3",
  "[&_.project-path-notice]:border [&_.project-path-notice]:border-border-variant",
  "[&_.project-path-notice]:rounded-sm [&_.project-path-notice]:bg-surface",
  "[&_.project-path-notice]:text-base [&_.project-path-notice]:text-text",
  "[&_.project-path-notice]:leading-snug",
  "[&_.project-path-notice.error]:border-danger-notice-border",
  "[&_.paper-results]:flex [&_.paper-results]:flex-col",
  "[&_.paper-results]:border [&_.paper-results]:border-border [&_.paper-results]:rounded-md",
  "[&_.paper-results]:max-h-60 [&_.paper-results]:overflow-y-auto",
  "[&_.paper-results_button]:flex [&_.paper-results_button]:flex-col",
  "[&_.paper-results_button]:items-start [&_.paper-results_button]:gap-0.5",
  "[&_.paper-results_button]:py-2 [&_.paper-results_button]:px-2.5 [&_.paper-results_button]:bg-none [&_.paper-results_button]:bg-transparent",
  "[&_.paper-results_button]:border-0",
  "[&_.paper-results_button]:border-b [&_.paper-results_button]:border-b-border-variant",
  "[&_.paper-results_button]:text-start [&_.paper-results_button]:[font:inherit]",
  "[&_.paper-results_button]:text-text [&_.paper-results_button]:cursor-pointer",
  "[&_.paper-results_button:last-child]:border-b-0",
  "[&_.paper-results_button:hover]:bg-surface [&_.paper-results_.title]:text-sm",
  "[&_.paper-results_.title]:font-medium",
  "[&_.paper-results_.id]:text-xs [&_.paper-results_.id]:text-muted",
  "[&_.paper-pick_.id]:text-xs",
  "[&_.paper-pick_.id]:text-muted [&_.paper-pick]:flex [&_.paper-pick]:items-center",
  "[&_.paper-pick]:justify-between [&_.paper-pick]:gap-2.5 [&_.paper-pick]:py-2.5 [&_.paper-pick]:px-3",
  "[&_.paper-pick]:border [&_.paper-pick]:border-border [&_.paper-pick]:rounded-md",
  "[&_.paper-pick]:bg-surface [&_.paper-pick_.meta]:min-w-0",
  "[&_.paper-pick_.title]:text-sm [&_.paper-pick_.title]:font-medium",
  "flex flex-col gap-2.5 [&_label]:flex [&_label]:flex-col",
  "[&_label]:gap-1 [&_label]:text-sm [&_label]:text-text",
  "[&_label]:font-medium [&_.row2]:grid [&_.row2]:grid-cols-2",
  "[&_input]:font-sans [&_input]:text-sm [&_input]:font-normal [&_input]:text-text [&_input::placeholder]:text-subtext",
  "[&_select]:font-sans [&_select]:text-sm [&_select]:font-normal [&_select]:text-text",
  "[&_.row2]:gap-2.5 [&_.actions]:flex [&_.actions]:justify-end",
  "[&_.actions]:gap-2.5 [&_.actions]:mt-1.5 [&_.new-project-actions]:justify-start",
  "[&_.new-project-actions]:mt-2.5",
  "[&_.error]:text-accent-red [&_.error]:text-base [&_.error]:whitespace-pre-wrap",
  "settings-form mt-3.5 pt-3.5 border-t border-t-border",
].join(" ");

export const PROJECT_DEFAULT_ROW_CLASS_NAME = [
  "project-default-row flex items-center justify-between gap-6 [.project-default-row+&]:mt-3.5",
  "pt-3.5 border-t border-t-border-variant [&_p]:mt-1 [&_p]:mx-0 [&_p]:mb-0",
  "[&_.project-default-title]:text-base [&_p]:text-sm [&_p]:leading-relaxed [&_p]:text-text",
].join(" ");

export const SETTINGS_STACK_SECTION_CLASS_NAME = [
  "settings-stack-section [&_+_.settings-stack-section]:mt-6 [&_>_:last-child]:mb-0",
  "[&_>_h2]:mt-0 [&_>_h2]:mx-0 [&_>_h2]:mb-1.5 [&_>_h2]:text-xl",
].join(" ");

export const CONNECTION_BADGE_IDLE_CLASS = "rounded-sm border-border-strong bg-surface text-subtext";
export const CONNECTION_BADGE_CONNECTING_CLASS = "rounded-sm border-accent-blue bg-accent-blue-subtle text-accent-blue";
