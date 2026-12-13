import {
  useId,
  useState,
  type InputHTMLAttributes,
  type SelectHTMLAttributes,
  type TextareaHTMLAttributes,
} from "react";
import { ChevronDown } from "lucide-react";
import { PasswordToggle } from "./PasswordToggle";
import clsx from "clsx";

const fieldBase =
  "w-full min-w-0 min-h-11 rounded-xl px-3.5 py-2.5 text-sm text-[var(--ink-primary)] " +
  "bg-[var(--input-bg)] border border-[var(--input-border)] placeholder:text-[var(--ink-muted)] " +
  "transition-[border-color,box-shadow] focus:outline-none focus:border-[var(--accent)] " +
  "focus:ring-3 focus:ring-[var(--input-focus)] disabled:opacity-60 disabled:cursor-not-allowed";
const labelStyle = "text-[0.8125rem] font-medium text-[var(--ink-secondary)]";
const hintStyle = "text-xs leading-relaxed text-[var(--ink-muted)]";

interface FieldProps {
  label?: string;
  hint?: string;
}

export interface GlassInputProps extends InputHTMLAttributes<HTMLInputElement>, FieldProps {
  revealable?: boolean;
}

export function GlassInput({ label, hint, className, id, type, revealable, ...rest }: GlassInputProps) {
  const generated = useId();
  const fieldId = id || generated;
  const [shown, setShown] = useState(false);
  const allowReveal = type === "password" && (revealable ?? rest.autoComplete !== "off");
  return (
    <div className="grid min-w-0 gap-1.5">
      {label && (
        <label htmlFor={fieldId} className={labelStyle}>
          {label}
        </label>
      )}
      <div className="relative min-w-0">
        <input
          id={fieldId}
          type={allowReveal && shown ? "text" : type}
          aria-describedby={hint ? generated + "-hint" : undefined}
          className={clsx(fieldBase, allowReveal && "pr-12", className)}
          {...rest}
        />
        {allowReveal && (
          <PasswordToggle fieldId={fieldId} shown={shown} onChange={setShown} disabled={rest.disabled} />
        )}
      </div>
      {hint && (
        <span id={generated + "-hint"} className={hintStyle}>
          {hint}
        </span>
      )}
    </div>
  );
}

export interface GlassTextareaProps extends TextareaHTMLAttributes<HTMLTextAreaElement>, FieldProps {}

export function GlassTextarea({ label, hint, className, id, ...rest }: GlassTextareaProps) {
  const generated = useId();
  return (
    <div className="grid min-w-0 gap-1.5">
      {label && (
        <label htmlFor={id || generated} className={labelStyle}>
          {label}
        </label>
      )}
      <textarea
        id={id || generated}
        aria-describedby={hint ? generated + "-hint" : undefined}
        className={clsx(fieldBase, "min-h-24 resize-y", className)}
        {...rest}
      />
      {hint && (
        <span id={generated + "-hint"} className={hintStyle}>
          {hint}
        </span>
      )}
    </div>
  );
}

export interface GlassSelectProps extends SelectHTMLAttributes<HTMLSelectElement>, FieldProps {}

export function GlassSelect({ label, hint, className, id, children, ...rest }: GlassSelectProps) {
  const generated = useId();
  return (
    <div className="grid min-w-0 gap-1.5">
      {label && (
        <label htmlFor={id || generated} className={labelStyle}>
          {label}
        </label>
      )}
      <div className="relative min-w-0">
        <select
          id={id || generated}
          aria-describedby={hint ? generated + "-hint" : undefined}
          className={clsx(fieldBase, "glass-select appearance-none truncate pr-9", className)}
          {...rest}
        >
          {children}
        </select>
        <ChevronDown
          aria-hidden="true"
          className="pointer-events-none absolute right-3 top-1/2 -translate-y-1/2 size-4 text-[var(--ink-muted)]"
        />
      </div>
      {hint && (
        <span id={generated + "-hint"} className={hintStyle}>
          {hint}
        </span>
      )}
    </div>
  );
}

export interface GlassSwitchProps {
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  label?: string;
  description?: string;
  ariaLabel?: string;
}

export function GlassSwitch({
  checked,
  onChange,
  disabled,
  label,
  description,
  ariaLabel,
}: GlassSwitchProps) {
  const generated = useId();
  return (
    <button
      type="button"
      role="switch"
      aria-label={ariaLabel || label}
      aria-describedby={description ? generated : undefined}
      aria-checked={checked}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className="glass-switch"
    >
      <span className="switch-track" aria-hidden="true">
        <span className="switch-thumb" />
      </span>
      {(label || description) && (
        <span className="grid min-w-0 gap-0.5">
          {label && <span className="text-sm font-medium">{label}</span>}
          {description && (
            <span id={generated} className={hintStyle}>
              {description}
            </span>
          )}
        </span>
      )}
    </button>
  );
}
