import type { ButtonHTMLAttributes } from "react";
import { type LucideIcon, Check, CircleAlert, LoaderCircle } from "lucide-react";
import clsx from "clsx";

export type ActionResult = "success" | "error";
export interface GlassButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: "glass" | "tinted" | "ghost" | "danger" | "subtle";
  size?: "sm" | "md" | "lg" | "icon";
  loading?: boolean;
  result?: ActionResult;
  pendingLabel?: string;
  pendingIcon?: LucideIcon;
  successLabel?: string;
  errorLabel?: string;
}

export function GlassButton({
  variant = "glass",
  size = "md",
  loading,
  result,
  pendingLabel,
  pendingIcon = LoaderCircle,
  successLabel,
  errorLabel,
  disabled,
  className,
  children,
  type = "button",
  "aria-label": actionName,
  onClick,
  ...rest
}: GlassButtonProps) {
  const phase = loading ? "pending" : result;
  const layered = loading !== undefined || phase || successLabel || errorLabel;
  const label = phase === "pending" ? pendingLabel : phase === "success" ? successLabel : errorLabel;
  const accessibleName =
    actionName && phase && label && size !== "icon" && !actionName.includes(label)
      ? label + "，" + actionName
      : actionName;
  // Reserve room for explicit feedback before the request starts. The actual
  // label stays in one live region, with no duplicate announcement.
  const longest =
    size !== "icon" &&
    [pendingLabel, successLabel, errorLabel].reduce<string>(
      (current, value) => (value && value.length > current.length ? value : current),
      "",
    );
  const Icon = phase === "success" ? Check : phase === "error" ? CircleAlert : pendingIcon;
  return (
    <button
      type={type}
      disabled={disabled && !loading}
      aria-label={accessibleName}
      aria-disabled={loading || undefined}
      aria-busy={loading || undefined}
      onClick={
        loading
          ? (event) => {
              event.preventDefault();
              event.stopPropagation();
            }
          : onClick
      }
      className={clsx("glass-button", `button-${variant}`, `button-${size}`, className)}
      data-action={layered ? (phase ?? "ready") : undefined}
      {...rest}
    >
      {layered ? (
        <>
          <span className="button-face" aria-hidden={phase ? true : undefined}>
            {children}
          </span>
          {longest && <span className="button-measure" aria-hidden="true" data-text={longest} />}
          <span className="button-state" aria-live="polite" aria-atomic="true">
            {phase && (
              <span className="button-receipt" key={phase}>
                <Icon
                  size={size === "lg" ? 19 : 16}
                  aria-hidden="true"
                  className={loading ? "animate-spin" : undefined}
                />
                {label && size !== "icon" ? (
                  <span className="button-text">
                    {Array.from(label, (char, index) => (
                      <span key={index}>{char}</span>
                    ))}
                  </span>
                ) : (
                  <span className="sr-only">
                    {label || (loading ? "正在处理" : phase === "success" ? "操作成功" : "操作失败")}
                  </span>
                )}
              </span>
            )}
          </span>
        </>
      ) : (
        children
      )}
    </button>
  );
}
