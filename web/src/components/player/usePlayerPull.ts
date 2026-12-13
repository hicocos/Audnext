import { useLayoutEffect, useRef } from "react";

/** A downward pull on the player artwork or handle returns to the mini player.
 * The native dialog keeps focus and Escape. Seeking and chapter scrolling
 * deliberately have their own, disjoint touch areas. */
export function usePlayerPull(collapse: () => void) {
  const panel = useRef<HTMLDivElement>(null);
  const close = useRef(collapse);
  useLayoutEffect(() => {
    close.current = collapse;
  }, [collapse]);

  useLayoutEffect(() => {
    const node = panel.current;
    if (!node) return;
    const shade = node.parentElement?.querySelector<HTMLElement>(".player-shade");
    const small = window.matchMedia("(width < 40rem) and (orientation: portrait)");
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
    let pointer: number | undefined;
    let height = 0,
      start = 0,
      previous = 0,
      sampled = 0,
      velocity = 0;
    let frame = 0,
      y = 0;
    const move = (offset: number) => {
      y = Math.max(0, Math.min(height, offset));
      node.style.transform = "translate3d(0," + y + "px,0)";
      if (shade) shade.style.opacity = String(1 - y / height);
    };
    const reset = () => {
      cancelAnimationFrame(frame);
      pointer = undefined;
      y = 0;
      node.style.removeProperty("transform");
      node.style.removeProperty("will-change");
      shade?.style.removeProperty("opacity");
    };
    const down = (event: PointerEvent) => {
      if (!small.matches || event.pointerType === "mouse" || !event.isPrimary || pointer != null) return;
      const target = event.target as Element;
      if (!target.closest(".player-header, .player-art") || target.closest("button,a,input,textarea,select"))
        return;
      if (window.visualViewport && window.visualViewport.scale > 1) return;
      height = node.clientHeight;
      if (!height) return;
      // Picking up the player again during a return starts at its current position.
      cancelAnimationFrame(frame);
      node.style.animation = "none";
      node.style.willChange = "transform";
      pointer = event.pointerId;
      node.setPointerCapture(pointer);
      start = event.clientY - y;
      previous = event.clientY;
      sampled = event.timeStamp;
      velocity = 0;
    };
    const track = (event: PointerEvent) => {
      if (pointer !== event.pointerId) return;
      const dt = event.timeStamp - sampled;
      if (dt >= 8) {
        const speed = ((event.clientY - previous) * 1000) / dt;
        velocity = dt > 100 ? 0 : velocity * 0.3 + speed * 0.7;
        sampled = event.timeStamp;
        previous = event.clientY;
      }
      move(event.clientY - start);
    };
    const release = (event: PointerEvent) => {
      if (pointer !== event.pointerId) return;
      pointer = undefined;
      const speed = event.timeStamp - sampled > 100 ? 0 : Math.max(-3000, Math.min(3000, velocity));
      const dismiss =
        event.type === "pointerup" && (y > height * 0.38 || (!reduced.matches && y > 30 && speed > 650));
      if (reduced.matches || y === 0) {
        if (dismiss) close.current();
        else reset();
        return;
      }
      // Exact critically damped spring, in pixels/second. No integration drift
      // between 60 Hz and 120 Hz panels or when a frame is skipped.
      const target = dismiss ? height : 0;
      const initial = y - target;
      const frequency = dismiss ? 23 : 31;
      const started = performance.now();
      const settle = (now: number) => {
        const seconds = Math.max(0, (now - started) / 1000);
        const delta = (initial + (speed + frequency * initial) * seconds) * Math.exp(-frequency * seconds);
        move(target + delta);
        if (Math.abs(y - target) < 0.5 || seconds >= 0.55) {
          if (dismiss) close.current();
          else reset();
        } else frame = requestAnimationFrame(settle);
      };
      frame = requestAnimationFrame(settle);
    };
    node.addEventListener("pointerdown", down);
    node.addEventListener("pointermove", track);
    node.addEventListener("pointerup", release);
    node.addEventListener("pointercancel", release);
    node.addEventListener("lostpointercapture", release);
    small.addEventListener("change", reset);
    return () => {
      reset();
      node.removeEventListener("pointerdown", down);
      node.removeEventListener("pointermove", track);
      node.removeEventListener("pointerup", release);
      node.removeEventListener("pointercancel", release);
      node.removeEventListener("lostpointercapture", release);
      small.removeEventListener("change", reset);
    };
  }, []);
  return panel;
}
