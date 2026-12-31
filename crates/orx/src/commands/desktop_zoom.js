(() => {
    /** @type {string} */
    const platform = "__ORX_ZOOM_PLATFORM__";
    const mac = platform === "macos";
    const main = window === window.top;
    if (main) {
        window.addEventListener("message", (/** @type {MessageEvent<unknown>} */ { data }) => {
            if (data === "orx:command:tab.close") {
                window.dispatchEvent(new CustomEvent("orx:command", { detail: "tab.close" }));
                return;
            }
            if (data === "page-zoom:in" || data === "page-zoom:out" || data === "page-zoom:reset") {
                window.ipc?.postMessage(data);
            }
        });
        document.addEventListener("DOMContentLoaded", () => {
            window.ipc?.postMessage("page-zoom:sync");
        }, { once: true });
    }
    window.addEventListener("keydown", (event) => {
        if (main || mac || !event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
        if (event.key.toLowerCase() === "w" && !event.shiftKey) {
            event.preventDefault();
            event.stopImmediatePropagation();
            window.top?.postMessage("orx:command:tab.close", "*");
            return;
        }
        const action = event.key === "=" || event.key === "+" ? "in"
            : event.key === "-" ? "out"
            : event.key === "0" && !event.shiftKey ? "reset" : null;
        if (!action) return;
        event.preventDefault();
        event.stopImmediatePropagation();
        window.top?.postMessage(`page-zoom:${action}`, "*");
    }, true);
})();
