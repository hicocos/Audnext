import { useCallback, useLayoutEffect, useRef } from "react";

/** The sheet and the player move independently. Only a header or the cover
 * accepts a pull, leaving scrolling, seeking and rulers to their own gestures. */
export function usePlayerPull(collapse: () => void, kind: "player" | "sheet" | null) {
  const surface = useRef<HTMLDivElement>(null);
  const close = useRef(collapse);
  const request = useRef<() => void>(undefined);
  const dismiss = useCallback(() => request.current?.(), []);
  useLayoutEffect(() => {
    close.current = collapse;
  }, [collapse]);

  useLayoutEffect(() => {
    const node = surface.current;
    if (!node || !kind) return;
    const sheet = kind === "sheet";
    const shade = node.parentElement?.querySelector<HTMLElement>(
      sheet ? ".player-sheet-shade" : ".player-shade",
    );
    if (!shade) return;
    const handle = sheet ? ".player-sheet-grip, .player-option-title" : ".player-header, .player-art";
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
      // Hiding the on-screen keyboard can change the height mid-dismissal.
      const progress = y / height;
      node.style.transform = "translate3d(0," + progress * 100 + "%,0)";
      shade.style.opacity = String(1 - progress);
    };
    const reset = () => {
      cancelAnimationFrame(frame);
      pointer = undefined;
      y = 0;
      node.style.removeProperty("transform");
      node.style.removeProperty("will-change");
      shade.style.removeProperty("opacity");
    };
    const takeOver = () => {
      // Interrupt the entrance or spring from the visible position, even if
      // the user closes the sheet before its opening animation has finished.
      cancelAnimationFrame(frame);
      height = node.offsetHeight;
      if (sheet) {
        y = Math.max(0, node.getBoundingClientRect().bottom - shade.getBoundingClientRect().bottom);
        shade.style.animation = "none";
      }
      node.style.animation = "none";
      node.style.willChange = "transform";
      if (height) move(y);
    };
    const preventFling = (event: TouchEvent) => {
      if (pointer != null && y > 0 && event.touches.length === 1 && event.cancelable) event.preventDefault();
    };
    const down = (event: PointerEvent) => {
      if (!sheet && (!small.matches || event.pointerType === "mouse")) return;
      if (event.button !== 0 || !event.isPrimary || pointer != null || node.inert) return;
      const target = event.target as Element;
      if (!target.closest(handle) || target.closest("button,a,input,textarea,select,label")) return;
      if (window.visualViewport && window.visualViewport.scale > 1) return;
      takeOver();
      if (!height) return;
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
    const settle = (leaving: boolean, speed: number) => {
      cancelAnimationFrame(frame);
      pointer = undefined;
      if (leaving && sheet) node.inert = true;
      const target = leaving ? height : 0;
      if (reduced.matches || y === target) {
        if (leaving) close.current();
        else reset();
        return;
      }
      // Exact critically damped spring, in pixels/second. No integration drift
      // between 60 Hz and 120 Hz panels or when a frame is skipped.
      const initial = y - target;
      const frequency = sheet ? 39 : leaving ? 23 : 31;
      const started = performance.now();
      const step = (now: number) => {
        const seconds = Math.max(0, (now - started) / 1000);
        const delta = (initial + (speed + frequency * initial) * seconds) * Math.exp(-frequency * seconds);
        move(target + delta);
        if (Math.abs(y - target) < 0.5 || seconds >= 0.55) {
          if (leaving) close.current();
          else reset();
        } else frame = requestAnimationFrame(step);
      };
      frame = requestAnimationFrame(step);
    };
    const release = (event: PointerEvent) => {
      if (pointer !== event.pointerId) return;
      const speed = event.timeStamp - sampled > 100 ? 0 : Math.max(-3000, Math.min(3000, velocity));
      const distance = sheet ? Math.min(height * 0.33, 120) : height * 0.38;
      const leaving =
        event.type === "pointerup" && (y > distance || (!reduced.matches && y > 30 && speed > 650));
      settle(leaving, speed);
    };
    if (sheet) {
      request.current = () => {
        if (node.inert) return;
        takeOver();
        settle(true, 0);
      };
    }
    // Limit the non-passive listener to the drag handles, never the list.
    const handles = node.querySelectorAll<HTMLElement>(handle);
    for (const el of handles) el.addEventListener("touchmove", preventFling, { passive: false });
    node.addEventListener("pointerdown", down);
    node.addEventListener("pointermove", track);
    node.addEventListener("pointerup", release);
    node.addEventListener("pointercancel", release);
    node.addEventListener("lostpointercapture", release);
    if (!sheet) small.addEventListener("change", reset);
    return () => {
      request.current = undefined;
      for (const el of handles) el.removeEventListener("touchmove", preventFling);
      reset();
      node.removeEventListener("pointerdown", down);
      node.removeEventListener("pointermove", track);
      node.removeEventListener("pointerup", release);
      node.removeEventListener("pointercancel", release);
      node.removeEventListener("lostpointercapture", release);
      small.removeEventListener("change", reset);
    };
  }, [kind]);
  return { surface, dismiss };
}
