import type { EntityAvatar } from "./types";
import { UUID_RE } from "./format.ts";

export function avatarLink(input: string) {
  const value = input.trim();
  if (!/^https:\/\/[^/]/i.test(value) || /[\\\p{Cc}]/u.test(value)) return;
  try {
    const url = new URL(value);
    if (url.protocol === "https:" && url.hostname && !url.username && !url.password) return url.href;
  } catch {
    // Never use a partial address as a relative path on the application origin.
  }
}

export function avatarSource(avatar: EntityAvatar) {
  if (avatar.url != null) return avatarLink(avatar.url);
  if (UUID_RE.test(avatar.avatar_id)) return "/api/v1/discovery/avatars/" + avatar.avatar_id;
}
