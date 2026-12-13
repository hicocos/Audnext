import { useEffect } from "react";

/** Keep the current control in view when a rotation or split view reflows the page. */
export function useResponsiveFocus() {
  useEffect(() => {
    let width = window.innerWidth;
    let target: HTMLElement | null = null;
    let visible = false;
    // A user may deliberately scroll away from a focused field. Don't pull them back.
    const observer = new IntersectionObserver((entries) => {
      for (const entry of entries) {
        if (entry.target === target) visible = entry.isIntersecting;
      }
    });
    const track = () => {
      observer.disconnect();
      const active = document.activeElement;
      target =
        active instanceof HTMLElement && active.matches("main :focus") && !active.closest("dialog")
          ? active
          : null;
      visible = !!target;
      if (target) observer.observe(target);
    };
    const reflow = () => {
      // Height-only changes include the mobile keyboard and browser toolbars.
      if (window.innerWidth === width) return;
      width = window.innerWidth;
      if (visible && target && target === document.activeElement) {
        target.scrollIntoView({ block: "nearest", inline: "nearest", behavior: "instant" });
      }
    };
    track();
    document.addEventListener("focusin", track);
    window.addEventListener("resize", reflow);
    return () => {
      observer.disconnect();
      document.removeEventListener("focusin", track);
      window.removeEventListener("resize", reflow);
    };
  }, []);
}
