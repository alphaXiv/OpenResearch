import { useCallback, useEffect, useRef, useState } from "react";
import { ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { mediaUnavailable } from "./MediaUnavailable";

export const PLAYBACK_RATES = [0.5, 1, 1.25, 1.5, 2, 3] as const;

let activeVideo: HTMLVideoElement | null = null;
let preferredRate = 1;

export function activateVideo(el: HTMLVideoElement | null) {
  if (!el) return;
  if (activeVideo && activeVideo !== el && !activeVideo.paused) activeVideo.pause();
  activeVideo = el;
}

export function releaseVideo(el: HTMLVideoElement | null) {
  if (el && activeVideo === el) activeVideo = null;
}

function readPreferredRate(): number {
  try {
    const raw = window.sessionStorage?.getItem("orx:video-rate");
    const parsed = raw ? Number(raw) : NaN;
    if ((PLAYBACK_RATES as readonly number[]).includes(parsed)) return parsed;
  } catch {
    // Ignore storage access errors in restricted contexts.
  }
  return preferredRate;
}

function writePreferredRate(rate: number) {
  preferredRate = rate;
  try {
    window.sessionStorage?.setItem("orx:video-rate", String(rate));
  } catch {
    // Ignore storage access errors in restricted contexts.
  }
}

export function stepPlaybackRate(current: number, delta: 1 | -1): number {
  const index = PLAYBACK_RATES.indexOf(current as (typeof PLAYBACK_RATES)[number]);
  if (index === -1) return 1;
  return PLAYBACK_RATES[(index + delta + PLAYBACK_RATES.length) % PLAYBACK_RATES.length];
}

export function PlaybackRatePill({
  rate,
  onStep,
}: {
  rate: number;
  onStep: (delta: 1 | -1) => void;
}) {
  return (
    <button
      type="button"
      aria-label={m.media_preview_playback_speed({ rate: String(rate) })}
      title={m.media_preview_playback_speed_hint()}
      onClick={(event) => {
        event.stopPropagation();
        onStep(event.shiftKey ? -1 : 1);
      }}
      className={`absolute top-2 right-2 z-10 rounded-sm border border-border bg-surface/90 px-1.5 py-0.5 font-mono text-xs font-medium text-text backdrop-blur-xs transition-opacity hover:bg-surface focus-visible:opacity-100 focus-visible:outline-2 focus-visible:outline-accent ${
        rate === 1 ? "opacity-0 group-hover/video:opacity-100 group-focus-within/video:opacity-100" : "opacity-100"
      }`}
    >
      {rate}×
    </button>
  );
}

export function usePlaybackRate(videoRef: React.RefObject<HTMLVideoElement | null>) {
  const [rate, setRate] = useState<number>(() => readPreferredRate());

  useEffect(() => {
    const el = videoRef.current;
    if (el && el.playbackRate !== rate) el.playbackRate = rate;
  }, [rate, videoRef]);

  const stepRate = useCallback((delta: 1 | -1) => {
    setRate((current) => {
      const next = stepPlaybackRate(current, delta);
      writePreferredRate(next);
      return next;
    });
  }, []);

  const syncRate = useCallback(() => {
    const el = videoRef.current;
    if (el && el.playbackRate !== rate) el.playbackRate = rate;
  }, [rate, videoRef]);

  const handleRateChange = useCallback(() => {
    const el = videoRef.current;
    if (!el) return;
    const actual = el.playbackRate;
    if (actual > 0 && actual !== rate) {
      writePreferredRate(actual);
      setRate(actual);
    }
  }, [rate, videoRef]);

  return { rate, stepRate, syncRate, handleRateChange };
}

export function InlineVideo({ urls, name, label }: { urls: string[]; name: string; label: string }) {
  const [failed, setFailed] = useState(false);
  const [preload, setPreload] = useState<"none" | "metadata">("none");
  const [candidateIndex, setCandidateIndex] = useState(0);
  const [loadedUrl, setLoadedUrl] = useState<string | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const { rate, stepRate, syncRate, handleRateChange } = usePlaybackRate(videoRef);

  const warmMetadata = useCallback(() => {
    setPreload((current) => (current === "none" ? "metadata" : current));
  }, []);

  // Pause offscreen playing videos to free hardware decode slots on long reports.
  useEffect(() => {
    const el = videoRef.current;
    if (!el || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries[0]?.isIntersecting && !el.paused) el.pause();
      },
      { threshold: 0 },
    );
    observer.observe(el);
    return () => {
      observer.disconnect();
      releaseVideo(el);
      if (!el.paused) el.pause();
    };
  }, [failed]);

  const fallbackUrl = loadedUrl ?? urls[Math.min(candidateIndex, urls.length - 1)] ?? urls[0];

  if (failed || mediaUnavailable()) return (
    <span className="my-3 block text-sm text-subtext" role="status">
      {m.media_preview_this_browser_can_t_preview_this_media_format()}{" "}
      <a href={fallbackUrl} download={name}>{m.media_preview_download()} {ltr(name)}</a>
    </span>
  );

  return (
    <span
      className="group/video relative my-3 block"
      onMouseEnter={warmMetadata}
      onPointerEnter={warmMetadata}
      onFocus={warmMetadata}
      onKeyDown={(event) => {
        if (event.key === "[") {
          event.preventDefault();
          stepRate(-1);
        } else if (event.key === "]") {
          event.preventDefault();
          stepRate(1);
        }
      }}
    >
      <video
        ref={videoRef}
        className="block aspect-video max-h-120 w-full rounded-sm border border-border bg-surface object-contain"
        aria-label={label || name}
        controls
        playsInline
        preload={preload}
        onLoadedMetadata={() => {
          const el = videoRef.current;
          if (el?.currentSrc) setLoadedUrl(el.currentSrc);
          syncRate();
        }}
        onRateChange={handleRateChange}
        onPlay={() => {
          const el = videoRef.current;
          activateVideo(el);
          syncRate();
        }}
        onPause={() => releaseVideo(videoRef.current)}
        onEnded={() => releaseVideo(videoRef.current)}
        onError={(event) => {
          // React bubbles source errors while the browser is still trying the next source.
          if (event.target === event.currentTarget) setFailed(true);
        }}
      >
        {urls.map((url, index) => (
          <source
            key={url}
            src={url}
            onError={() => {
              setCandidateIndex((current) => Math.max(current, index + 1));
              if (index === urls.length - 1) setFailed(true);
            }}
          />
        ))}
      </video>
      <PlaybackRatePill rate={rate} onStep={stepRate} />
    </span>
  );
}