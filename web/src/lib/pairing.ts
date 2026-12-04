export const CODE_LENGTH = 6;

/** "kx74m" → "KX7-4M": uppercase, letters and digits only, a dash after the third. */
export function formatCode(input: string): string {
  const raw = input.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, CODE_LENGTH);
  return raw.length > 3 ? `${raw.slice(0, 3)}-${raw.slice(3)}` : raw;
}
