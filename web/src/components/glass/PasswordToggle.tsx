import { useEffect, useRef } from "react";

interface PasswordToggleProps {
  fieldId: string;
  shown: boolean;
  onChange: (value: boolean) => void;
  disabled?: boolean;
}

export function PasswordToggle({ fieldId, shown, onChange, disabled }: PasswordToggleProps) {
  const pupil = useRef<SVGGElement>(null);

  useEffect(() => {
    const eye = pupil.current;
    if (!eye || shown || disabled) return;
    const fine = window.matchMedia(
      "(hover: hover) and (pointer: fine) and (prefers-reduced-motion: no-preference)",
    );
    let frame = 0;
    function follow(event: PointerEvent) {
      if (!fine.matches || event.pointerType !== "mouse") return;
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const rect = eye?.ownerSVGElement?.getBoundingClientRect();
        if (!rect?.width || !eye) return;
        const x = event.clientX - rect.x - rect.width / 2;
        const y = event.clientY - rect.y - rect.height / 2;
        const distance = Math.max(75, Math.hypot(x, y));
        eye.style.transform = `translate(${((x / distance) * 3.2).toFixed(2)}px, ${((y / distance) * 2.2).toFixed(2)}px)`;
      });
    }
    function reset() {
      cancelAnimationFrame(frame);
      if (eye) eye.style.transform = "";
    }
    document.addEventListener("pointermove", follow, { passive: true });
    document.addEventListener("pointerleave", reset);
    fine.addEventListener("change", reset);
    return () => {
      reset();
      fine.removeEventListener("change", reset);
      document.removeEventListener("pointermove", follow);
      document.removeEventListener("pointerleave", reset);
    };
  }, [shown, disabled]);

  return (
    <button
      type="button"
      className="password-toggle"
      aria-label={shown ? "隐藏密码" : "显示密码"}
      aria-controls={fieldId}
      aria-pressed={shown}
      title={shown ? "隐藏密码" : "显示密码"}
      data-shown={shown || undefined}
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => onChange(!shown)}
      disabled={disabled}
    >
      <svg
        width="21"
        height="21"
        viewBox="0 0 24 24"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.8"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        <g className="eye-open">
          <g className="eye-lid">
            <path d="M2 12c2.3-4.4 5.7-7 10-7s7.7 2.6 10 7c-2.3 4.4-5.7 7-10 7s-7.7-2.6-10-7Z" />
            <g ref={pupil} className="eye-pupil">
              <circle cx="12" cy="12" r="3.55" stroke="none" fill="currentColor" />
              <circle cx="13.1" cy="10.9" r="1.05" stroke="none" fill="var(--input-bg)" />
            </g>
          </g>
        </g>
        <path
          className="eye-closed"
          d="M3 9c1.9 3.4 5.4 5.5 9 5.5S19.1 12.4 21 9M6 12.5l-2 2.6M10 14.5l-.5 3.2M14 14.5l.5 3.2M18 12.5l2 2.6"
        />
      </svg>
    </button>
  );
}
