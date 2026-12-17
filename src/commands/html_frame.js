(() => {
  // Without navigator.userActivation the dashboard refuses every link, so leave them to the browser.
  if (navigator.userActivation) window.addEventListener("click", (event) => {
    const anchor = event.target instanceof Element ? event.target.closest("a[href]") : null;
    if (!anchor || event.defaultPrevented || event.button !== 0 || anchor.hasAttribute("download")) return;
    const raw = anchor.getAttribute("href");
    if (!raw || raw.startsWith("#")) return;
    const href = typeof anchor.href === "string" && !anchor.href.startsWith(`${location.origin}/`) ? anchor.href : raw;
    if (/^[a-z][a-z0-9+.-]*:/i.test(href) && !/^(https?|mailto):/i.test(href)) return;
    // A page's own `var parent` replaces window.parent; the browser then handles the click.
    try {
      // The dashboard takes links only from its focused frame, and a plot's drag layer cancels that focus.
      window.focus();
      window.parent.postMessage({ type: "orx-html-link", href }, "*");
      event.preventDefault();
    } catch {}
  });

  const options = new URLSearchParams(location.search);
  if (options.has("media")) {
    const page = document.documentElement.outerHTML.replace(document.currentScript.outerHTML, "");
    if (/<(video|audio)\b|\bnew Audio\b|createElement\(\s*["'`](video|audio)\b|AudioContext|MediaSource/i.test(page)) {
      window.parent.postMessage({ type: "orx-html-media" }, "*");
    }
  }
  if (options.has("find") && navigator.userActivation) window.addEventListener("keydown", (event) => {
    const mod = navigator.platform.startsWith("Mac") ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
    if (!mod || event.shiftKey || event.altKey || event.isComposing || event.key.toLowerCase() !== "f") return;
    event.preventDefault();
    window.parent.postMessage({ type: "orx-html-find" }, "*");
  }, true);

  if (!options.has("fit")) return;
  new ResizeObserver(() => parent.postMessage({ type: "orx-html-size", height: document.body.scrollHeight }, "*")).observe(document.body);
  const metricSelect = document.querySelector("#metrics");
  if (document.querySelector("#data") && document.querySelector("#chart") && metricSelect instanceof HTMLSelectElement && metricSelect.options.length > 1) {
    metricSelect.style.visibility = "hidden";
    const publishPicker = () => {
      const rect = metricSelect.getBoundingClientRect();
      parent.postMessage({ type: "orx-chart-picker", choices: [...metricSelect.options].map((option) => ({ id: option.value, label: option.text })), value: metricSelect.value, left: rect.left, top: rect.top, width: rect.width }, "*");
    };
    new ResizeObserver(publishPicker).observe(document.body);
    metricSelect.addEventListener("change", publishPicker);
    window.addEventListener("message", (event) => {
      if (event.source !== parent || event.data?.type !== "orx-chart-metric" || typeof event.data.value !== "string") return;
      if (![...metricSelect.options].some((option) => option.value === event.data.value)) return;
      metricSelect.value = event.data.value;
      metricSelect.dispatchEvent(new Event("change"));
    });
  }
})();
