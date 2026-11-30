/** An object's keys under its own type; only for a value built to that type, which carries no others. */
export function keysOf<T extends object>(value: T): (keyof T)[] {
  // oxlint-disable-next-line typescript/no-unsafe-type-assertion -- Object.keys returns string[] because a wider value may carry more keys; callers pass exact ones.
  return Object.keys(value) as (keyof T)[];
}

/** What a window event carries, for a guard to check. */
export function eventDetail(event: Event): unknown {
  return event instanceof CustomEvent ? event.detail : undefined;
}

/** A response that succeeded but whose body is not the shape the page reads. */
export class UnexpectedBodyError extends Error {
  constructor(route: string, body: unknown) {
    super(`${route} answered with an unexpected body: ${JSON.stringify(body)}`);
    this.name = "UnexpectedBodyError";
  }
}
