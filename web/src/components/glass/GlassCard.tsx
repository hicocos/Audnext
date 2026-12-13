import type { HTMLAttributes } from "react";
import clsx from "clsx";

export interface GlassCardProps extends HTMLAttributes<HTMLDivElement> {
  material?: "frosted" | "strong" | "subtle";
  interactive?: boolean;
  padding?: "none" | "sm" | "md" | "lg";
}

export function GlassCard({
  material = "frosted",
  interactive,
  padding = "md",
  className,
  ...rest
}: GlassCardProps) {
  return (
    <div
      className={clsx(
        "min-w-0 rounded-2xl",
        material === "strong" && "glass-surface-strong",
        material === "frosted" && "glass-surface",
        material === "subtle" && "glass-surface-subtle",
        interactive && "glass-interactive",
        padding === "sm" && "p-3.5 sm:p-4",
        padding === "md" && "p-4 sm:p-6",
        padding === "lg" && "p-6 sm:p-8",
        className,
      )}
      {...rest}
    />
  );
}
