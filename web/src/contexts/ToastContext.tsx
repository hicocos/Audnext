import { useToastPlacement } from "@/hooks/useToastPlacement";
import { useValidationAlerts } from "@/hooks/useValidationAlerts";
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Toast } from "@base-ui/react/toast";
import {
  AlertCircle,
  Check,
  ChevronDown,
  ChevronUp,
  Info,
  LoaderCircle,
  RotateCw,
  X,
  type LucideIcon,
} from "lucide-react";
import "@/styles/toasts.css";

type ToastTone = "info" | "success" | "error";
const icons: Record<string, LucideIcon> = { success: Check, error: AlertCircle, loading: LoaderCircle };
type Retry = (keyboard: boolean) => void;

interface ToastContextValue {
  // The caller owns the operation. Dismiss an actionable notification once
  // the request settles or the control it came from leaves the page.
  notify: (message: string, tone?: ToastTone, retry?: Retry) => (() => void) | undefined;
}
const ToastContext = createContext<ToastContextValue | null>(null);

export function ToastProvider({ children }: { children: ReactNode }) {
  return (
    <Toast.Provider limit={4}>
      <Messages>{children}</Messages>
    </Toast.Provider>
  );
}

function Messages({ children }: { children: ReactNode }) {
  const { toasts, add, update, close } = Toast.useToastManager();
  const [expanded, setExpanded] = useState(false);
  const [host, setHost] = useState<Element>(document.body);
  const viewport = useToastPlacement(host, toasts.length > 0);

  useEffect(() => {
    const sync = () => {
      // A native modal makes everything outside it inert, including live regions.
      const targets = document.querySelectorAll("dialog[open] > [data-dialog-toasts]");
      setHost(targets[targets.length - 1] ?? document.body);
    };
    sync();
    window.addEventListener("audnext:dialog", sync);
    return () => window.removeEventListener("audnext:dialog", sync);
  }, []);

  const notify = useCallback(
    (message: string, tone: ToastTone = "info", retry?: Retry) => {
      if (!message) return;
      // Reusing the confirmation id replaces stale feedback and restarts its timer.
      // Retry actions belong to a particular operation, even when the text matches.
      const error = tone === "error";
      if (error) setExpanded(false);
      const duration = tone === "success" ? 1500 : 3600;
      const id = add({
        id: retry ? undefined : error ? "error-" + message : tone,
        title: message,
        type: tone,
        timeout: error ? 6800 : Math.max(duration, Math.min(6000, message.length * 100)),
        actionProps: retry
          ? {
              onClick: (event) => {
                update(id, { type: "loading", title: "正在重试…", actionProps: undefined, timeout: 0 });
                retry(event.detail === 0);
              },
            }
          : undefined,
      });
      return () => close(id);
    },
    [add, update, close],
  );
  useValidationAlerts(notify);
  const value = useMemo(() => ({ notify }), [notify]);
  const errors = toasts.filter(
    (item) => item.type === "error" && !item.limited && item.transitionStatus !== "ending",
  );
  const showAll = expanded && errors.length > 1;

  return (
    <ToastContext.Provider value={value}>
      {children}
      {createPortal(
        <Toast.Viewport ref={viewport} aria-label="操作提示" className="toast-stack">
          {toasts.map((toast) => {
            const error = toast.type === "error";
            const Icon = icons[toast.type ?? "info"] ?? Info;
            return (
              <Toast.Root
                key={toast.id}
                toast={toast}
                role="group"
                aria-modal={undefined}
                tabIndex={error ? 0 : -1}
                hidden={!showAll && errors.indexOf(toast) > 0}
                className="toast-note"
                swipeDirection={error ? ["right", "left"] : []}
              >
                <Toast.Content className="toast-content">
                  <span className="toast-mark" aria-hidden="true">
                    <Icon size={16} strokeWidth={toast.type === "success" ? 2.8 : 2.2} />
                  </span>
                  <Toast.Title className="toast-text" />
                  {toast.actionProps && (
                    <Toast.Action className="toast-retry">
                      <RotateCw aria-hidden="true" />
                      重试
                    </Toast.Action>
                  )}
                  {toast === errors[0] && errors.length > 1 && (
                    <button
                      type="button"
                      className="toast-count"
                      aria-expanded={showAll}
                      aria-label={showAll ? "收起提示" : `展开 ${errors.length} 条提示`}
                      onClick={() => setExpanded(!showAll)}
                    >
                      {errors.length}
                      {showAll ? <ChevronDown size={13} /> : <ChevronUp size={13} />}
                    </button>
                  )}
                  {error && (
                    <Toast.Close aria-hidden={false} aria-label="关闭提示" className="toast-close">
                      <X size={17} />
                    </Toast.Close>
                  )}
                </Toast.Content>
              </Toast.Root>
            );
          })}
          {showAll && (
            <button className="toast-clear" type="button" onClick={() => close()}>
              <X size={15} aria-hidden="true" />
              清空提示
            </button>
          )}
        </Toast.Viewport>,
        host,
      )}
    </ToastContext.Provider>
  );
}

export function useToast(): ToastContextValue {
  const ctx = useContext(ToastContext);
  if (!ctx) throw new Error("useToast must be used within ToastProvider");
  return ctx;
}
