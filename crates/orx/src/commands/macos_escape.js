window.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || event.defaultPrevented) return;
    if (event.target instanceof Element && event.target.matches("input[type=search]:enabled:not([readonly])")) return;
    // WebKit resends Escape to AppKit after its own dialog/popover dismissal, so dismiss here instead.
    event.preventDefault();
    const popover = CSS.supports("selector(:popover-open)") && [...document.querySelectorAll("[popover]:popover-open:not([popover=manual])")].pop();
    if (popover instanceof HTMLElement) {
        popover.hidePopover();
        return;
    }
    const dialog = [...document.querySelectorAll(CSS.supports("selector(:modal)") ? "dialog:modal" : "dialog[open]")].pop();
    if (dialog instanceof HTMLDialogElement && dialog.dispatchEvent(new Event("cancel", { cancelable: true }))) dialog.close();
});
