import { useState, type CSSProperties } from "react";
import { X } from "lucide-react";
import { BookCover, Dialog, GlassButton } from "@/components/glass";

type JacketTone = "silver" | "pine" | "iris" | "fjord";

// Use the cover's hue to choose a palette. The theme controls brightness,
// so even a nearly black jacket gets a light surround in day mode.
function jacketTone(image: HTMLImageElement): JacketTone | undefined {
  try {
    const canvas = document.createElement("canvas");
    const size = 64;
    canvas.width = canvas.height = size;
    const context = canvas.getContext("2d");
    if (!context) return;
    context.imageSmoothingQuality = "high";
    context.drawImage(image, 0, 0, size, size);
    const { data: pixels } = context.getImageData(0, 0, size, size);
    let r = 0,
      g = 0,
      b = 0;
    for (let i = 0; i < pixels.length; i += 4) {
      const red = pixels[i];
      const green = pixels[i + 1];
      const blue = pixels[i + 2];
      const high = Math.max(red, green, blue);
      const low = Math.min(red, green, blue);
      if (pixels[i + 3] < 128 || high < 20 || high - low < 14) continue;
      const weight = ((high - low) / high) ** 2;
      r += red * weight;
      g += green * weight;
      b += blue * weight;
    }
    // A grayscale cover still has alpha. All zeroes mean a blank canvas.
    if (!r && !g && !b) return pixels.some((value) => value !== 0) ? "silver" : undefined;
    if (g >= r && g >= b) return "pine";
    // Purple needs both red and blue to stand out against green.
    if (Math.min(r, b) > g + (Math.max(r, b) - g) * 0.35) return "iris";
    return b > r ? "fjord" : "silver";
  } catch {
    // When pixel access is restricted, the image can still be displayed.
    return;
  }
}

interface Artwork {
  ratio: number;
  tone?: JacketTone;
  source: string;
}

export function BookArtwork({ url, title }: { url?: string; title: string }) {
  const [art, setArt] = useState<Artwork>();
  const [fallback, setFallback] = useState(false);
  const [failed, setFailed] = useState(false);
  const [viewer, setViewer] = useState<"loading" | "ready" | "failed">();
  // The chosen thumbnail doubles as the fallback in the full-screen viewer.
  const source = url && !failed ? url + (fallback ? "" : "/360") : undefined;
  const shape = art && art.ratio >= 0.9 ? (art.ratio > 1.14 ? "wide" : "square") : "portrait";

  async function readArtwork(img: HTMLImageElement) {
    const loaded = img.currentSrc || img.src;
    const current = () => img.isConnected && (img.currentSrc || img.src) === loaded && img.naturalHeight > 0;
    // WebKit can fire load before an asynchronously decoded image has
    // pixels available to draw. Retry a blank sample once after layout.
    try {
      await img.decode();
    } catch {
      // A failed or replaced image is handled by onError / the next load.
      return;
    }
    if (!current()) return;
    let tone = jacketTone(img);
    if (!tone) {
      await new Promise<number>((resolve) => requestAnimationFrame(resolve));
      if (!current()) return;
      tone = jacketTone(img);
    }
    setArt({ ratio: img.naturalWidth / img.naturalHeight, tone, source: loaded });
  }

  return (
    <div
      className="book-art"
      data-shape={shape}
      data-tone={art?.tone}
      style={{ "--art-aspect": art?.ratio } as CSSProperties}
    >
      <div className="book-aura" aria-hidden="true" />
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
            sizes={fallback ? undefined : "(max-width: 639px) 70vw, 360px"}
            fetchPriority="high"
            decoding="async"
            onLoad={(event) => void readArtwork(event.currentTarget)}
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
