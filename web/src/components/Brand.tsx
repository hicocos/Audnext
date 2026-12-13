import clsx from "clsx";

// Mirror the earcup and closed eye without sharing SVG IDs across instances.
const earcupAndEye = (
  <>
    <path d="M2 54.9C2 45.8 7.5 41.3 13 41.3Q17.85 41.3 20.95 46.5L20 70.9Q17.7 75.4 13 75.4C7.2 75.4 2 70.8 2 61.3Z" />
    <path d="M28.5 55.8C27.5 53.4 29.1 52.3 31 53.85C34.05 56.3 37.35 56.7 40.3 54.3C42.5 52.6 43.45 54.4 42.5 56.2C39.45 62.05 31.3 61.55 28.5 55.8Z" />
  </>
);

export function BrandMark({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 96 96" className={clsx("shrink-0", className)} fill="currentColor" aria-hidden="true">
      <path d="M10 48C10 25.8 26.4 8.5 48 8.5S86 25.8 86 48H80C79.55 29.8 65 15.6 48 15.6S16.45 29.8 16 48Z" />
      {earcupAndEye}
      <g transform="translate(96 0) scale(-1 1)">{earcupAndEye}</g>
      <g fill="none" stroke="currentColor" strokeLinejoin="round" strokeLinecap="round">
        <path
          strokeWidth="5.6"
          d="M48 38.9Q43.2 38.9 39 40Q32.5 32.05 28.65 31.1Q26.15 30.45 22.8 46.45C10.7 69.4 24.5 83.5 48 83.5C71.5 83.5 85.3 69.4 73.2 46.45Q69.85 30.45 67.35 31.1Q63.5 32.05 57 40Q52.8 38.9 48 38.9Z"
        />
        <path strokeWidth="3.6" d="M40 64.5Q44.25 69.1 48 63.35Q51.75 69.1 56 64.5" />
      </g>
      <path
        fill="var(--sunset)"
        d="M43.8 59.55C43.8 57.5 52.2 57.5 52.2 59.55C52.2 61.55 49.25 63.9 48 63.9S43.8 61.55 43.8 59.55Z"
      />
    </svg>
  );
}

export function siteTitle(name?: string) {
  return name?.trim() || "Audnext";
}

export function Wordmark({ name }: { name?: string }) {
  const title = siteTitle(name);
  return (
    <span className="wordmark">
      <BrandMark />
      <span className="truncate" title={title}>
        {title}
      </span>
    </span>
  );
}
