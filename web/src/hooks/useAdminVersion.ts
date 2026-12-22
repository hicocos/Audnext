import { createContext } from "react";
import { useAccountData } from "./useAccountData";
import { useVisibleRefresh } from "./useVisibleRefresh";
import type { ServerVersion } from "@/lib/serverVersion";

// One account-scoped snapshot for the overview, sidebar and mobile navigation.
// Reading the snapshot never sends an outbound request to GitHub.
export function useAdminVersion(admin: boolean) {
  const version = useAccountData<ServerVersion>(admin ? "/admin/version" : null);
  const pending = version.data?.status === "checking" && !version.error;
  useVisibleRefresh(admin, () => {
    if (!version.loading) version.reload();
  }, pending ? 2000 : 10 * 60_000, { onFocus: true, minInterval: 60_000 });
  return version;
}

export const AdminVersionContext = createContext<ReturnType<typeof useAdminVersion> | null>(null);
