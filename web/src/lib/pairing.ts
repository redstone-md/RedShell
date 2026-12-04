export const CODE_LENGTH = 6;

/** The letters a pairing code is made of: no 0, 1, I, L or O, which read alike. */
const NOT_IN_CODES = /[^2-9A-HJKMNP-Z]/g;

/** "kx74m" → "KX7-4M": uppercase, the code's letters only, a dash after the third. */
export function formatCode(input: string): string {
  const raw = input.toUpperCase().replace(NOT_IN_CODES, "").slice(0, CODE_LENGTH);
  return raw.length > 3 ? `${raw.slice(0, 3)}-${raw.slice(3)}` : raw;
}
