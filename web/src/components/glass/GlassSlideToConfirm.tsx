import { useLayoutEffect, useRef, useState, type PointerEvent } from "react";
import { ChevronRight, Loader2 } from "lucide-react";
import clsx from "clsx";
import { GlassButton } from "./GlassButton";

interface GlassSlideToConfirmProps {
  label: string;
  onConfirm: () => void | Promise<void>;
  disabled?: boolean;
  tone?: "danger" | "accent";
}

export function GlassSlideToConfirm({
  label,
  onConfirm,
  disabled,
  tone = "danger",
}: GlassSlideToConfirmProps) {
  const pointer = useRef<{
    id: number;
    start: number;
    y: number;
    origin: number;
    travel: number;
    moved: boolean;
  } | null>(null);
  const pending = useRef(false);
  const handle = useRef<HTMLButtonElement>(null);
  const caption = useRef<HTMLSpanElement>(null);
  const restoreFocus = useRef(false);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const action = label.replace(/^(向右)?滑动(以确认)?/, "");
  const locked = disabled || busy;

  useLayoutEffect(() => {
    if (!confirming && restoreFocus.current) {
      handle.current?.focus({ preventScroll: true });
      restoreFocus.current = false;
    }
  }, [confirming]);

  function dismiss() {
    if (busy) return;
    restoreFocus.current = true;
    setConfirming(false);
  }

  const commit = async () => {
    if (locked || pending.current) return;
    pending.current = true;
    setBusy(true);
    try {
      await onConfirm();
    } finally {
      pending.current = false;
      setBusy(false);
      setConfirming(false);
    }
  };

  function reset() {
    pointer.current = null;
    handle.current?.style.removeProperty("transition");
    handle.current?.style.removeProperty("transform");
    caption.current?.style.removeProperty("opacity");
  }

  function begin(event: PointerEvent<HTMLButtonElement>) {
    if (locked || pointer.current || !event.isPrimary || event.button !== 0) return;
    const knob = event.currentTarget;
    const travel = (knob.parentElement?.clientWidth ?? 0) - knob.offsetWidth - knob.offsetLeft * 2;
    if (travel <= 0) return;
    // Catch a handle that's still returning without jumping under the finger.
    const transform = getComputedStyle(knob).transform;
    const origin = transform === "none" ? 0 : new DOMMatrixReadOnly(transform).m41;
    pointer.current = {
      id: event.pointerId,
      start: event.clientX,
      y: event.clientY,
      origin,
      travel,
      moved: false,
    };
    knob.setPointerCapture(event.pointerId);
    knob.style.transition = "none";
    paint(knob, origin);
  }

  function paint(knob: HTMLButtonElement, offset: number) {
    knob.style.transform = `translateX(${offset}px)`;
    if (caption.current) caption.current.style.opacity = String(Math.max(0, 1 - offset / 48));
  }

  function move(event: PointerEvent<HTMLButtonElement>) {
    const drag = pointer.current;
    if (!drag || drag.id !== event.pointerId) return;
    const distance = event.clientX - drag.start;
    if (Math.hypot(distance, event.clientY - drag.y) >= 4) drag.moved = true;
    paint(event.currentTarget, Math.max(0, Math.min(drag.travel, drag.origin + distance)));
  }

  function release(event: PointerEvent<HTMLButtonElement>) {
    const drag = pointer.current;
    if (!drag || drag.id !== event.pointerId) return;
    const distance = event.clientX - drag.start;
    reset();
    // A destructive action always needs a deliberate full slide. Neither a
    // quick fling nor the previous return animation contributes to the distance.
    if (locked) return;
    if (distance >= drag.travel * 0.9) void commit();
    else if (!drag.moved && Math.hypot(distance, event.clientY - drag.y) < 4) setConfirming(true);
  }

  function cancel(event: PointerEvent<HTMLButtonElement>) {
    if (pointer.current?.id === event.pointerId) reset();
  }

  if (confirming) {
    return (
      <div
        className="flex flex-wrap items-center gap-2"
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            dismiss();
          }
        }}
      >
        <GlassButton autoFocus disabled={busy} onClick={dismiss}>
          取消
        </GlassButton>
        <GlassButton
          variant={tone === "danger" ? "danger" : "tinted"}
          disabled={disabled}
          loading={busy}
          onClick={commit}
        >
          确认{action}
        </GlassButton>
      </div>
    );
  }
  return (
    <div
      className={clsx(
        "relative flex min-h-12 w-full max-w-xs select-none items-center rounded-full border p-1",
        tone === "danger"
          ? "border-rose-500/25 bg-rose-500/8 text-[var(--danger)]"
          : "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]",
        locked && "opacity-60",
      )}
    >
      <button
        ref={handle}
        type="button"
        disabled={locked}
        aria-label={action}
        aria-busy={busy || undefined}
        onClick={(event) => {
          if (event.detail === 0) setConfirming(true);
        }}
        onPointerDown={begin}
        onPointerMove={move}
        onPointerUp={release}
        onLostPointerCapture={cancel}
        onPointerCancel={cancel}
        className={clsx(
          "relative grid size-[var(--tap-dense)] shrink-0 cursor-grab touch-none place-items-center rounded-full text-white shadow-sm transition-transform duration-200 ease-out active:cursor-grabbing [&>svg]:pointer-events-none",
          tone === "danger" ? "bg-rose-700" : "bg-[var(--button-bg)]",
        )}
      >
        {busy ? <Loader2 className="size-4 animate-spin" /> : <ChevronRight className="size-5" />}
      </button>
      <span
        ref={caption}
        className="pointer-events-none mr-[var(--tap-dense)] min-w-0 flex-1 px-1 text-center text-xs font-medium"
      >
        {busy ? "正在提交…" : label}
      </span>
    </div>
  );
}
