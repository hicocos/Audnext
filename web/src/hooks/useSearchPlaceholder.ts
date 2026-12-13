import { useLayoutEffect, useState, type RefObject } from "react";

// The same field can share a row with chips, filters or a layout picker.
// Measure the writing space, not the viewport. Keep the full accessible name.
export function useSearchPlaceholder(input: RefObject<HTMLInputElement | null>, title: string) {
  const [rooms, setRooms] = useState(Infinity);
  useLayoutEffect(() => {
    const field = input.current;
    if (!field) return;
    function fit() {
      if (!field) return;
      const style = getComputedStyle(field);
      const width = field.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      setRooms(Math.floor((width - 1) / parseFloat(style.fontSize)));
    }
    const observer = new ResizeObserver(fit);
    observer.observe(field);
    fit();
    return () => observer.disconnect();
  }, [input]);

  if (rooms >= title.length) return title;
  if (rooms >= 6 && title.includes("书名")) return "书名、作者";
  if (rooms >= 4 && title.includes("书名")) return "搜索书目";
  return "搜索";
}
