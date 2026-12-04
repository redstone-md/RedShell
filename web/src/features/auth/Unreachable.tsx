import { WifiOff } from "lucide-react";
import { useApi } from "../../api/queries";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";

/** The server could not be reached at all: say so, and offer a retry instead of the form. */
export function Unreachable({ onRetry, pending = false }: { onRetry: () => void; pending?: boolean }) {
  const api = useApi();
  return (
    <div className="flex min-h-dvh flex-col justify-center pt-safe pb-safe">
      <EmptyState heading="h1" icon={<WifiOff />} title={`Can't reach ${api.host}`} body="Check that you're on your tailnet or network.">
        <Button onClick={onRetry} pending={pending}>
          Retry
        </Button>
      </EmptyState>
    </div>
  );
}
