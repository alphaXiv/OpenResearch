import type { AccountFailureKind } from "./api.gen";

export class FileChangedError extends Error {
  readonly currentVersion: string | null;
  readonly exists: boolean;

  constructor(
    message: string,
    currentVersion: string | null,
    exists: boolean,
  ) {
    super(message);
    this.name = "FileChangedError";
    this.currentVersion = currentVersion;
    this.exists = exists;
  }
}

export class RejectedResponseError extends Error {}

export class UnconfirmedSendError extends Error {}

export class LookTooSoonError extends RejectedResponseError {
  constructor(message: string, readonly notBefore: number) {
    super(message);
  }
}

export class UnlistedError extends RejectedResponseError {
  constructor(message: string, readonly code: string) {
    super(message);
  }
}

export class FieldErrors extends RejectedResponseError {
  constructor(message: string, readonly fields: Record<string, string[]>) {
    super(message);
  }
}

export class OpenResearchAccountError extends Error {
  constructor(public kind: AccountFailureKind, public apiUrl: string, public status: number | null) { super(kind); }
}

export class AlphaXivNotConnectedError extends Error {}
