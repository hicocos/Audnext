import clsx from "clsx";
import { publicAsset } from "@/lib/assets";

export function BrandMark({ className }: { className?: string }) {
  return (
    <img
      src={publicAsset("logo.png")}
      alt=""
      width={40}
      height={40}
      className={clsx("shrink-0", className)}
    />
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
