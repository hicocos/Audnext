import type { ReactNode } from "react";
import { Info, AlertTriangle, CheckCircle2 } from "lucide-react";
import clsx from "clsx";

export function SectionHeader({
  title,
  description,
  actions,
}: {
  title: string;
  description?: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <header className="section-heading">
      <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-2">
        <h1 className="page-heading">{title}</h1>
        {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
      </div>
      {description && (
        <div className="mt-1.5 max-w-2xl text-sm leading-relaxed text-[var(--ink-secondary)]">
          {description}
        </div>
      )}
    </header>
  );
}

export function StatusDot({
  tone = "neutral",
}: {
  tone?: "success" | "warning" | "danger" | "accent" | "neutral";
}) {
  return (
    <span
      aria-hidden="true"
      className={clsx(
        "inline-block size-2 shrink-0 rounded-full",
        {
          success: "bg-emerald-500",
          warning: "bg-amber-500",
          danger: "bg-rose-500",
          accent: "bg-[var(--accent)]",
          neutral: "bg-slate-400",
        }[tone],
      )}
    />
  );
}

export function InfoCallout({
  tone = "info",
  title,
  children,
}: {
  tone?: "info" | "warning" | "success" | "danger";
  title?: string;
  children: ReactNode;
}) {
  const Icon =
    tone === "warning" || tone === "danger" ? AlertTriangle : tone === "success" ? CheckCircle2 : Info;
  return (
    <div
      className={clsx(
        "flex items-start gap-3 rounded-2xl px-4 py-3 text-xs leading-relaxed border",
        tone === "info" && "glass-surface-subtle text-[var(--ink-secondary)]",
        tone === "warning" && "border-amber-500/35 bg-amber-500/10 text-amber-800 dark:text-amber-200",
        tone === "success" &&
          "border-emerald-500/35 bg-emerald-500/10 text-emerald-800 dark:text-emerald-200",
        tone === "danger" && "border-rose-500/35 bg-rose-500/10 text-rose-800 dark:text-rose-200",
      )}
    >
      <Icon
        className={clsx(
          "mt-0.5 h-4 w-4 shrink-0",
          tone === "info" && "text-[var(--accent)]",
          tone === "warning" && "text-amber-500",
          tone === "success" && "text-emerald-500",
          tone === "danger" && "text-rose-500",
        )}
      />
      <div className="space-y-0.5 min-w-0 flex-1">
        {title && <p className="font-semibold text-[var(--ink-primary)]">{title}</p>}
        <div>{children}</div>
      </div>
    </div>
  );
}
