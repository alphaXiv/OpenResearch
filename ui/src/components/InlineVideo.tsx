import { useState } from "react";
import { ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { mediaUnavailable } from "./MediaUnavailable";

export function InlineVideo({ urls, name, label }: { urls: string[]; name: string; label: string }) {
  const [failed, setFailed] = useState(false);
  if (failed || mediaUnavailable()) return (
    <span className="my-3 block text-sm text-subtext" role="status">
      {m.media_preview_this_browser_can_t_preview_this_media_format()}{" "}
      <a href={urls[0]} download={name}>{m.media_preview_download()} {ltr(name)}</a>
    </span>
  );
  return (
    <video
      className="my-3 block aspect-video max-h-120 w-full rounded-sm border border-border bg-surface object-contain"
      aria-label={label || name}
      controls
      playsInline
      preload="none"
      onError={(event) => {
        // React bubbles source errors while the browser is still trying the next source.
        if (event.target === event.currentTarget) setFailed(true);
      }}
    >
      {urls.map((url, index) => (
        <source key={url} src={url} onError={index === urls.length - 1 ? () => setFailed(true) : undefined} />
      ))}
    </video>
  );
}
