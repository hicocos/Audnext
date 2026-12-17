import { useLayoutEffect, useRef, type KeyboardEvent, type PointerEvent } from "react";

interface RulerOptions {
  min: number;
  max: number;
  value: number;
  spacing: number;
  pageStep: number;
  preview: (position: number) => void;
  select: (tick: number) => void;
  tapOutsideScale?: (target: Element) => void;
}

interface Drag {
  id: number;
  x: number;
  y: number;
  start: number;
  position: number;
  moved: boolean;
  target: Element;
}

// Values are integer ticks. Only the moving scale uses fractional positions.
export function useRuler<T extends HTMLElement = HTMLDivElement>(options: RulerOptions) {
  const { min, max, value, spacing, pageStep, preview, select, tapOutsideScale } = options;
  const surface = useRef<T>(null);
  const scale = useRef<HTMLDivElement>(null);
  const drag = useRef<Drag | null>(null);
  const clamp = (tick: number) => Math.max(min, Math.min(max, tick));

  // Some touch browsers consume the next tap to stop an inertial scroll
  // after a fast swipe. Only claim an established horizontal drag, leaving
  // vertical scrolling, taps and pinch zoom to the browser.
  useLayoutEffect(() => {
    const node = surface.current;
    if (!node) return;
    const preventFling = (event: TouchEvent) => {
      if (drag.current?.moved && event.touches.length === 1 && event.cancelable) event.preventDefault();
    };
    node.addEventListener("touchmove", preventFling, { passive: false });
    return () => node.removeEventListener("touchmove", preventFling);
  }, []);

  const onPointerDown = (event: PointerEvent<HTMLElement>) => {
    if (!event.isPrimary || event.button !== 0 || drag.current) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      start: value,
      position: value,
      moved: false,
      target: event.target as Element,
    };
  };

  const move = (event: PointerEvent<HTMLElement>) => {
    const current = drag.current;
    if (!current || current.id !== event.pointerId) return;
    const delta = current.x - event.clientX;
    if (!current.moved && Math.abs(delta) < Math.max(4, Math.abs(event.clientY - current.y))) return;
    current.moved = true;
    // Track incremental movement so reversing at a limit responds at once.
    current.x = event.clientX;
    current.position = clamp(current.position + delta / spacing);
    preview(current.position);
  };

  const release = (event: PointerEvent<HTMLElement>) => {
    const current = drag.current;
    if (!current || current.id !== event.pointerId) return;
    if (event.type === "pointerup") move(event);
    drag.current = null;
    if (event.type !== "pointerup") {
      if (current.moved) select(current.start);
    } else if (current.moved) {
      select(Math.round(current.position));
    } else if (scale.current?.contains(current.target)) {
      const rect = scale.current.getBoundingClientRect();
      select(clamp(value + Math.round((event.clientX - rect.left - rect.width / 2) / spacing)));
    } else {
      tapOutsideScale?.(current.target);
    }
  };

  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    const keys: Record<string, number> = {
      ArrowLeft: value - 1,
      ArrowDown: value - 1,
      ArrowRight: value + 1,
      ArrowUp: value + 1,
      PageDown: value - pageStep,
      PageUp: value + pageStep,
      Home: min,
      End: max,
    };
    if (!Object.hasOwn(keys, event.key)) return;
    event.preventDefault();
    select(clamp(keys[event.key]));
  };

  return {
    surface,
    scale,
    onKeyDown,
    gestures: {
      onPointerDown,
      onPointerMove: move,
      onPointerUp: release,
      onPointerCancel: release,
      onLostPointerCapture: release,
    },
  };
}
