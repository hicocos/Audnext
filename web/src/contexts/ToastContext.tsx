import { useValidationAlerts } from "@/hooks/useValidationAlerts";
import { createContext, useCallback, useContext, useEffect, useMemo, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Toast } from "@base-ui/react/toast";
import { AlertCircle, Check, ChevronDown, ChevronUp, Info, X } from "lucide-react";
import "@/styles/toasts.css";

type ToastTone = "info" | "success" | "error";
interface ToastContextValue {
  notify: (message: string, tone?: ToastTone) => void;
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
  const { toasts, add, close } = Toast.useToastManager();
  const [folded, setFolded] = useState(false);
  const [host, setHost] = useState<Element>(document.body);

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
    (message: string, tone: ToastTone = "info") => {
      if (!message) return;
      setFolded(false);
      add({
        id: tone + "-" + message,
        title: message,
        type: tone,
        timeout: tone === "error" ? 6800 : 3600,
      });
    },
    [add],
  );
  useValidationAlerts(notify);
  const value = useMemo(() => ({ notify }), [notify]);
  const active = toasts.filter((item) => !item.limited && item.transitionStatus !== "ending");

  return (
    <ToastContext.Provider value={value}>
      {children}
      {createPortal(
        <Toast.Viewport
          aria-label="操作提示"
          className="toast-stack"
          data-folded={folded || undefined}
          onPointerEnter={(event) => {
            // Touch browsers can synthesize mouseover before a tap is delivered.
            // Leave the original target in place until the click arrives.
            event.currentTarget.toggleAttribute("data-mouse", event.pointerType === "mouse");
          }}
          onKeyDown={(event) => {
            if (event.key === "Tab") setFolded(false);
          }}
          onFocus={(event) => {
            if (event.target === event.currentTarget) setFolded(false);
          }}
        >
          {toasts.map((toast) => {
            const Icon = toast.type === "error" ? AlertCircle : toast.type === "success" ? Check : Info;
            return (
              <Toast.Root
                key={toast.id}
                toast={toast}
                role="group"
                aria-modal={undefined}
                className="toast-note"
                swipeDirection={["right", "left", "up"]}
              >
                <Toast.Content className="toast-content">
                  <span className="toast-mark" aria-hidden="true">
                    <Icon size={16} strokeWidth={2.4} />
                  </span>
                  <Toast.Title className="toast-text" />
                  {toast === active[0] && active.length > 1 && (
                    <button
                      type="button"
                      className="toast-count"
                      onPointerDown={(event) => event.preventDefault()}
                      aria-label={`展开 ${active.length} 条提示`}
                      onClick={(event) => {
                        setFolded(false);
                        // Focus the stack for touch users without relying on hover.
                        event.currentTarget
                          .closest<HTMLElement>(".toast-note")
                          ?.focus({ preventScroll: true });
                      }}
                    >
                      {active.length}
                      <ChevronDown size={13} />
                    </button>
                  )}
                  <Toast.Close aria-hidden={false} aria-label="关闭提示" className="toast-close">
                    <X size={16} />
                  </Toast.Close>
                </Toast.Content>
                {active.length > 1 && toast === active.at(-1) && (
                  <div className="toast-tools">
                    <button
                      type="button"
                      className="toast-fold"
                      onClick={(event) => {
                        const front = event.currentTarget
                          .closest(".toast-stack")
                          ?.querySelector<HTMLElement>(".toast-note:not([data-ending-style])");
                        // Only keep focus inside the stack when using the keyboard.
                        // A touch collapse should resume the dismissal timer.
                        if (event.currentTarget.matches(":focus-visible"))
                          front?.focus({ preventScroll: true });
                        else event.currentTarget.blur();
                        setFolded(true);
                      }}
                    >
                      <ChevronUp size={15} aria-hidden="true" />
                      收起提示
                    </button>
                    <button className="toast-clear" type="button" onClick={() => close()}>
                      <X size={15} aria-hidden="true" />
                      清空提示
                    </button>
                  </div>
                )}
              </Toast.Root>
            );
          })}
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
