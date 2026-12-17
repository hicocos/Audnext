import { SelectionLens } from "@/components/glass/SelectionLens";
import { useLayoutEffect, useRef, type ReactNode } from "react";
import clsx from "clsx";

export interface GlassTabItem<T extends string = string> {
  value: T;
  label: string;
  compactLabel?: string;
  icon?: ReactNode;
  badge?: string | number;
}
interface GlassTabsProps<T extends string> {
  items: GlassTabItem<T>[];
  value: T;
  onChange: (value: T) => void;
  ariaLabel?: string;
  className?: string;
  size?: "sm" | "md";
}

export function GlassTabs<T extends string>({
  items,
  value,
  onChange,
  ariaLabel = "切换视图",
  className,
  size = "md",
}: GlassTabsProps<T>) {
  const group = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const container = group.current;
    const selected = container?.querySelector<HTMLButtonElement>('[aria-pressed="true"]');
    if (!container || !selected) return;
    const left = selected.offsetLeft - container.scrollLeft;
    const right = left + selected.offsetWidth;
    if (left < 4) container.scrollLeft += left - 4;
    else if (right > container.clientWidth - 4) container.scrollLeft += right + 4 - container.clientWidth;
  }, [value, items.length]);

  return (
    <div
      ref={group}
      role="group"
      aria-label={ariaLabel}
      className={clsx(
        "glass-tabs relative inline-flex min-w-0 max-w-full items-center gap-0.5 overflow-x-auto rounded-xl bg-[var(--glass-bg-subtle)] p-1 [scrollbar-width:none]",
        className,
      )}
    >
      <SelectionLens variant="tabs" value={value} />
      {items.map((item, index) => (
        <button
          type="button"
          key={item.value}
          aria-label={item.compactLabel ? item.label : undefined}
          aria-pressed={item.value === value}
          onClick={() => onChange(item.value)}
          onKeyDown={(event) => {
            const next = { ArrowRight: index + 1, ArrowLeft: index - 1, Home: 0, End: items.length - 1 }[
              event.key
            ];
            if (next === undefined) return;
            event.preventDefault();
            const target = (next + items.length) % items.length;
            group.current?.querySelectorAll("button")[target]?.focus({ preventScroll: true });
            onChange(items[target].value);
          }}
          className={clsx(
            "relative inline-flex shrink-0 grow items-center justify-center gap-1.5 rounded-lg font-medium whitespace-nowrap transition-colors focus-visible:outline-offset-[-2px]",
            size === "sm" ? "min-h-8 px-3 py-1 text-xs" : "min-h-9.5 px-3.5 py-1.5 text-sm",
            item.value === value
              ? "font-semibold text-[var(--accent-strong)]"
              : "text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]",
          )}
        >
          {item.icon}
          {item.compactLabel ? (
            <>
              <span className="tabs-label">{item.label}</span>
              <span className="tabs-compact hidden">{item.compactLabel}</span>
            </>
          ) : (
            item.label
          )}
          {item.badge !== undefined && (
            <span className="rounded-full bg-[var(--accent-soft)] px-1.5 py-0.5 text-xs tabular-nums">
              {item.badge}
            </span>
          )}
        </button>
      ))}
    </div>
  );
}
