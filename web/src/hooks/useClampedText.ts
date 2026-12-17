import { useLayoutEffect, useRef, useState } from "react";

function isClipped(element: HTMLElement) {
  if (element.scrollWidth > element.clientWidth + 1) return true;
  // Chinese fonts may extend a few pixels beyond the line box, even for
  // one short title. An actual line clamp hides at least one more line.
  const extra = element.scrollHeight - element.clientHeight;
  return extra > 1 && extra > parseFloat(getComputedStyle(element).lineHeight) / 2;
}

/** Recheck on content, size and font changes. A font swap can change the
 * number of hidden lines without resizing the clamped element itself. */
export function useClampedText<T extends HTMLElement>(
  content: unknown,
  { selector, defaultExpanded = false }: { selector?: string; defaultExpanded?: boolean } = {},
) {
  const ref = useRef<T>(null);
  const [expanded, setExpanded] = useState(defaultExpanded);
  const [clipped, setClipped] = useState(false);
  useLayoutEffect(() => {
    const root = ref.current;
    if (!root || (expanded && !defaultExpanded)) return;
    const targets = selector ? Array.from(root.querySelectorAll<HTMLElement>(selector)) : [root];
    const measure = () => {
      if (!root.clientHeight) return;
      // Measure the actual collapsed CSS before paint, then restore the open
      // view. Short credits shouldn't offer a button that changes nothing.
      if (expanded) root.removeAttribute("data-expanded");
      const clipped = targets.some(isClipped);
      if (expanded) root.setAttribute("data-expanded", "true");
      setClipped(clipped);
    };
    const observer = new ResizeObserver(measure);
    for (const element of targets) observer.observe(element);
    document.fonts.addEventListener("loadingdone", measure);
    measure();
    return () => {
      observer.disconnect();
      document.fonts.removeEventListener("loadingdone", measure);
    };
  }, [content, expanded, selector, defaultExpanded]);
  return { ref, expanded, canExpand: clipped, toggle: () => setExpanded((open) => !open) };
}
