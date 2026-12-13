import { identityScope } from "./api.ts";
import { UUID_RE } from "./format.ts";
import type { Identity } from "./types";

export interface DownloadRecord {
  item_id: string;
  version: string;
  title: string;
  index: number;
  time: number;
}

function storageKey(user: Identity) {
  return "audnext:download-requests:" + identityScope(user);
}

export function downloadRecords(user: Identity): DownloadRecord[] {
  try {
    const items: unknown = JSON.parse(sessionStorage.getItem(storageKey(user)) || "[]");
    return Array.isArray(items)
      ? items
          .filter(
            (item) =>
              item &&
              UUID_RE.test(item.item_id) &&
              UUID_RE.test(item.version) &&
              typeof item.title === "string" &&
              Number.isSafeInteger(item.time) &&
              item.time > 0 &&
              item.time <= 8.64e15 &&
              Number.isSafeInteger(item.index) &&
              item.index >= 0,
          )
          .slice(0, 30)
      : [];
  } catch {
    return [];
  }
}

export function rememberDownload(user: Identity, record?: DownloadRecord) {
  try {
    if (!record) {
      sessionStorage.removeItem(storageKey(user));
      return;
    }
    const items = downloadRecords(user).filter(
      (row) => !(row.version === record.version && row.index === record.index),
    );
    sessionStorage.setItem(storageKey(user), JSON.stringify([record, ...items].slice(0, 30)));
  } catch {
    /* The browser may disable session storage. */
  }
}

export function forgetDownload(user: Identity, record: DownloadRecord) {
  // A re-download in this tab is a newer request, even for the same track.
  const remaining = downloadRecords(user).filter(
    (row) => row.time !== record.time || row.version !== record.version || row.index !== record.index,
  );
  if (remaining.length) sessionStorage.setItem(storageKey(user), JSON.stringify(remaining));
  else sessionStorage.removeItem(storageKey(user));
  return remaining;
}
