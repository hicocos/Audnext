import { useState, type CSSProperties } from "react";
import { X } from "lucide-react";
import { BookCover, Dialog, GlassButton } from "@/components/glass";

// A small local sample keeps the surround related to the actual jacket.
// Favor ink over paper so a white cover doesn't turn the backdrop gray.
function jacketTone(image: HTMLImageElement) {
  try {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 16;
    const context = canvas.getContext("2d");
    if (!context) return;
    context.drawImage(image, 0, 0, 16, 16);
    const pixels = context.getImageData(0, 0, 16, 16).data;
    let r = 0,
      g = 0,
      b = 0;
    for (let i = 0; i < pixels.length; i += 4) {
      const [red, green, blue, alpha] = pixels.subarray(i, i + 4);
      const high = Math.max(red, green, blue);
      const low = Math.min(red, green, blue);
      if (alpha < 128 || high < 20 || high - low < 14) continue;
      const weight = ((high - low) / high) ** 2;
      r += red * weight;
      g += green * weight;
      b += blue * weight;
    }
    const peak = Math.max(r, g, b);
    if (!peak) return;
    const channel = (n: number) => Math.round((n / peak) * 122);
    return "rgb(" + [channel(r), channel(g), channel(b)].join(" ") + ")";
  } catch {
    // When pixel access is restricted, the image can still be displayed.
    return;
  }
}

interface Artwork {
  ratio: number;
  tone?: string;
  source: string;
}

export function BookArtwork({ url, title }: { url?: string; title: string }) {
  const [art, setArt] = useState<Artwork>();
  const [fallback, setFallback] = useState(false);
  const [failed, setFailed] = useState(false);
  const [viewer, setViewer] = useState<"loading" | "ready" | "failed">();
  // Thumbnails retain the original aspect ratio. Reuse the chosen image for
  // the blurred backdrop and fetch a full-size cover only on explicit zoom.
  const source = url && !failed ? url + (fallback ? "" : "/360") : undefined;
  const shape = art && art.ratio >= 0.9 ? (art.ratio > 1.14 ? "wide" : "square") : "portrait";

  return (
    <div
      className="book-art"
      data-shape={shape}
      style={{ "--jacket-tone": art?.tone, "--art-aspect": art?.ratio } as CSSProperties}
    >
      <div className="book-aura" aria-hidden="true">
        {art && <img alt="" src={art.source} decoding="async" />}
      </div>
      {source ? (
        <button
          type="button"
          className="book-original"
          aria-label="查看完整封面"
          onClick={() => setViewer(fallback ? "ready" : "loading")}
        >
          <img
            alt=""
            key={source}
            src={source}
            srcSet={fallback ? undefined : url + "/360 360w, " + url + "/480 480w"}
            sizes={fallback ? undefined : "(max-width: 639px) 100vw, 360px"}
            fetchPriority="high"
            decoding="async"
            onLoad={(event) => {
              const img = event.currentTarget;
              setArt({
                ratio: img.naturalWidth / img.naturalHeight,
                tone: jacketTone(img),
                source: img.currentSrc || img.src,
              });
            }}
            onError={() => {
              setArt(undefined);
              if (fallback) setFailed(true);
              else setFallback(true);
            }}
          />
        </button>
      ) : (
        <BookCover title={title} size="lg" className="book-standin" />
      )}
      <Dialog
        title="书目封面"
        open={!!viewer && !!source}
        onClose={() => setViewer(undefined)}
        className="jacket-viewer"
      >
        <GlassButton
          variant="ghost"
          size="icon"
          className="detail-round"
          aria-label="关闭封面"
          onClick={() => setViewer(undefined)}
        >
          <X />
        </GlassButton>
        {viewer === "loading" && <span role="status">正在加载原图…</span>}
        {viewer === "failed" && <span role="status">原图加载失败，正在显示预览图</span>}
        <img
          src={viewer === "failed" ? art?.source : url}
          alt={title + "的封面"}
          onLoad={() => setViewer((state) => (state === "loading" ? "ready" : state))}
          onError={() => setViewer((state) => (state === "loading" && art ? "failed" : undefined))}
        />
      </Dialog>
    </div>
  );
}
