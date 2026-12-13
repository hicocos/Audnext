import { memo, useEffect, useState } from "react";
import clsx from "clsx";
import { coverSrcSet } from "@/lib/format";
import "@/styles/book.css";

interface BookCoverProps {
  url?: string | null;
  title: string;
  size?: "xs" | "sm" | "md" | "lg";
  sizes?: string;
  className?: string;
  priority?: boolean;
}

const sizes = {
  xs: "42px",
  sm: "60px",
  md: "(max-width: 575px) 44vw, (max-width: 800px) 30vw, (max-width: 1024px) 23vw, 190px",
  lg: "(max-width: 639px) 144px, 210px",
};

// Abstract paper jackets for items without artwork. Colour, type layout and
// motif use separate bits of the same stable hash across the shelf and player.
const spot = "var(--foil)";
const motifs = [
  <g>
    <circle cx="116" cy="39" r="20" fill={spot} />
    <path d="M22 124V22L82 81V4l68 64v56M29 123V39l53 52v32m7 0V21l54 52v50" fillRule="evenodd" />
    <path d="m0 124 64-50v50m21-2 74-47v47" opacity=".3" />
    <path d="M14 109h142M14 116h142" fill="none" stroke={spot} strokeWidth="1.5" />
  </g>,
  <g>
    <circle cx="86" cy="68" r="42" fill={spot} />
    <path d="M-1 116 41 36l19 58 26-28 15 13L127 3l34 98v23H-1" opacity=".7" />
    <path d="m0 84 38 16 28-23 27 23 32-76 35 73v23H0" />
    <path d="M7 111q50-4 60-10t50-24M9 115q62-5 75-14l26-13" stroke={spot} strokeWidth="1" fill="none" />
  </g>,
  <g>
    <circle cx="79" cy="67" r="53" fill={spot} />
    <circle cx="79" cy="67" r="34" fill="var(--jacket-bg)" />
    <path d="M0 74h160v50H0z" />
    <path
      d="M84 94a15 15 0 0 0 16-15h-31a15 15 0 0 0 15 15M12 101h138M20 107h116M51 113h92"
      fill={spot}
      stroke={spot}
      strokeWidth="1"
    />
    <path d="M85 34v39H60z" />
    <path d="M87 49v24h15z" />
  </g>,
  <g>
    <path
      d="M-3 116C60 93 47 44 159 0M5 112C54 95 70 63 84 22M50 86Q92 73 125 86M92 36l5-33M111 24l48 7"
      stroke="currentColor"
      fill="none"
      strokeWidth="3"
    />
    <path d="M53 88Q15 60 41 27q24 21 12 61m-17 11Q9 61 6 79q5 14 30 20m34-37q7-33-19-50-5 30 19 50m12 16q17 31 45 14Q96 74 82 78M89 46q43 16 55-4-40-8-55 4" />
    <g fill={spot}>
      <circle cx="98" cy="17" r="8" />
      <circle cx="111" cy="15" r="7" />
      <circle cx="94" cy="5" r="6" />
      <circle cx="131" cy="83" r="12" />
      <circle cx="142" cy="91" r="7" />
      <circle cx="84" cy="27" r="4" />
    </g>
  </g>,
  <g>
    <path d="M0 113h160v9H0zM30 112V54a55 55 0 1 1 110 0v58z" opacity=".24" />
    <path d="M48 116V59a37 37 0 1 1 74 0v57z" />
    <circle cx="85" cy="55" r="18" fill={spot} />
    <path d="M16 111h137M22 104h125M31 97h110M43 90h86M52 83h65" stroke="var(--jacket-bg)" strokeWidth="3" />
  </g>,
  <g>
    <circle cx="116" cy="28" r="23" fill={spot} />
    <path d="M6 69q22-23 53 5t56 4q26-17 54-2v50H6" opacity=".48" />
    <path d="M0 85q18-20 47-3c33 22 51 24 78 2q20-14 40 6v32H0" />
    <path
      d="M10 80q26-7 54 11t63-1q10-6 34-1M10 87q26-7 54 11t63-1q10-6 34-1M10 94q26-7 54 11t63-1q10-6 34-1M10 101q26-7 54 11t63-1q10-6 34-1"
      fill="none"
      stroke="var(--jacket-bg)"
      strokeWidth="1.4"
    />
    <path d="m38 32 10 5 7-11-6 14zm22 9 10 4 9-10-8 13z" />
  </g>,
  <g>
    <circle cx="28" cy="93" r="82" fill={spot} />
    <path d="M0 118 159 0v120H0" opacity=".44" />
    <path d="M0 119 133 51v69H0M148 120V14h4v106z" />
    <path d="M17 120 130 74v46z" fill="var(--jacket-bg)" opacity=".55" />
    <path d="M130 88v32H63z" />
  </g>,
  <g>
    <circle cx="89" cy="57" r="27" fill={spot} />
    <g fill="none" stroke="currentColor" strokeWidth="1.8" transform="rotate(-27 89 58)">
      <ellipse cx="89" cy="58" rx="70" ry="33" />
      <ellipse cx="89" cy="58" rx="85" ry="40" />
      <ellipse cx="89" cy="58" rx="105" ry="48" />
      <ellipse cx="89" cy="58" rx="127" ry="57" />
    </g>
    <circle cx="34" cy="59" r="6" />
    <circle cx="144" cy="80" r="5" />
  </g>,
];

function BookJacket({ title }: { title: string }) {
  let seed = 2166136261;
  for (const c of title) seed = Math.imul(seed ^ c.codePointAt(0)!, 16777619) >>> 0;
  const motif = (seed >>> 12) & 7;
  const vertical = /^[\p{Script=Han}]{2,5}$/u.test(title) && (motif === 7 || motif === 5 || motif === 4);
  return (
    <div
      className={clsx("book-jacket", "jacket-" + (((seed >>> 17) ^ seed) & 7), vertical && "vertical-jacket")}
    >
      <span>{title}</span>
      <svg viewBox="0 0 160 120" width="160" height="120" preserveAspectRatio="xMidYMax slice">
        {motifs[motif]}
      </svg>
    </div>
  );
}

// Titles are already present in the surrounding link or player, so covers are decorative.
export const BookCover = memo(function BookCover({
  url,
  title,
  size = "md",
  sizes: widthHint,
  className,
  priority,
}: BookCoverProps) {
  const [failed, setFailed] = useState<string>();
  useEffect(() => {
    if (!failed) return;
    // A busy thumbnail service must not turn a shelf into dozens of full
    // image downloads. Only retry failed previews when connectivity returns.
    const retry = () => setFailed(undefined);
    window.addEventListener("online", retry, { once: true });
    return () => window.removeEventListener("online", retry);
  }, [failed]);
  return (
    <div aria-hidden="true" className={clsx("book-cover", "cover-" + size, className)}>
      {url && failed !== url ? (
        <img
          key={url}
          src={url + "/240"}
          alt=""
          srcSet={coverSrcSet(url)}
          sizes={widthHint ?? sizes[size]}
          loading={priority ? "eager" : "lazy"}
          fetchPriority={priority ? "high" : "auto"}
          decoding="async"
          onError={() => setFailed(url)}
        />
      ) : (
        <BookJacket title={title} />
      )}
    </div>
  );
});
