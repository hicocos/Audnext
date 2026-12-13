import { Heart } from "lucide-react";

export function SaveHeart({ saved, changed }: { saved: boolean; changed: boolean }) {
  return (
    <span className="save-heart" data-pop={(saved && changed) || undefined} aria-hidden="true">
      <Heart size={17} />
      {saved && changed && <i />}
    </span>
  );
}

export function RibbonMark({ saved = false, size = 18 }: { saved?: boolean; size?: number }) {
  const shape = "M7 3h10a2 2 0 0 1 2 2v16l-7-4-7 4V5a2 2 0 0 1 2-2Z";
  return (
    <svg
      className="ribbon-mark"
      data-saved={saved || undefined}
      viewBox="0 0 24 24"
      width={size}
      height={size}
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={shape} />
      <path className="ribbon-plus" d="M9 10h6m-3-3v6" />
      <path className="ribbon-fill" d={shape} fill="currentColor" />
      <path className="ribbon-tick" d="M9 10l2 2 4-4" stroke="var(--ribbon-cut, var(--paper))" />
    </svg>
  );
}
