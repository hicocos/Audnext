import { useLayoutEffect, useRef } from "react";
import clsx from "clsx";
import { RefreshCw } from "lucide-react";
import { GlassButton, type GlassButtonProps } from "./GlassButton";
import { useActionResult } from "@/hooks/useActionResult";

interface RefreshProps extends Omit<GlassButtonProps, "loading" | "children" | "result" | "onClick"> {
  children?: string;
  loading: boolean;
  failed: boolean;
  onClick: () => void;
}

// Watch the request owned by the page. A background refresh or the first
// render must not show a success tick for an action the reader never took.
export function RefreshButton({ children, failed, loading, onClick, className, ...props }: RefreshProps) {
  const [result, report] = useActionResult();
  const manual = useRef(false);
  useLayoutEffect(() => {
    if (manual.current && !loading) {
      manual.current = false;
      report(failed ? "error" : "success");
    }
  }, [loading, failed, report]);

  const refresh = () => {
    if (loading) return;
    manual.current = true;
    report();
    onClick();
  };

  return (
    <GlassButton
      {...props}
      aria-label={props["aria-label"] || children || "刷新"}
      title={props.title ?? props["aria-label"] ?? children ?? "刷新"}
      className={clsx("refresh-action", className)}
      loading={loading}
      onClick={refresh}
      pendingIcon={RefreshCw}
      pendingLabel={props.pendingLabel ?? (children && "刷新中")}
      result={result}
      successLabel={props.successLabel ?? "已刷新"}
      errorLabel="重试"
    >
      <RefreshCw size={16} aria-hidden="true" />
      {children && <span className="refresh-label">{children}</span>}
    </GlassButton>
  );
}
