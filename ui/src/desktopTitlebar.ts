import type { ThemePreference } from "./theme";

const MAC_TITLEBAR = "__ORX_MAC_TITLEBAR__" in window;
export const WINDOWS_TITLEBAR = "__ORX_WIN_TITLEBAR__" in window;

export function syncDesktopAppearance(preference: ThemePreference): void {
  if (MAC_TITLEBAR || WINDOWS_TITLEBAR) window.ipc?.postMessage(`appearance:${preference}`);
}

if ("__ORX_WINDOW_MATERIAL__" in window) document.documentElement.classList.add("window-material");

const INTERACTIVE =
  "a, button, input, select, textarea, label, summary, [role='button'], [role='tab'], [role='menuitem'], [role='option'], [role='switch'], [role='checkbox'], [contenteditable]:not([contenteditable='false']), [tabindex]:not([tabindex='-1'])";

const DRAG_STRIP_HEIGHT = MAC_TITLEBAR ? 44 : WINDOWS_TITLEBAR ? 32 : 0;
if (DRAG_STRIP_HEIGHT) {
  document.documentElement.classList.add(MAC_TITLEBAR ? "mac-titlebar" : "win-titlebar");
  // Dragging starts on the first move: the OS move loop would swallow a double-click's second press.
  let pressed = false;
  window.addEventListener("mousedown", (event) => {
    pressed = false;
    const zoom = Number(document.documentElement.style.getPropertyValue("--desktop-page-zoom")) || 1;
    const height = DRAG_STRIP_HEIGHT / zoom;
    const target = event.target instanceof Element ? event.target : null;
    if (event.button !== 0 || event.defaultPrevented) return;
    if (event.clientY >= height && !target?.closest("[data-titlebar-drag]")) return;
    if (target?.closest(INTERACTIVE) || target?.closest(".right-pane") && !target.closest(".right-pane .tabs")) return;
    event.preventDefault();
    if (event.detail === 2) window.ipc?.postMessage("titlebar:zoom");
    else pressed = true;
  });
  window.addEventListener("mousemove", (event) => {
    if (!pressed || event.buttons !== 1) return;
    pressed = false;
    window.ipc?.postMessage("titlebar:drag");
  });
  window.addEventListener("mouseup", () => {
    pressed = false;
  });
}
