// Decorative contours independent of the seek bar and measured listening data.
const paths = Array.from({ length: 19 }, (_, i) => {
  const d = i - 9;
  return `M-12 ${97 + d * 1.3}
    C70 ${53 - d * 1.5} 93 ${197 + d * 2.8} 188 ${103 + d}
    S297 ${14 - d * 2.3} 353 ${98 + d * 1.3}
    S457 ${201 + d * 2} 521 ${94 - d * 1.8}
    S595 ${45 + d} 636 ${102 + d * 1.4}`;
});
export function Waveform() {
  return (
    <svg
      aria-hidden="true"
      focusable="false"
      className="waveform"
      viewBox="0 0 620 200"
      preserveAspectRatio="none"
      fill="none"
      stroke="currentColor"
    >
      {paths.map((d, i) => (
        <path d={d} key={i} vectorEffect="non-scaling-stroke" strokeWidth={i % 6 ? 0.7 : 1.15} />
      ))}
    </svg>
  );
}
