import "./styles/app.css";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { LucideProvider } from "lucide-react";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { RouterProvider } from "react-router";
import { createTransport } from "./api/browser";
import { createApi } from "./api/client";
import { NetworkError } from "./api/http";
import { ApiContext, keys } from "./api/queries";
import { router } from "./app/router";
import { LiveRegion, ToastHost } from "./components/Overlays";
import { ConfirmIdentityHost } from "./features/auth/ConfirmIdentity";
import { registerServiceWorker } from "./pwa/register";
import { syncAppearance } from "./state/prefs";
import { askReauth, settleReauth } from "./state/reauth";

syncAppearance();

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      // Offline answers come from the connection strip, not from a query retrying for 30s.
      retry: (count, error) => !(error instanceof NetworkError) && count < 2,
      refetchOnWindowFocus: false,
    },
  },
});

const api = createApi(await createTransport(), {
  onUnauthorized: () => {
    queryClient.setQueryData(keys.me, null);
    settleReauth(false);
  },
  reauthenticate: askReauth,
});

registerServiceWorker(router);

const root = document.getElementById("root");
if (!root) throw new Error("index.html has no #root");

createRoot(root).render(
  <StrictMode>
    <ApiContext value={api}>
      <QueryClientProvider client={queryClient}>
        <LucideProvider strokeWidth={1.75}>
          <RouterProvider router={router} />
          <ToastHost />
          <ConfirmIdentityHost />
          <LiveRegion />
        </LucideProvider>
      </QueryClientProvider>
    </ApiContext>
  </StrictMode>,
);
