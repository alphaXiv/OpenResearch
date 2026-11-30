import { useCallback, useEffect, useRef, useState } from "react";
import {
  ChevronLeft,
  ChevronRight,
  Download,
  Keyboard,
  Maximize2,
  Minimize2,
  Pause,
  PictureInPicture2,
  Play,
  Repeat,
  Volume2,
  VolumeX,
} from "lucide-react";
import { ltr } from "../i18n";
import { m } from "../paraglide/messages.js";
import { mediaUnavailable } from "./MediaUnavailable";

export const PLAYBACK_RATES = [0.25, 0.5, 1, 1.25, 1.5, 2, 3] as const;
export const ARROW_SKIP_STEPS = [1, 2, 5, 10, 15, 30] as const;
export const JL_SKIP_STEPS = [5, 10, 15, 30, 60] as const;
const FRAME_STEP_SEC = 1 / 30;

function readStep(key: string, options: readonly number[], fallback: number): number {
  try {
    const raw = window.sessionStorage?.getItem(key);
    const parsed = raw ? Number(raw) : NaN;
    if (options.includes(parsed)) return parsed;
  } catch {
    // Ignore storage access errors in restricted contexts.
  }
  return fallback;
}

function writeStep(key: string, value: number) {
  try {
    window.sessionStorage?.setItem(key, String(value));
  } catch {
    // Ignore storage access errors in restricted contexts.
  }
}

function nextInList(options: readonly number[], current: number): number {
  const index = options.indexOf(current);
  return options[(index + 1) % options.length];
}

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

function formatTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return "0:00";
  const total = Math.floor(seconds);
  const h = Math.floor(total / 3600);
  const mPart = Math.floor((total % 3600) / 60);
  const sPart = total % 60;
  const sStr = String(sPart).padStart(2, "0");
  if (h > 0) return `${h}:${String(mPart).padStart(2, "0")}:${sStr}`;
  return `${mPart}:${sStr}`;
}

export function usePlaybackRate(videoRef: React.RefObject<HTMLVideoElement | null>) {
  const [rate, setRate] = useState<number>(() => readPreferredRate());

  useEffect(() => {
    const el = videoRef.current;
    if (el && el.playbackRate !== rate) el.playbackRate = rate;
  }, [rate, videoRef]);

  const setExactRate = useCallback((next: number) => {
    writePreferredRate(next);
    setRate(next);
  }, []);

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

  return { rate, setExactRate, stepRate, syncRate, handleRateChange };
}

export function VideoPlayer({
  urls,
  name,
  label,
  initialPreload = "none",
  className,
  videoClassName,
  onAllFailed,
}: {
  urls: string[];
  name: string;
  label: string;
  initialPreload?: "none" | "metadata";
  className?: string;
  videoClassName?: string;
  onAllFailed?: (fallbackUrl: string) => void;
}) {
  const [failed, setFailed] = useState(false);
  const [preload, setPreload] = useState<"none" | "metadata">(initialPreload);
  const [candidateIndex, setCandidateIndex] = useState(0);
  const [loadedUrl, setLoadedUrl] = useState<string | null>(null);
  const [playing, setPlaying] = useState(false);
  const [currentTime, setCurrentTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [bufferedEnd, setBufferedEnd] = useState(0);
  const [muted, setMuted] = useState(false);
  const [volume, setVolume] = useState(1);
  const [loop, setLoop] = useState(false);
  const [fullscreen, setFullscreen] = useState(false);
  const [speedOpen, setSpeedOpen] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [arrowStep, setArrowStep] = useState<number>(() => readStep("orx:video-arrow-step", ARROW_SKIP_STEPS, 5));
  const [jlStep, setJlStep] = useState<number>(() => readStep("orx:video-jl-step", JL_SKIP_STEPS, 10));
  const [hoverRatio, setHoverRatio] = useState<number | null>(null);
  const [scrubbing, setScrubbing] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);

  const containerRef = useRef<HTMLSpanElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const scrubRef = useRef<HTMLSpanElement | null>(null);
  const mountedUrlsRef = useRef<string | null>(null);
  const { rate, setExactRate, stepRate, syncRate, handleRateChange } = usePlaybackRate(videoRef);

  const warmMetadata = useCallback(() => {
    setPreload((current) => (current === "none" ? "metadata" : current));
  }, []);

  const urlsKey = urls.join("\0");
  useEffect(() => {
    setFailed(false);
    setCandidateIndex(0);
    setLoadedUrl(null);
    setActionError(null);
    if (mountedUrlsRef.current !== null && mountedUrlsRef.current !== urlsKey) {
      const el = videoRef.current;
      if (el && el.networkState !== 0) el.load();
    }
    mountedUrlsRef.current = urlsKey;
  }, [urlsKey]);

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

  useEffect(() => {
    const onFsChange = () => {
      const active = document.fullscreenElement;
      setFullscreen(Boolean(active && (active === containerRef.current || active === videoRef.current)));
    };
    document.addEventListener("fullscreenchange", onFsChange);
    return () => document.removeEventListener("fullscreenchange", onFsChange);
  }, []);

  useEffect(() => {
    if (!speedOpen && !shortcutsOpen) return;
    const onOutside = (event: PointerEvent) => {
      if (containerRef.current && !containerRef.current.contains(event.target as Node)) {
        setSpeedOpen(false);
        setShortcutsOpen(false);
      }
    };
    document.addEventListener("pointerdown", onOutside);
    return () => document.removeEventListener("pointerdown", onOutside);
  }, [speedOpen, shortcutsOpen]);

  const fallbackUrl = loadedUrl ?? urls[Math.min(candidateIndex, urls.length - 1)] ?? urls[0];

  const reportActionError = useCallback((error: unknown) => {
    const message = error instanceof Error && error.message ? error.message : String(error);
    setActionError(message);
  }, []);

  const togglePlay = useCallback(() => {
    const el = videoRef.current;
    if (!el) return;
    warmMetadata();
    setActionError(null);
    if (el.paused) void el.play().catch(reportActionError);
    else el.pause();
  }, [warmMetadata, reportActionError]);

  const seekBy = useCallback((deltaSeconds: number) => {
    const el = videoRef.current;
    if (!el) return;
    const max = Number.isFinite(el.duration) ? el.duration : currentTime + Math.max(0, deltaSeconds);
    el.currentTime = Math.max(0, Math.min(max, el.currentTime + deltaSeconds));
  }, [currentTime]);

  const stepFrame = useCallback((direction: -1 | 1) => {
    const el = videoRef.current;
    if (!el) return;
    if (!el.paused) el.pause();
    seekBy(direction * FRAME_STEP_SEC);
  }, [seekBy]);

  const toggleMute = useCallback(() => {
    const el = videoRef.current;
    if (!el) return;
    el.muted = !el.muted;
    setMuted(el.muted);
  }, []);

  const toggleLoop = useCallback(() => {
    const el = videoRef.current;
    setLoop((prev) => {
      const next = !prev;
      if (el) el.loop = next;
      return next;
    });
  }, []);

  const togglePip = useCallback(() => {
    const el = videoRef.current;
    if (!el || typeof document === "undefined") return;
    setActionError(null);
    if (document.pictureInPictureElement === el) {
      void document.exitPictureInPicture?.().catch(reportActionError);
    } else if (document.pictureInPictureEnabled && typeof el.requestPictureInPicture === "function") {
      void el.requestPictureInPicture().catch(reportActionError);
    }
  }, [reportActionError]);

  const toggleFullscreen = useCallback(async () => {
    const container = containerRef.current;
    const el = videoRef.current as (HTMLVideoElement & { webkitEnterFullscreen?: () => void }) | null;
    if (!container || typeof document === "undefined") return;
    setActionError(null);
    if (document.fullscreenElement) {
      await document.exitFullscreen?.().catch(reportActionError);
      setFullscreen(false);
      return;
    }
    if (fullscreen) {
      setFullscreen(false);
      return;
    }
    if (typeof container.requestFullscreen === "function") {
      try {
        await container.requestFullscreen();
        setFullscreen(true);
        return;
      } catch {
        // Fall through to video element or viewport fullscreen.
      }
    }
    if (el && typeof el.requestFullscreen === "function") {
      try {
        await el.requestFullscreen();
        setFullscreen(true);
        return;
      } catch {
        // Fall through to webkit/viewport fullscreen.
      }
    }
    if (el && typeof el.webkitEnterFullscreen === "function") {
      el.webkitEnterFullscreen();
      return;
    }
    setFullscreen(true);
  }, [fullscreen, reportActionError]);

  const ratioFromPointer = useCallback((clientX: number) => {
    const bar = scrubRef.current;
    if (!bar) return 0;
    const rect = bar.getBoundingClientRect();
    if (rect.width <= 0) return 0;
    return Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
  }, []);

  const seekToRatio = useCallback((ratio: number) => {
    const el = videoRef.current;
    if (!el || !Number.isFinite(el.duration) || el.duration <= 0) return;
    el.currentTime = ratio * el.duration;
    setCurrentTime(el.currentTime);
  }, []);

  const updateBuffered = useCallback(() => {
    const el = videoRef.current;
    if (!el || !el.buffered || el.buffered.length === 0) return;
    setBufferedEnd(el.buffered.end(el.buffered.length - 1));
  }, []);

  if (failed || mediaUnavailable()) {
    if (onAllFailed && failed) onAllFailed(fallbackUrl);
    return (
      <span className="my-3 block text-sm text-subtext" role="status">
        {m.media_preview_this_browser_can_t_preview_this_media_format()}{" "}
        <a href={fallbackUrl} download={name}>{m.media_preview_download()} {ltr(name)}</a>
      </span>
    );
  }

  const playedPct = duration > 0 ? Math.min(100, (currentTime / duration) * 100) : 0;
  const bufferedPct = duration > 0 ? Math.min(100, (bufferedEnd / duration) * 100) : 0;
  const pipSupported = typeof document !== "undefined" && Boolean(document.pictureInPictureEnabled);

  return (
    <span
      ref={containerRef}
      tabIndex={0}
      className={
        fullscreen
          ? "group/video fixed inset-0 z-50 flex h-screen w-screen items-center justify-center bg-surface focus-visible:outline-2 focus-visible:outline-accent"
          : (className ??
            "group/video relative my-3 block rounded-sm border border-border bg-surface focus-visible:outline-2 focus-visible:outline-accent")
      }
      onMouseEnter={warmMetadata}
      onPointerEnter={warmMetadata}
      onFocus={warmMetadata}
      onKeyDown={(event) => {
        const target = event.target as HTMLElement | null;
        const isInteractive = Boolean(target?.closest("button, a, input, select, textarea"));
        const isInput = target?.tagName === "INPUT" || target?.tagName === "SELECT" || target?.tagName === "TEXTAREA";
        if (event.key === " " && isInteractive) return;
        if ((event.key === "ArrowLeft" || event.key === "ArrowRight") && isInput) return;
        if (event.key === " " || event.key === "k" || event.key === "K") {
          event.preventDefault();
          togglePlay();
        } else if (event.key === "ArrowLeft") {
          event.preventDefault();
          seekBy(-arrowStep);
        } else if (event.key === "ArrowRight") {
          event.preventDefault();
          seekBy(arrowStep);
        } else if (event.key === "j" || event.key === "J") {
          event.preventDefault();
          seekBy(-jlStep);
        } else if (event.key === "l" || event.key === "L") {
          event.preventDefault();
          seekBy(jlStep);
        } else if (event.key === ",") {
          event.preventDefault();
          stepFrame(-1);
        } else if (event.key === ".") {
          event.preventDefault();
          stepFrame(1);
        } else if (event.key === "[") {
          event.preventDefault();
          stepRate(-1);
        } else if (event.key === "]") {
          event.preventDefault();
          stepRate(1);
        } else if (event.key === "m" || event.key === "M") {
          event.preventDefault();
          toggleMute();
        } else if (event.key === "r" || event.key === "R") {
          event.preventDefault();
          toggleLoop();
        } else if (event.key === "p" || event.key === "P") {
          event.preventDefault();
          togglePip();
        } else if (event.key === "f" || event.key === "F") {
          event.preventDefault();
          void toggleFullscreen();
        } else if (event.key === "?") {
          event.preventDefault();
          setShortcutsOpen((open) => !open);
          setSpeedOpen(false);
        } else if (event.key === "Escape") {
          if (shortcutsOpen || speedOpen) {
            event.preventDefault();
            setShortcutsOpen(false);
            setSpeedOpen(false);
          } else if (fullscreen && !document.fullscreenElement) {
            event.preventDefault();
            setFullscreen(false);
          }
        }
      }}
    >
      <video
        ref={videoRef}
        className={
          fullscreen
            ? "block h-full w-full bg-surface object-contain"
            : (videoClassName ?? "block aspect-video max-h-120 w-full rounded-sm bg-surface object-contain")
        }
        aria-label={label || name}
        playsInline
        preload={preload}
        loop={loop}
        onClick={togglePlay}
        onDoubleClick={() => void toggleFullscreen()}
        onLoadedMetadata={() => {
          const el = videoRef.current;
          if (!el) return;
          if (el.currentSrc) setLoadedUrl(el.currentSrc);
          if (Number.isFinite(el.duration)) setDuration(el.duration);
          updateBuffered();
          syncRate();
        }}
        onDurationChange={() => {
          const el = videoRef.current;
          if (el && Number.isFinite(el.duration)) setDuration(el.duration);
        }}
        onTimeUpdate={() => {
          const el = videoRef.current;
          if (el && !scrubbing) setCurrentTime(el.currentTime);
        }}
        onProgress={updateBuffered}
        onVolumeChange={() => {
          const el = videoRef.current;
          if (!el) return;
          setMuted(el.muted || el.volume === 0);
          setVolume(el.volume);
        }}
        onRateChange={handleRateChange}
        onPlay={() => {
          const el = videoRef.current;
          activateVideo(el);
          setPlaying(true);
          syncRate();
        }}
        onPause={() => {
          releaseVideo(videoRef.current);
          setPlaying(false);
        }}
        onEnded={() => {
          releaseVideo(videoRef.current);
          setPlaying(false);
        }}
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

      {actionError && (
        <span
          role="alert"
          className="absolute top-2 left-2 z-20 rounded-sm border border-border bg-surface/95 px-2 py-1 text-xs text-text shadow-sm"
        >
          {actionError}
        </span>
      )}

      {!playing && (
        <button
          type="button"
          aria-label={m.media_preview_play()}
          onClick={togglePlay}
          className="absolute top-1/2 left-1/2 z-10 flex size-12 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full border border-border bg-surface/90 text-text shadow-md backdrop-blur-xs transition-transform hover:scale-105 hover:bg-surface focus-visible:outline-2 focus-visible:outline-accent"
        >
          <Play size={20} className="translate-x-0.5" />
        </button>
      )}

      <span
        role="group"
        aria-label={label || name}
        onClick={(event) => event.stopPropagation()}
        className={`absolute inset-x-0 bottom-0 z-10 flex flex-col gap-1.5 border-t border-border/70 bg-surface/90 px-2.5 pt-2 pb-1.5 text-text backdrop-blur-xs transition-opacity ${
          playing
            ? "opacity-0 group-hover/video:opacity-100 group-focus-within/video:opacity-100"
            : "opacity-100"
        }`}
      >
        <span
          ref={scrubRef}
          role="slider"
          tabIndex={0}
          aria-label={m.media_preview_seek()}
          aria-valuemin={0}
          aria-valuemax={Math.round(duration)}
          aria-valuenow={Math.round(currentTime)}
          onPointerMove={(event) => {
            const ratio = ratioFromPointer(event.clientX);
            setHoverRatio(ratio);
            if (scrubbing) seekToRatio(ratio);
          }}
          onPointerLeave={() => setHoverRatio(null)}
          onPointerDown={(event) => {
            event.preventDefault();
            (event.currentTarget as HTMLSpanElement).setPointerCapture?.(event.pointerId);
            setScrubbing(true);
            seekToRatio(ratioFromPointer(event.clientX));
          }}
          onPointerUp={(event) => {
            if (!scrubbing) return;
            setScrubbing(false);
            seekToRatio(ratioFromPointer(event.clientX));
          }}
          className="relative flex h-3 w-full cursor-pointer items-center"
        >
          {hoverRatio !== null && duration > 0 && (
            <span
              style={{ left: `${hoverRatio * 100}%` }}
              className="pointer-events-none absolute -top-6 -translate-x-1/2 rounded-sm border border-border bg-surface px-1.5 py-0.5 font-mono text-xs text-text shadow-xs"
            >
              {formatTime(hoverRatio * duration)}
            </span>
          )}
          <span className="relative h-1 w-full overflow-hidden rounded-full bg-border">
            <span
              style={{ width: `${bufferedPct}%` }}
              className="absolute inset-y-0 left-0 bg-muted/40"
            />
            <span
              style={{ width: `${playedPct}%` }}
              className="absolute inset-y-0 left-0 bg-accent"
            />
          </span>
        </span>

        <span className="flex items-center justify-between gap-2 text-xs">
          <span className="flex items-center gap-1">
            <button
              type="button"
              aria-label={playing ? m.media_preview_pause() : m.media_preview_play()}
              title={playing ? m.media_preview_pause() : m.media_preview_play()}
              onClick={togglePlay}
              className="flex size-6 items-center justify-center rounded-sm text-text hover:bg-background/80"
            >
              {playing ? <Pause size={14} /> : <Play size={14} />}
            </button>
            <button
              type="button"
              aria-label={m.media_preview_prev_frame()}
              title={`${m.media_preview_prev_frame()} (,)`}
              onClick={() => stepFrame(-1)}
              className="flex size-6 items-center justify-center rounded-sm text-subtext hover:bg-background/80 hover:text-text"
            >
              <ChevronLeft size={14} />
            </button>
            <button
              type="button"
              aria-label={m.media_preview_next_frame()}
              title={`${m.media_preview_next_frame()} (.)`}
              onClick={() => stepFrame(1)}
              className="flex size-6 items-center justify-center rounded-sm text-subtext hover:bg-background/80 hover:text-text"
            >
              <ChevronRight size={14} />
            </button>
            <button
              type="button"
              aria-label={muted ? m.media_preview_unmute() : m.media_preview_mute()}
              title={muted ? m.media_preview_unmute() : m.media_preview_mute()}
              onClick={toggleMute}
              className="flex size-6 items-center justify-center rounded-sm text-subtext hover:bg-background/80 hover:text-text"
            >
              {muted ? <VolumeX size={14} /> : <Volume2 size={14} />}
            </button>
            <input
              type="range"
              min={0}
              max={1}
              step={0.05}
              value={muted ? 0 : volume}
              aria-label={m.media_preview_mute()}
              onChange={(event) => {
                const next = Number(event.target.value);
                const el = videoRef.current;
                if (el) {
                  el.volume = next;
                  el.muted = next === 0;
                }
                setVolume(next);
                setMuted(next === 0);
              }}
              className="hidden h-1 w-14 cursor-pointer accent-accent sm:block"
            />
            <span className="ml-1 font-mono text-xs text-subtext tabular-nums">
              {formatTime(currentTime)} / {formatTime(duration)}
            </span>
          </span>

          <span className="relative flex items-center gap-1">
            {shortcutsOpen && (
              <span
                role="dialog"
                aria-label={m.media_preview_shortcuts()}
                className="absolute right-0 bottom-8 z-20 w-64 rounded-sm border border-border bg-surface p-2.5 text-xs text-text shadow-md"
              >
                <span className="mb-1.5 block font-medium text-text">{m.media_preview_shortcuts()}</span>
                <span className="grid grid-cols-[1fr_auto] items-center gap-x-3 gap-y-1.5 text-subtext">
                  <span>{m.media_preview_play()} / {m.media_preview_pause()}</span>
                  <kbd className="rounded-sm border border-border bg-background px-1 font-mono text-text">Space / K</kbd>
                  <button
                    type="button"
                    aria-label={`← / → ${m.media_preview_skip_step({ sec: String(arrowStep) })}`}
                    onClick={() => {
                      const next = nextInList(ARROW_SKIP_STEPS, arrowStep);
                      setArrowStep(next);
                      writeStep("orx:video-arrow-step", next);
                    }}
                    className="flex items-center gap-1 text-left text-subtext hover:text-text"
                  >
                    <span>{m.media_preview_skip_step({ sec: String(arrowStep) })}</span>
                    <span className="rounded-sm border border-border bg-background px-1 font-mono text-accent">{arrowStep}s</span>
                  </button>
                  <kbd className="rounded-sm border border-border bg-background px-1 font-mono text-text">← / →</kbd>
                  <button
                    type="button"
                    aria-label={`J / L ${m.media_preview_skip_step({ sec: String(jlStep) })}`}
                    onClick={() => {
                      const next = nextInList(JL_SKIP_STEPS, jlStep);
                      setJlStep(next);
                      writeStep("orx:video-jl-step", next);
                    }}
                    className="flex items-center gap-1 text-left text-subtext hover:text-text"
                  >
                    <span>{m.media_preview_skip_step({ sec: String(jlStep) })}</span>
                    <span className="rounded-sm border border-border bg-background px-1 font-mono text-accent">{jlStep}s</span>
                  </button>
                  <kbd className="rounded-sm border border-border bg-background px-1 font-mono text-text">J / L</kbd>
                  <span>{m.media_preview_prev_frame()} / {m.media_preview_next_frame()}</span>
                  <kbd className="rounded-sm border border-border bg-background px-1 font-mono text-text">, / .</kbd>
                  <span>{m.media_preview_speed()}</span>
                  <kbd className="rounded-sm border border-border bg-background px-1 font-mono text-text">[ / ]</kbd>
                  <span>{m.media_preview_mute()}</span>
                  <kbd className="rounded-sm border border-border bg-background px-1 font-mono text-text">M</kbd>
                  <span>{m.media_preview_loop()}</span>
                  <kbd className="rounded-sm border border-border bg-background px-1 font-mono text-text">R</kbd>
                  <span>{m.media_preview_fullscreen()}</span>
                  <kbd className="rounded-sm border border-border bg-background px-1 font-mono text-text">F</kbd>
                </span>
              </span>
            )}
            <span className="relative">
              {speedOpen && (
                <span className="absolute bottom-8 left-1/2 z-20 flex -translate-x-1/2 flex-col rounded-sm border border-border bg-surface py-1 shadow-md">
                  {PLAYBACK_RATES.map((option) => (
                    <button
                      key={option}
                      type="button"
                      onClick={() => {
                        setExactRate(option);
                        setSpeedOpen(false);
                      }}
                      className={`px-2.5 py-1 text-left font-mono text-xs hover:bg-background/80 ${
                        option === rate ? "font-semibold text-accent" : "text-text"
                      }`}
                    >
                      {option}×
                    </button>
                  ))}
                </span>
              )}
              <button
                type="button"
                aria-label={m.media_preview_playback_speed({ rate: String(rate) })}
                title={m.media_preview_playback_speed_hint()}
                onClick={(event) => {
                  if (event.shiftKey) {
                    stepRate(-1);
                  } else {
                    setShortcutsOpen(false);
                    setSpeedOpen((open) => !open);
                  }
                }}
                className={`rounded-sm border border-border px-1.5 py-0.5 font-mono text-xs font-medium hover:bg-background/80 ${
                  rate === 1 ? "text-subtext" : "text-accent"
                }`}
              >
                {rate}×
              </button>
            </span>
            <button
              type="button"
              aria-label={m.media_preview_loop()}
              aria-pressed={loop}
              title={`${m.media_preview_loop()} (R)`}
              onClick={toggleLoop}
              className={`flex size-6 items-center justify-center rounded-sm hover:bg-background/80 ${
                loop ? "text-accent" : "text-subtext hover:text-text"
              }`}
            >
              <Repeat size={13} />
            </button>
            {pipSupported && (
              <button
                type="button"
                aria-label={m.media_preview_pip()}
                title={`${m.media_preview_pip()} (P)`}
                onClick={togglePip}
                className="flex size-6 items-center justify-center rounded-sm text-subtext hover:bg-background/80 hover:text-text"
              >
                <PictureInPicture2 size={13} />
              </button>
            )}
            <a
              href={fallbackUrl}
              download={name}
              aria-label={`${m.media_preview_download()} ${name}`}
              title={`${m.media_preview_download()} ${name}`}
              className="flex size-6 items-center justify-center rounded-sm text-subtext hover:bg-background/80 hover:text-text"
            >
              <Download size={13} />
            </a>
            <button
              type="button"
              aria-label={m.media_preview_shortcuts()}
              aria-expanded={shortcutsOpen}
              title={`${m.media_preview_shortcuts()} (?)`}
              onClick={() => {
                setSpeedOpen(false);
                setShortcutsOpen((open) => !open);
              }}
              className={`flex size-6 items-center justify-center rounded-sm hover:bg-background/80 ${
                shortcutsOpen ? "text-accent" : "text-subtext hover:text-text"
              }`}
            >
              <Keyboard size={13} />
            </button>
            <button
              type="button"
              aria-label={fullscreen ? m.media_preview_exit_fullscreen() : m.media_preview_fullscreen()}
              title={`${fullscreen ? m.media_preview_exit_fullscreen() : m.media_preview_fullscreen()} (F)`}
              onClick={toggleFullscreen}
              className="flex size-6 items-center justify-center rounded-sm text-subtext hover:bg-background/80 hover:text-text"
            >
              {fullscreen ? <Minimize2 size={13} /> : <Maximize2 size={13} />}
            </button>
          </span>
        </span>
      </span>
    </span>
  );
}

export function InlineVideo({ urls, name, label }: { urls: string[]; name: string; label: string }) {
  return <VideoPlayer urls={urls} name={name} label={label} />;
}