import { LoaderCircle } from "lucide-react";

/** The 16px spinner of pending buttons. */
export function Spinner({ label }: { label?: string }) {
  return (
    <LoaderCircle
      size={16}
      strokeWidth={2}
      className="animate-spin motion-reduce:animate-[spin_1.5s_linear_infinite]"
      aria-label={label}
      aria-hidden={label ? undefined : true}
    />
  );
}
