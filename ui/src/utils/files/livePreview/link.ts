export function linkAttributes(href: string, title: string) {
  return {
    class: "cursor-pointer text-accent-blue-strong underline decoration-(color:--link-underline) underline-offset-2",
    "data-lp-href": href,
    title,
  };
}

function isSafeLinkHref(href: string): boolean {
  const trimmed = href.trim();
  if (!trimmed) return false;
  if (/^[a-z][a-z0-9+.-]*:/i.test(trimmed)) {
    return /^(?:https?|mailto):/i.test(trimmed);
  }
  return !trimmed.startsWith("//");
}

export function createLinkElement(href: string, title: string): HTMLAnchorElement {
  const anchor = document.createElement("a");
  for (const [name, value] of Object.entries(linkAttributes(href, title))) anchor.setAttribute(name, value);
  if (isSafeLinkHref(href)) anchor.href = href;
  return anchor;
}
