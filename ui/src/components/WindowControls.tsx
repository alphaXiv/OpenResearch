import { WindowMenu } from "./WindowMenu";
import { useEffect, useRef, useSyncExternalStore, type MouseEvent } from "react";
import { m } from "../paraglide/messages.js";

const GLYPH = { minimize: "\uE921", maximize: "\uE922", restore: "\uE923", close: "\uE8BB" };

function subscribeMaximized(onChange: () => void) {
  const observer = new MutationObserver(onChange);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-maximized"] });
  return () => observer.disconnect();
}

function send(message: string) {
  window.ipc?.postMessage(`titlebar:${message}`);
}

function resizeFrom(edge: string) {
  return (event: MouseEvent) => {
    if (event.button !== 0) return;
    event.preventDefault();
    send(`resize:${edge}`);
  };
}

function CaptionButton({ label, glyph, message, className }: { label: string; glyph: string; message: string; className: string }) {
  return (
    <button
      className={`inline-flex h-8 w-11.5 items-center justify-center text-xs text-text font-['Segoe_Fluent_Icons','Segoe_MDL2_Assets'] ${className}`}
      tabIndex={-1}
      title={label}
      aria-label={label}
      onClick={() => send(message)}
    >
      {glyph}
    </button>
  );
}

export function WindowControls() {
  const maximized = useSyncExternalStore(subscribeMaximized, () =>
    document.documentElement.hasAttribute("data-maximized"),
  );
  const labels = { minimize: m.window_minimize(), maximize: m.window_maximize(), restore: m.window_restore(), close: m.window_close() };
  const labelsRef = useRef(labels);
  labelsRef.current = labels;
  useEffect(() => window.orxUpdateOverlay?.captions(labelsRef.current), [labels.minimize, labels.maximize, labels.restore, labels.close]);
  return (
    <div className="native-window-controls fixed inset-x-0 top-0 z-300 h-0 pointer-events-none [&_button]:pointer-events-auto [&_.fixed]:pointer-events-auto">
      <WindowMenu />
      {!maximized && (
        <>
          <div className="fixed inset-x-0 top-0 z-300 h-1 cursor-ns-resize" onMouseDown={resizeFrom("n")} />
          <div className="fixed start-0 top-0 z-300 size-2 cursor-nwse-resize" onMouseDown={resizeFrom("nw")} />
          <div className="fixed end-0 top-0 z-300 size-2 cursor-nesw-resize" onMouseDown={resizeFrom("ne")} />
        </>
      )}
      {/* Above the z-200 dialogs, so the window can always be minimized or closed. */}
      <div className="fixed end-0 top-0 z-300 flex">
        <CaptionButton label={labels.minimize} glyph={GLYPH.minimize} message="minimize" className="hover:bg-panel" />
        <CaptionButton
          label={maximized ? labels.restore : labels.maximize}
          glyph={maximized ? GLYPH.restore : GLYPH.maximize}
          message="zoom"
          className="hover:bg-panel"
        />
        <CaptionButton label={labels.close} glyph={GLYPH.close} message="close" className="hover:bg-accent-red hover:text-white" />
      </div>
    </div>
  );
}
