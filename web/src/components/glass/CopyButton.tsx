import { useState } from "react";
import clsx from "clsx";
import { Copy, Link2, Share2 } from "lucide-react";
import { useToast } from "@/contexts/ToastContext";
import { useActionResult } from "@/hooks/useActionResult";
import { GlassButton, type GlassButtonProps } from "./GlassButton";

interface CopyButtonProps extends Omit<
  GlassButtonProps,
  "value" | "onClick" | "loading" | "result" | "children"
> {
  value: string;
  children?: string;
  kind?: "text" | "link";
  share?: { title: string; text?: string };
  confirmation?: string;
  fallback?: string;
  onCopied?: () => void;
  onManual?: (value: string) => void;
}

export function CopyButton({
  value,
  children = "复制",
  kind = "text",
  share,
  fallback = "无法自动复制，请手动选择文字复制",
  confirmation,
  onManual,
  onCopied,
  className,
  size,
  disabled,
  ...props
}: CopyButtonProps) {
  const { notify } = useToast();
  const [busy, setBusy] = useState(false);
  const [shared, setShared] = useState(false);
  const [result, report] = useActionResult();
  const Icon = share ? Share2 : kind === "link" ? Link2 : Copy;

  async function copy() {
    if (busy || !value) return;
    setBusy(true);
    setShared(false);
    report();
    try {
      if (share && navigator.share) {
        try {
          await navigator.share({ ...share, url: value });
          setShared(true);
          report("success");
          return;
        } catch (reason) {
          if (reason instanceof DOMException && reason.name === "AbortError") return;
          // Unsupported share targets can still fall back to the clipboard.
        }
      }
      await navigator.clipboard.writeText(value);
      report("success");
      onCopied?.();
      if (confirmation) notify(confirmation, "success");
    } catch {
      report("error");
      onManual?.(value);
      notify(fallback, "info");
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassButton
      {...props}
      className={clsx("copy-action", className)}
      size={size}
      aria-label={props["aria-label"] || children}
      disabled={disabled || !value}
      onClick={copy}
      loading={busy}
      result={result}
      pendingLabel={share ? "分享中" : "复制中"}
      successLabel={shared ? "已分享" : "已复制"}
      errorLabel="重试"
    >
      <Icon aria-hidden="true" size={size === "icon" ? 17 : size === "sm" ? 15 : 16} />
      {size !== "icon" && children}
    </GlassButton>
  );
}
