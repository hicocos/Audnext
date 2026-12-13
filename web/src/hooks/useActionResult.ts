import { useCallback, useEffect, useRef, useState } from "react";
import type { ActionResult } from "@/components/glass/GlassButton";

// Only callers with a confirmed response set a result. A second action cancels
// the previous hold so its timer cannot clear the new feedback.
export function useActionResult() {
  const [result, setResult] = useState<ActionResult>();
  const timer = useRef<number | undefined>(undefined);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      window.clearTimeout(timer.current);
    };
  }, []);
  const report = useCallback((next?: ActionResult) => {
    if (!mounted.current) return;
    window.clearTimeout(timer.current);
    setResult(next);
    if (next) timer.current = window.setTimeout(() => setResult(undefined), 1800);
  }, []);
  return [result, report] as const;
}
