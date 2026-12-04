/**
 * The user called it off: closed the system passkey sheet, or "Confirm it's you" without
 * confirming. That is their decision, not an error, so nothing says it failed.
 */
export function isUserCancel(error: unknown): boolean {
  return error instanceof Error && (error.name === "NotAllowedError" || error.name === "AbortError");
}
