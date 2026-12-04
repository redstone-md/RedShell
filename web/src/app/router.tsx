import { createBrowserRouter, Navigate } from "react-router";
import { SignIn } from "../features/auth/SignIn";
import { AppLayout, Home } from "./AppLayout";

/**
 * Routes. The inbox and sign-in are in the main chunk; everything else loads on first visit,
 * the terminal (xterm.js) above all.
 */
export const router = createBrowserRouter([
  { path: "/signin", element: <SignIn /> },
  { path: "/setup", lazy: async () => ({ Component: (await import("../features/auth/Setup")).Setup }) },
  {
    element: <AppLayout />,
    children: [
      { index: true, element: <Home /> },
      { path: "s/:id", lazy: async () => ({ Component: (await import("../features/session/SessionView")).SessionView }) },
      { path: "pair", lazy: async () => ({ Component: (await import("../features/auth/Pair")).Pair }) },
      {
        path: "settings",
        lazy: async () => ({ Component: (await import("../features/settings/Settings")).Settings }),
      },
      {
        path: "settings/passkeys",
        lazy: async () => ({ Component: (await import("../features/settings/Passkeys")).Passkeys }),
      },
      {
        path: "settings/password",
        lazy: async () => ({ Component: (await import("../features/settings/Password")).Password }),
      },
      {
        path: "settings/devices",
        lazy: async () => ({ Component: (await import("../features/settings/Devices")).Devices }),
      },
      {
        path: "settings/devices/:kind/:id",
        lazy: async () => ({ Component: (await import("../features/settings/Devices")).DeviceDetail }),
      },
      {
        path: "settings/notifications",
        lazy: async () => ({ Component: (await import("../features/settings/Notifications")).Notifications }),
      },
      { path: "hosts", lazy: async () => ({ Component: (await import("../features/hosts/Hosts")).Hosts }) },
      { path: "hosts/new", lazy: async () => ({ Component: (await import("../features/hosts/HostDetail")).NewHost }) },
      { path: "hosts/:name", lazy: async () => ({ Component: (await import("../features/hosts/HostDetail")).HostDetail }) },
    ],
  },
  { path: "*", element: <Navigate to="/" replace /> },
]);
