import { useLayoutEffect, useRef } from "react";

// Closed-form solution of a critically damped spring. Each edge has its own
// velocity so a new destination can take over during a move or a drag.
type Edge = { x: number; v: number };
function advance(edge: Edge, goal: number, dt: number) {
  const omega = 33;
  const dx = edge.x - goal;
  const c = edge.v + omega * dx;
  const decay = Math.exp(-omega * dt);
  edge.x = goal + (dx + c * dt) * decay;
  edge.v = (edge.v - c * omega * dt) * decay;
  if (Math.abs(goal - edge.x) < 0.1 && Math.abs(edge.v) < 1) {
    edge.x = goal;
    edge.v = 0;
  }
}

// Sits behind the actual links/buttons, never a cloned label or hit target.
export function SelectionLens({
  variant,
  value,
}: {
  variant: "dock" | "tabs" | "nav" | "account";
  value: string | number;
}) {
  const ref = useRef<HTMLSpanElement>(null);
  const refresh = useRef<() => void>(undefined);
  useLayoutEffect(() => {
    const node = ref.current;
    const track = node?.parentElement;
    if (!node || !track) return;
    const reduce = matchMedia("(prefers-reduced-motion: reduce)");
    const left = { x: 0, v: 0 };
    const right = { x: 0, v: 0 };
    let frame = 0;
    let time = 0;
    let from = 0;
    let to = 0;
    let width = 0;
    let ready = false;
    let drag: { id: number; x: number; y: number; start: number; moving: boolean; width: number } | null =
      null;
    const controls = () => [...track.querySelectorAll<HTMLElement>(":scope > a, :scope > button")];
    const paint = () => {
      // Only the destination changes layout. Animate both edges around the
      // centre without remeasuring sibling controls on each spring frame.
      const x = (left.x + right.x - width) / 2;
      const scale = (right.x - left.x) / width;
      node.style.transform = `translate3d(${x.toFixed(2)}px,0,0) scaleX(${scale.toFixed(4)})`;
    };
    const stop = () => {
      cancelAnimationFrame(frame);
      frame = 0;
    };
    function tick(now: number) {
      const dt = Math.max(0, (now - time) / 1000);
      time = now;
      advance(left, from, dt);
      advance(right, to, dt);
      paint();
      frame = left.x === from && right.x === to ? 0 : requestAnimationFrame(tick);
    }
    function locate(snap = false) {
      if (drag?.moving || !node) return;
      const active = controls().find((item) =>
        item.matches("[aria-current]:not([aria-current=false]), [aria-pressed=true]"),
      );
      if (!active?.offsetWidth) {
        stop();
        node.hidden = true;
        ready = false;
        return;
      }
      node.hidden = false;
      const nextLeft = active.offsetLeft;
      const nextWidth = active.offsetWidth;
      // Changing the active font weight can notify the observer about the
      // very geometry we just measured. Keep that spring running. A real
      // resize (new position or width) should align immediately.
      const resized = snap && (nextLeft !== from || nextWidth !== width);
      from = nextLeft;
      width = nextWidth;
      to = from + width;
      node.style.width = width + "px";
      node.style.top = active.offsetTop + "px";
      node.style.height = active.offsetHeight + "px";
      if (!ready || resized || reduce.matches) {
        stop();
        left.x = from;
        right.x = to;
        left.v = right.v = 0;
        ready = true;
        paint();
      } else if (left.x !== from || right.x !== to) {
        // Keep the old edges in place until the first frame, including a
        // reversal halfway through an animation between unequal labels.
        paint();
        if (!frame) {
          time = performance.now();
          frame = requestAnimationFrame(tick);
        }
      }
    }
    refresh.current = locate;
    const resize = () => locate(true);
    const observer = new ResizeObserver(resize);
    observer.observe(track);
    for (const item of controls()) observer.observe(item);
    locate();
    reduce.addEventListener("change", resize);
    const controller = new AbortController();
    const opts = { signal: controller.signal };
    if (variant === "dock") {
      let suppress = false;
      track.addEventListener(
        "pointerdown",
        (event) => {
          if (!event.isPrimary) return;
          suppress = false;
          if (event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
          const origin = (event.target as Element).closest("a,button");
          if (!(origin instanceof HTMLElement) || !ready) return;
          drag = {
            id: event.pointerId,
            x: event.clientX,
            y: event.clientY,
            moving: false,
            start: origin.offsetLeft,
            width: origin.offsetWidth,
          };
        },
        opts,
      );
      track.addEventListener(
        "pointermove",
        (event) => {
          if (event.pointerId !== drag?.id) return;
          const dx = event.clientX - drag.x;
          if (!drag.moving) {
            if (Math.abs(event.clientY - drag.y) > Math.abs(dx) && Math.abs(event.clientY - drag.y) > 8) {
              drag = null;
              return;
            }
            if (Math.abs(dx) < 8) return;
            track.setPointerCapture(event.pointerId);
            drag.moving = true;
            track.setAttribute("data-dragging", "");
            stop();
          }
          let x = drag.start + dx;
          if (reduce.matches) x = Math.round(x / drag.width) * drag.width;
          left.x = Math.min(track.clientWidth - drag.width, Math.max(0, x));
          right.x = left.x + drag.width;
          left.v = right.v = 0;
          paint();
        },
        opts,
      );
      const release = (event: PointerEvent) => {
        if (event.pointerId !== drag?.id) return;
        const moving = drag.moving;
        drag = null;
        if (!moving) return;
        suppress = true;
        track.removeAttribute("data-dragging");
        if (track.hasPointerCapture(event.pointerId)) track.releasePointerCapture(event.pointerId);
        if (event.type === "pointerup") {
          const box = track.getBoundingClientRect();
          if (
            event.clientY >= box.top - 6 &&
            event.clientY <= box.bottom + 6 &&
            event.clientX >= box.left &&
            event.clientX <= box.right
          ) {
            const centre = (left.x + right.x) / 2;
            const item = controls().find(
              (el) => centre >= el.offsetLeft && centre < el.offsetLeft + el.offsetWidth,
            );
            if (item && !item.hasAttribute("aria-current")) item.click();
          }
        }
        locate();
      };
      for (const type of ["pointerup", "pointercancel"] as const) {
        // Also clear a mouse press released outside the dock before a drag started.
        window.addEventListener(type, release, { ...opts, capture: true });
      }
      track.addEventListener(
        "lostpointercapture",
        (event) => {
          // Touch initially belongs to the icon under the finger. Taking capture
          // from it dispatches a bubbling lostpointercapture from that icon.
          if (event.target === track) release(event);
        },
        opts,
      );
      track.addEventListener(
        "click",
        (e) => {
          if (suppress && e.detail > 0) {
            e.preventDefault();
            e.stopPropagation();
            suppress = false;
          }
        },
        { ...opts, capture: true },
      );
      track.addEventListener("dragstart", (event) => event.preventDefault(), opts);
    }
    return () => {
      stop();
      observer.disconnect();
      controller.abort();
      reduce.removeEventListener("change", resize);
      refresh.current = undefined;
    };
  }, [variant]);
  useLayoutEffect(() => refresh.current?.(), [value]);
  return (
    <span
      aria-hidden="true"
      ref={ref}
      className={"selection-lens " + (variant === "dock" ? "liquid-lens" : variant + "-lens")}
    />
  );
}
