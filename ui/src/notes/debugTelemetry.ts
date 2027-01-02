export type NotesTelemetryKind =
  | "console.error"
  | "window.error"
  | "unhandledrejection"
  | "http.error"
  | "sse.disconnect"
  | "editor.crash";

export interface NotesTelemetryEntry {
  ts: number;
  kind: NotesTelemetryKind;
  message: string;
  detail?: string;
}

export interface NotesDebugProvenance {
  route?: string;
  noteId?: string;
  componentId?: string;
  blockId?: string;
  container?: string;
  error?: string;
  componentStack?: string;
  maxBytes?: number;
}

const MAX_TELEMETRY_SLOTS = 20;
const MAX_FIELD_CHARS = 240;
const DEFAULT_MAX_PAYLOAD_BYTES = 9_600;
const DATA_URI_BASE64_RE = /data:[a-z0-9.+-]+\/[a-z0-9.+-]+;base64,[A-Za-z0-9+/=]{16,}/gi;
const LONG_BASE64_RE = /[A-Za-z0-9+/]{120,}={0,2}/g;
const SECRET_TOKEN_RE =
  /\b(?:Bearer\s+[A-Za-z0-9._~+/=-]{8,}|sk-[A-Za-z0-9_-]{12,}|gh[pousr]_[A-Za-z0-9]{12,}|hf_[A-Za-z0-9]{12,}|AIza[A-Za-z0-9_-]{20,})\b/g;
const QUERY_SECRET_RE = /([?&](?:token|auth|api_?key|key|secret|password|sig|signature)=)[^&\s]+/gi;

const ringBuffer: NotesTelemetryEntry[] = [];
let installed = false;

export function sanitizeTelemetryText(raw: unknown, maxChars = MAX_FIELD_CHARS): string {
  let text: string;
  if (raw instanceof Error) {
    text = raw.message ? `${raw.name}: ${raw.message}` : raw.name;
  } else if (typeof raw === "string") {
    text = raw;
  } else if (typeof raw === "number" || typeof raw === "boolean") {
    text = String(raw);
  } else if (raw === null || raw === undefined) {
    text = "";
  } else {
    try {
      text = JSON.stringify(raw);
    } catch {
      text = "[unserializable]";
    }
  }
  const cleaned = text
    .replace(DATA_URI_BASE64_RE, "[base64-omitted]")
    .replace(SECRET_TOKEN_RE, "[redacted]")
    .replace(QUERY_SECRET_RE, "$1[redacted]")
    .replace(LONG_BASE64_RE, "[blob-omitted]")
    .replace(/\s+/g, " ")
    .trim();
  if (cleaned.length <= maxChars) return cleaned;
  return `${cleaned.slice(0, Math.max(0, maxChars - 1))}…`;
}

export function recordNotesTelemetryEvent(
  kind: NotesTelemetryKind,
  message: unknown,
  detail?: unknown,
): NotesTelemetryEntry {
  const entry: NotesTelemetryEntry = {
    ts: Date.now(),
    kind,
    message: sanitizeTelemetryText(message, MAX_FIELD_CHARS) || kind,
    ...(detail !== undefined ? { detail: sanitizeTelemetryText(detail, 180) } : {}),
  };
  ringBuffer.push(entry);
  if (ringBuffer.length > MAX_TELEMETRY_SLOTS) {
    ringBuffer.splice(0, ringBuffer.length - MAX_TELEMETRY_SLOTS);
  }
  return entry;
}

export function recordHttpFailure(url: string, status: number, method = "GET"): void {
  if (status < 400) return;
  recordNotesTelemetryEvent("http.error", `${method.toUpperCase()} ${status} ${sanitizeTelemetryText(url, 160)}`);
}

export function recordSseDisconnect(url: string, detail?: string): void {
  recordNotesTelemetryEvent("sse.disconnect", sanitizeTelemetryText(url, 160), detail);
}

export function getNotesTelemetrySnapshot(): readonly NotesTelemetryEntry[] {
  return [...ringBuffer];
}

export function clearNotesTelemetry(): void {
  ringBuffer.length = 0;
}

function requestUrlString(input: RequestInfo | URL): string {
  if (typeof input === "string") return input;
  if (input instanceof URL) return input.href;
  return input.url;
}

function requestMethodString(input: RequestInfo | URL, init?: RequestInit): string {
  if (init?.method) return init.method;
  if (typeof input === "object" && "method" in input && typeof input.method === "string") {
    return input.method;
  }
  return "GET";
}

export function installNotesDebugTelemetry(): () => void {
  if (installed || typeof window === "undefined") {
    return () => {};
  }
  installed = true;

  const origConsoleError = console.error;
  console.error = (...args: unknown[]) => {
    const joined = args.map((arg) => sanitizeTelemetryText(arg, 140)).filter(Boolean).join(" ");
    if (joined) recordNotesTelemetryEvent("console.error", joined);
    Reflect.apply(origConsoleError, console, args);
  };

  const onWindowError = (event: ErrorEvent) => {
    const loc = event.filename ? `${event.filename}:${event.lineno}:${event.colno}` : undefined;
    recordNotesTelemetryEvent("window.error", event.error ?? event.message, loc);
  };

  const onRejection = (event: PromiseRejectionEvent) => {
    recordNotesTelemetryEvent("unhandledrejection", event.reason);
  };

  const origFetch = typeof window.fetch === "function" ? window.fetch.bind(window) : null;
  if (origFetch) {
    window.fetch = (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = requestUrlString(input);
      const method = requestMethodString(input, init);
      return origFetch(input, init).then(
        (response) => {
          if (response.status >= 400) recordHttpFailure(url, response.status, method);
          return response;
        },
        (error: unknown) => {
          if (!(error instanceof DOMException && error.name === "AbortError")) {
            recordNotesTelemetryEvent("http.error", `${method.toUpperCase()} network-error ${sanitizeTelemetryText(url, 140)}`, error);
          }
          throw error;
        },
      );
    };
  }

  window.addEventListener("error", onWindowError);
  window.addEventListener("unhandledrejection", onRejection);

  return () => {
    if (!installed) return;
    installed = false;
    console.error = origConsoleError;
    if (origFetch) window.fetch = origFetch;
    window.removeEventListener("error", onWindowError);
    window.removeEventListener("unhandledrejection", onRejection);
  };
}

export function currentRouteProvenance(): string {
  if (typeof window === "undefined") return "";
  return sanitizeTelemetryText(`${window.location.pathname}${window.location.search}`, 160);
}

export function measureElementSize(el: HTMLElement | null | undefined): string {
  if (el) {
    const rect = el.getBoundingClientRect();
    if (rect.width > 0 && rect.height > 0) {
      return `${Math.round(rect.width)}x${Math.round(rect.height)}`;
    }
  }
  if (typeof window !== "undefined") {
    return `${window.innerWidth}x${window.innerHeight}`;
  }
  return "";
}

export function capTelemetryPayload(text: string, maxBytes = DEFAULT_MAX_PAYLOAD_BYTES): string {
  const sanitized = text
    .replace(DATA_URI_BASE64_RE, "[base64-omitted]")
    .replace(SECRET_TOKEN_RE, "[redacted]")
    .replace(QUERY_SECRET_RE, "$1[redacted]");
  if (sanitized.length <= maxBytes) return sanitized;
  return `${sanitized.slice(0, Math.max(0, maxBytes - 18))}\n[truncated <10KB]`;
}

export function formatDebugProvenance(ctx: NotesDebugProvenance): string {
  const parts: string[] = [];
  const route = ctx.route ?? currentRouteProvenance();
  if (route) parts.push(`route=${sanitizeTelemetryText(route, 140)}`);
  if (ctx.noteId) parts.push(`noteId=${sanitizeTelemetryText(ctx.noteId, 80)}`);
  if (ctx.componentId) parts.push(`componentId=${sanitizeTelemetryText(ctx.componentId, 80)}`);
  if (ctx.blockId) parts.push(`blockId=${sanitizeTelemetryText(ctx.blockId, 80)}`);
  if (ctx.container) parts.push(`container=${sanitizeTelemetryText(ctx.container, 40)}`);

  const lines: string[] = [];
  if (parts.length > 0) lines.push(`provenance: ${parts.join(" | ")}`);
  if (ctx.error) lines.push(`error: ${sanitizeTelemetryText(ctx.error, 260)}`);
  if (ctx.componentStack) {
    const compactStack = ctx.componentStack
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean)
      .slice(0, 5)
      .join(" <- ");
    if (compactStack) lines.push(`stack: ${sanitizeTelemetryText(compactStack, 320)}`);
  }

  const recent = ringBuffer.slice(-6);
  if (recent.length > 0) {
    lines.push("recentErrors:");
    for (const item of recent) {
      const iso = new Date(item.ts).toISOString().slice(11, 19);
      const suffix = item.detail ? ` (${item.detail})` : "";
      lines.push(`- [${iso}] ${item.kind}: ${item.message}${suffix}`);
    }
  }
  return capTelemetryPayload(lines.join("\n"), ctx.maxBytes ?? DEFAULT_MAX_PAYLOAD_BYTES);
}
