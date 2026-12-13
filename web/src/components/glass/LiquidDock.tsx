import { SelectionLens } from "@/components/glass/SelectionLens";
import { Link } from "react-router";
import { useEffect, type MouseEventHandler, type ReactNode } from "react";
import clsx from "clsx";

export interface DockItem {
  id: string;
  label: string;
  icon: ReactNode;
  active: boolean;
  to?: string;
  onClick?: MouseEventHandler<HTMLButtonElement>;
  expanded?: boolean;
}
interface LiquidDockProps {
  items: DockItem[];
  ariaLabel?: string;
}

export function LiquidDock({ items, ariaLabel = "主导航" }: LiquidDockProps) {
  const active = items.findIndex((item) => item.active);
  useEffect(() => {
    const viewport = window.visualViewport;
    // Android can resize the layout viewport, while iOS generally resizes
    // only the visual viewport. A hardware keyboard should leave the dock up.
    let baseline = { width: window.innerWidth, height: window.innerHeight };
    const updateKeyboard = () => {
      const editing = document.activeElement?.matches(
        'textarea, [contenteditable="true"], input:not([readonly], [type="button"], [type="checkbox"], [type="radio"], [type="range"], [type="submit"])',
      );
      if (!editing || Math.abs(baseline.width - window.innerWidth) > 40) {
        baseline = { width: window.innerWidth, height: window.innerHeight };
      }
      const visible = viewport ? viewport.height * viewport.scale : window.innerHeight;
      const keyboard = editing && Math.max(baseline.height, window.innerHeight) - visible > 100;
      document.documentElement.toggleAttribute("data-dock-keyboard", Boolean(keyboard));
    };
    updateKeyboard();
    viewport?.addEventListener("resize", updateKeyboard);
    window.addEventListener("resize", updateKeyboard);
    document.addEventListener("focusin", updateKeyboard);
    document.addEventListener("focusout", updateKeyboard);
    return () => {
      viewport?.removeEventListener("resize", updateKeyboard);
      window.removeEventListener("resize", updateKeyboard);
      document.removeEventListener("focusin", updateKeyboard);
      document.removeEventListener("focusout", updateKeyboard);
      document.documentElement.removeAttribute("data-dock-keyboard");
    };
  }, []);

  return (
    <div className="liquid-dock-fixed pointer-events-none fixed inset-x-0 bottom-0 z-30 flex justify-center px-3 pb-[max(.625rem,env(safe-area-inset-bottom))] lg:hidden">
      <nav
        aria-label={ariaLabel}
        className="liquid-dock-shell pointer-events-auto w-full max-w-md rounded-full p-1.5"
      >
        <div className="dock-track relative grid auto-cols-fr grid-flow-col">
          <SelectionLens variant="dock" value={active} />
          {items.map(({ id, active, icon, label, to, onClick, expanded }) => {
            const className = clsx(
              "relative flex min-h-12 flex-col items-center justify-center gap-1 rounded-full py-1 text-xs font-medium transition-transform active:scale-95",
              active ? "text-[var(--accent)]" : "text-[var(--ink-secondary)]",
            );
            const content = (
              <>
                <span className="[&>svg]:size-5">{icon}</span>
                <span className="leading-tight">{label}</span>
              </>
            );
            return to ? (
              <Link key={id} to={to} aria-current={active ? "page" : undefined} className={className}>
                {content}
              </Link>
            ) : (
              <button
                key={id}
                type="button"
                className={className}
                aria-current={active ? "location" : undefined}
                aria-haspopup="dialog"
                aria-expanded={expanded}
                onClick={onClick}
              >
                {content}
              </button>
            );
          })}
        </div>
      </nav>
    </div>
  );
}
