/** The passkey mark (a person with a key), drawn on Lucide's 24px grid in `currentColor`. */
export function PasskeyIcon({ size = 20 }: { size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.75}
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden
    >
      <circle cx="9" cy="7" r="4" />
      <path d="M2 21v-1.5A5.5 5.5 0 0 1 7.5 14h3a5.5 5.5 0 0 1 2.5.6" />
      <circle cx="18.5" cy="10.5" r="2.5" />
      <path d="M18.5 13v8M18.5 18h2M18.5 15.5h1.5" />
    </svg>
  );
}
