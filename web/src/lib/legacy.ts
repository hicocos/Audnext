import { identityScope } from "./api";
import type { Identity } from "./types";

export async function retireLegacyPlayback(): Promise<void> {
  if (navigator.serviceWorker) {
    try {
      const registrations = await navigator.serviceWorker.getRegistrations();
      await Promise.allSettled(
        registrations
          .filter(
            (registration) =>
              new URL(registration.scope).pathname === "/" &&
              [registration.active, registration.waiting, registration.installing].some(
                (worker) => worker && new URL(worker.scriptURL).pathname === "/sw.js",
              ),
          )
          .map((registration) => registration.update()),
      );
    } catch {
      /* ignore */
    }
  }
  if (window.caches) {
    try {
      const names = await caches.keys();
      await Promise.allSettled(
        names.filter((name) => name.startsWith("audiobook-shell:")).map((name) => caches.delete(name)),
      );
    } catch {
      /* ignore */
    }
  }
  try {
    indexedDB.deleteDatabase("audiobook-offline");
  } catch {
    /* ignore */
  }
}

export function legacyProgress(identity: Identity): object[] {
  const prefix = `audiobook:${identityScope(identity)}:`;
  const onlinePrefix = `audnext:playback:${identityScope(identity)}:branch:`;
  const records: object[] = [];
  for (const key of Object.keys(localStorage)) {
    if (!key.startsWith(prefix) && !key.startsWith(onlinePrefix)) continue;
    const suffix = key.startsWith(onlinePrefix) ? "branch:" : key.slice(prefix.length);
    if (!suffix.startsWith("branch:") && !suffix.startsWith("offline-position:")) continue;
    try {
      const saved = JSON.parse(localStorage.getItem(key) ?? "null");
      if (suffix.startsWith("branch:")) {
        if (saved && (saved.queued?.length || saved.conflict)) records.push(saved);
      } else if (saved && Number.isFinite(saved.book_ms)) {
        const [, media_version_id, branch_id] = suffix.split(":");
        records.push({ kind: "offline_position", media_version_id, branch_id, position: saved });
      }
    } catch {
      /* ignore damaged draft */
    }
  }
  return records;
}

export function exportDrafts(records: object[]): void {
  const url = URL.createObjectURL(new Blob([JSON.stringify(records, null, 2)], { type: "application/json" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = "audiobook-progress-drafts.json";
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}
