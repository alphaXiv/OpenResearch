import { isCancelledError } from "@tanstack/react-query";

/** `.catch(logged("agent refresh"))`: for background work whose failure only a developer can act on. */
export const logged = (what: string, level: "error" | "debug" = "error") => (error: unknown) => {
  if (isCancelledError(error) || (error instanceof DOMException && error.name === "AbortError")) return;
  console[level](`${what} failed`, error);
};

/** `promise.then(settle, settle)`: waits for a promise whose failure is already reported where it happens. */
export const settle = () => {};
