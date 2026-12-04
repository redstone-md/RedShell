import { useApi } from "../../api/queries";
import { Button } from "../../components/Button";

/** The server could not be reached at all: say so, and offer a retry instead of the form. */
export function Unreachable({ onRetry, pending = false }: { onRetry: () => void; pending?: boolean }) {
  const api = useApi();
  return (
    <div className="flex min-h-dvh flex-col items-center justify-center gap-6 px-6 pt-safe pb-safe text-center">
      <p className="max-w-[22rem] text-body text-muted-foreground">
        Can't reach <span className="font-mono text-foreground">{api.host}</span>. Check that you're on your tailnet or
        network.
      </p>
      <Button onClick={onRetry} pending={pending}>
        Retry
      </Button>
    </div>
  );
}
