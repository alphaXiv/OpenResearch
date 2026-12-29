let endedAt = Number.NEGATIVE_INFINITY;

window.addEventListener("compositionend", (event) => {
  endedAt = event.timeStamp;
}, true);
window.addEventListener("keyup", () => {
  endedAt = Number.NEGATIVE_INFINITY;
}, true);

const safari = navigator.vendor.startsWith("Apple");

export const isImeKey = (event: KeyboardEvent) =>
  event.isComposing || event.key === "Process" || (safari && Math.abs(event.timeStamp - endedAt) < 500);
