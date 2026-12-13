import type { ReactNode } from "react";
import clsx from "clsx";

export interface GlassBadgeProps {
  tone?: "neutral" | "accent" | "success" | "warning" | "danger";
  children: ReactNode;
  className?: string;
}

export function GlassBadge({ tone = "neutral", children, className }: GlassBadgeProps) {
  return (
    <span
      className={clsx(
        "inline-flex items-center gap-1.5 rounded-full px-2.5 py-0.5 text-xs font-medium leading-5 border",
        "max-w-full",
        tone === "neutral" &&
          "bg-[var(--glass-bg-subtle)] text-[var(--ink-secondary)] border-[var(--glass-border-subtle)]",
        tone === "accent" && "bg-[var(--accent-soft)] text-[var(--accent)] border-[var(--accent-border)]",
        tone === "success" && "bg-emerald-500/10 text-[var(--positive)] border-emerald-500/30",
        tone === "warning" && "bg-amber-500/10 text-[var(--warning)] border-amber-500/30",
        tone === "danger" && "bg-rose-500/10 text-[var(--danger)] border-rose-500/30",
        className,
      )}
    >
      {children}
    </span>
  );
}
