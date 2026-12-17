import { useState, type ReactNode } from "react";
import type { EntityAvatar } from "@/lib/types";
import { avatarSource } from "@/lib/entityAvatar";

export function EntityImage({
  avatar,
  fallback = null,
  className = "size-6 shrink-0",
}: {
  avatar?: EntityAvatar;
  fallback?: ReactNode;
  className?: string;
}) {
  const [failed, setFailed] = useState<string>();
  const src = avatar && avatarSource(avatar);
  if (!avatar || !src || failed === avatar.avatar_id) return fallback;
  return (
    <img
      key={avatar.avatar_id}
      className={"rounded-full object-cover " + className}
      alt=""
      referrerPolicy="no-referrer"
      src={src}
      loading="lazy"
      decoding="async"
      draggable={false}
      onError={() => setFailed(avatar.avatar_id)}
    />
  );
}
