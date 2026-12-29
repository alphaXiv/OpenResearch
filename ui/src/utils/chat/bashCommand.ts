export const BASH_PREFIX = "!";

export function bashCommand(draft: string): string | null {
  if (!draft.startsWith(BASH_PREFIX)) return null;
  return draft.slice(BASH_PREFIX.length).trim();
}

export function withoutBashPrefix(draft: string): string {
  return draft.startsWith(BASH_PREFIX) ? draft.slice(BASH_PREFIX.length) : draft;
}
