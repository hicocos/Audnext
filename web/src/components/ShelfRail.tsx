import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";

export function ShelfRail({
  title,
  action,
  children,
}: {
  title: string;
  action?: ReactNode;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const id = useId();
  const [edges, setEdges] = useState({ left: false, right: false });
  useLayoutEffect(() => {
    const row = ref.current!;
    const update = () => {
      const left = row.scrollLeft > 2;
      const right = row.scrollWidth > row.scrollLeft + row.clientWidth + 2;
      setEdges((prev) => (prev.left === left && prev.right === right ? prev : { left, right }));
    };
    const observer = new ResizeObserver(update);
    observer.observe(row);
    row.addEventListener("scroll", update, { passive: true });
    update();
    return () => {
      observer.disconnect();
      row.removeEventListener("scroll", update);
    };
  }, [children]);
  const move = (direction: 1 | -1) => {
    const row = ref.current!;
    const step =
      row.children[1]?.getBoundingClientRect().left - row.children[0]?.getBoundingClientRect().left;
    if (!step) return;
    row.scrollBy({
      left: direction * Math.floor((row.clientWidth + 12) / step) * step,
      behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth",
    });
  };
  return (
    <section>
      <div className="shelf-heading">
        <h2 id={id}>{title}</h2>
        <div className="flex items-center gap-1">
          {action}
          {(edges.left || edges.right) && (
            <div className="shelf-nav">
              <button
                type="button"
                aria-label={title + "，上一组"}
                disabled={!edges.left}
                onClick={() => move(-1)}
              >
                <ChevronLeft size={18} />
              </button>
              <button
                type="button"
                aria-label={title + "，下一组"}
                disabled={!edges.right}
                onClick={() => move(1)}
              >
                <ChevronRight size={18} />
              </button>
            </div>
          )}
        </div>
      </div>
      <div className="shelf-rail" ref={ref} role="group" aria-labelledby={id}>
        {children}
      </div>
    </section>
  );
}
