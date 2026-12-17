import { useLayoutEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import clsx from "clsx";
import { GlassButton } from "./GlassButton";

interface DialogProps {
  open: boolean;
  onClose: () => void;
  title: string;
  children: ReactNode;
  className?: string;
}

/** Use the browser top layer so a sticky header, transformed parent or second sheet cannot trap a modal. */
export function Dialog({ open, onClose, title, className, children }: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const startedOutside = useRef(false);

  useLayoutEffect(() => {
    const node = ref.current;
    if (!node || !open) return;
    const trigger = document.activeElement;
    node.showModal();
    const viewport = window.visualViewport;
    const fit = () => {
      // iOS can move and shrink only the visual viewport while a keyboard
      // is visible. Keep both the focused control and the footer reachable.
      if (viewport && viewport.scale === 1 && window.innerHeight - viewport.height > 100) {
        node.dataset.keyboard = "";
        node.style.height = viewport.height + "px";
        node.style.top = viewport.offsetTop + "px";
      } else {
        delete node.dataset.keyboard;
        node.style.removeProperty("height");
        node.style.removeProperty("top");
      }
    };
    fit();
    viewport?.addEventListener("resize", fit);
    viewport?.addEventListener("scroll", fit);
    window.dispatchEvent(new Event("audnext:dialog"));
    return () => {
      viewport?.removeEventListener("resize", fit);
      viewport?.removeEventListener("scroll", fit);
      node.close();
      if (trigger instanceof HTMLElement && trigger.isConnected) trigger.focus({ preventScroll: true });
      window.dispatchEvent(new Event("audnext:dialog"));
    };
  }, [open]);

  if (!open) return null;
  return createPortal(
    <dialog
      ref={ref}
      className={clsx("audnext-dialog", className)}
      aria-label={title}
      onSubmit={(event) => event.stopPropagation()}
      onCancel={(event) => {
        // React forwards dialog cancellation through portals. Escape should
        // close only the topmost dialog, leaving an outer draft intact.
        event.stopPropagation();
        event.preventDefault();
        onClose();
      }}
      onPointerDown={(event) => {
        startedOutside.current = event.target === event.currentTarget;
      }}
      onClick={(event) => {
        event.stopPropagation();
        if (startedOutside.current && event.target === event.currentTarget) onClose();
        startedOutside.current = false;
      }}
    >
      {children}
      <div data-dialog-toasts />
    </dialog>,
    document.body,
  );
}

interface GlassModalProps extends DialogProps {
  subtitle?: string;
  footer?: ReactNode;
  size?: "sm" | "md" | "lg";
}

export function GlassModal({
  open,
  onClose,
  title,
  subtitle,
  children,
  footer,
  size = "md",
  className,
}: GlassModalProps) {
  const body = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const node = body.current;
    if (!node || !open) return;
    // Even a read-only table needs a keyboard stop while it overflows.
    // Avoid adding a redundant stop to a short dialog.
    const update = () => {
      if (node.scrollHeight > node.clientHeight + 1) node.tabIndex = 0;
      else node.removeAttribute("tabindex");
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(node);
    for (const child of node.children) observer.observe(child);
    // Keep the observer stable while the panel re-renders. Re-observing the
    // whole panel during a toast's resize callback can loop in WebKit.
    const changes = new MutationObserver((records) => {
      for (const record of records) {
        for (const child of record.removedNodes) if (child instanceof Element) observer.unobserve(child);
        for (const child of record.addedNodes) if (child instanceof Element) observer.observe(child);
      }
      update();
    });
    changes.observe(node, { childList: true });
    return () => {
      changes.disconnect();
      observer.disconnect();
    };
  }, [open]);
  return (
    <Dialog open={open} onClose={onClose} title={title}>
      <div
        className={clsx(
          "dialog-panel",
          size === "sm" && "sm:max-w-md",
          size === "md" && "sm:max-w-xl",
          size === "lg" && "sm:max-w-2xl",
          className,
        )}
      >
        <header className="flex items-start justify-between gap-3 border-b border-[var(--glass-border-subtle)] px-5 py-3.5">
          <div className="min-w-0 self-center">
            <h2 className="line-clamp-2 text-lg font-semibold tracking-tight" title={title}>
              {title}
            </h2>
            {subtitle && (
              <p className="mt-1 line-clamp-2 text-sm text-[var(--ink-muted)]" title={subtitle}>
                {subtitle}
              </p>
            )}
          </div>
          <GlassButton
            variant="ghost"
            size="icon"
            onClick={onClose}
            aria-label="关闭弹窗"
            className="-mr-2 size-9"
          >
            <X className="size-5" />
          </GlassButton>
        </header>
        <div
          ref={body}
          role="region"
          aria-label={title}
          className="glass-scroll min-h-0 flex-1 overflow-y-auto overscroll-contain px-5 py-5"
        >
          {children}
        </div>
        {footer && (
          <footer className="flex shrink-0 flex-wrap items-center justify-end gap-2.5 border-t border-[var(--glass-border-subtle)] px-5 py-3.5">
            {footer}
          </footer>
        )}
      </div>
    </Dialog>
  );
}
