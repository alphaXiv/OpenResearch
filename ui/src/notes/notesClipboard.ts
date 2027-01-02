import { m } from "./host";
import { showAlert } from "./host";

export async function copyToClipboard(text: string, successMessage?: string): Promise<boolean> {
  try {
    const clipboard: Partial<Clipboard> | undefined =
      typeof navigator !== "undefined" ? navigator.clipboard : undefined;
    if (clipboard && typeof clipboard.writeText === "function") {
      await clipboard.writeText(text);
    } else {
      const previousFocus = document.activeElement;
      const field = document.createElement("textarea");
      field.value = text;
      field.readOnly = true;
      field.style.cssText = "position:fixed;top:0;left:0;opacity:0";
      document.body.appendChild(field);
      try {
        field.focus({ preventScroll: true });
        field.select();
        if (typeof document.execCommand !== "function" || !document.execCommand("copy")) {
          throw new Error(m.file_tree_clipboard_unavailable());
        }
      } finally {
        field.remove();
        if (previousFocus instanceof HTMLElement) previousFocus.focus({ preventScroll: true });
      }
    }
    showAlert(successMessage ?? m.common_copied(), "success");
    return true;
  } catch (error) {
    showAlert(error instanceof Error ? error.message : String(error), "error");
    return false;
  }
}
