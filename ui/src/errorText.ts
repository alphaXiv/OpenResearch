/** An error's message, or the thrown value as text when it isn't an Error. */
export const errorText = (error: unknown) => error instanceof Error ? error.message : String(error);
