import { isCancelledError } from "@tanstack/react-query";

/** `.catch(logged("agent refresh"))`: for background work whose failure only a developer can act on. */
export const logged = (what: string) => (error: unknown) => {
  if (isCancelledError(error) || (error instanceof DOMException && error.name === "AbortError")) return;
  console.error(`${what} failed`, error);
};
