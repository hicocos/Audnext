import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { ImagePlus, Link2, Minus, Plus, RotateCcw, Search } from "lucide-react";
import { GlassButton, GlassModal, GlassTabs } from "@/components/glass";
import { AvatarSearch, type SearchPerson } from "@/components/AvatarSearch";
import { AvatarLink } from "@/components/AvatarLink";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";
import { avatarLink } from "@/lib/entityAvatar";
import "@/styles/avatar.css";

const SIZE = 256;
type Crop = { x: number; y: number; zoom: number };
const center = (): Crop => ({ x: 0, y: 0, zoom: 1 });

function draw(canvas: HTMLCanvasElement, source: ImageBitmap, crop: Crop) {
  const scale = (SIZE / Math.min(source.width, source.height)) * crop.zoom;
  const w = source.width * scale,
    h = source.height * scale;
  const dx = (w - SIZE) / 2,
    dy = (h - SIZE) / 2;
  crop.x = dx > 0 ? Math.min(dx, Math.max(-dx, crop.x)) : 0;
  crop.y = dy > 0 ? Math.min(dy, Math.max(-dy, crop.y)) : 0;
  const context = canvas.getContext("2d")!;
  context.fillStyle = "#f7f8f5";
  context.fillRect(0, 0, SIZE, SIZE);
  context.imageSmoothingQuality = "high";
  context.drawImage(source, crop.x - dx, crop.y - dy, w, h);
}

function jpeg(canvas: HTMLCanvasElement) {
  return new Promise<Blob>((resolve, reject) =>
    canvas.toBlob(
      (blob) => (blob ? resolve(blob) : reject(new Error("生成头像失败，请换一张图片"))),
      "image/jpeg",
      0.92,
    ),
  );
}

interface AvatarDialogProps {
  title: string;
  subtitle?: string;
  current: (reset: boolean) => ReactNode;
  resetHint?: string;
  finder?: SearchPerson;
  link?: { url: string | null; save: (url: string) => Promise<void> };
  onSave: (image: Blob | null) => Promise<void>;
  onClose: () => void;
}

export function AvatarDialog({
  title,
  subtitle,
  current,
  resetHint,
  link,
  finder,
  onSave,
  onClose,
}: AvatarDialogProps) {
  const { notify } = useToast();
  const [mode, setMode] = useState<"upload" | "link" | "search">(link?.url ? "link" : "upload");
  const [draft, setDraft] = useState(link?.url ?? "");
  const [readyUrl, setReadyUrl] = useState("");
  const [source, setSource] = useState<ImageBitmap | null>(null);
  const [credit, setCredit] = useState("");
  const [reset, setReset] = useState(false);
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const zoom = useRef<HTMLInputElement>(null);
  const crop = useRef(center());
  const drag = useRef<{ id: number; x: number; y: number } | null>(null);
  const generation = useRef(0);

  useEffect(
    () => () => {
      generation.current++;
    },
    [],
  );
  useLayoutEffect(() => {
    if (!source) return;
    if (zoom.current) zoom.current.value = "1";
    draw(canvas.current!, source, crop.current);
    return () => source.close();
  }, [source]);

  function selectImage(bitmap: ImageBitmap, label = "") {
    crop.current = center();
    // Keep the initial square identical to the search thumbnail's 50% 10%
    // alignment. Center-cropping a tall portrait can cut off the head.
    if (label && bitmap.height > bitmap.width) {
      crop.current.y = (bitmap.height / bitmap.width - 1) * SIZE * 0.4;
    }
    setCredit(label);
    setSource(bitmap);
  }

  async function pick(file: File) {
    const version = ++generation.current;
    setLoading(false);
    setError("");
    setSource(null);
    setCredit("");
    if (!["image/jpeg", "image/png", "image/webp"].includes(file.type))
      return setError("请选择 JPG、PNG 或 WebP 图片");
    if (file.size > 16 * 1024 * 1024) return setError("请选择不超过 16 MB 的图片");
    setLoading(true);
    try {
      const bitmap = await createImageBitmap(file);
      if (version !== generation.current) return bitmap.close();
      if (bitmap.width * bitmap.height > 64_000_000) {
        bitmap.close();
        return setError("图片尺寸过大，请缩小后再试");
      }
      selectImage(bitmap);
    } catch {
      if (version === generation.current) setError("无法读取图片，请重新选择");
    } finally {
      if (version === generation.current) setLoading(false);
    }
  }

  // Pasting is an explicit alternative to saving a web image to disk.
  // Never ask for clipboard read permission or inspect clipboard text.
  useEffect(() => {
    if (!link || busy || loading || reset) return;
    function paste(event: ClipboardEvent) {
      const file = event.clipboardData?.files[0];
      if (!file?.type.startsWith("image/")) return;
      event.preventDefault();
      setMode("upload");
      void pick(file);
    }
    document.addEventListener("paste", paste);
    return () => document.removeEventListener("paste", paste);
  });

  function pan(x: number, y: number) {
    if (!source || busy) return;
    crop.current.x += x;
    crop.current.y += y;
    draw(canvas.current!, source, crop.current);
  }

  const byLink = mode === "link" && !!link;
  const bySearch = mode === "search" && !!finder;
  const changed =
    reset ||
    (!bySearch &&
      (byLink ? !!readyUrl && readyUrl !== link.url && readyUrl === avatarLink(draft) : !!source));
  const canSave = changed && !loading;
  // A published image can already be a tightly cropped portrait. Allow
  // shrinking a non-square search selection to fit the full picture.
  const minZoom =
    credit && source
      ? Math.ceil((100 * Math.min(source.width, source.height)) / Math.max(source.width, source.height)) / 100
      : 1;

  async function save() {
    if (busy || !canSave) return;
    setBusy(true);
    setError("");
    try {
      if (reset) await onSave(null);
      else if (byLink) await link.save(readyUrl);
      else {
        const version = generation.current;
        const blob = await jpeg(canvas.current!);
        if (generation.current !== version) return;
        await onSave(blob);
      }
      notify(reset ? "已恢复默认头像" : "头像已更新", "success");
      onClose();
    } catch (reason) {
      setError(describeError(reason));
    } finally {
      setBusy(false);
    }
  }

  return (
    <GlassModal
      open
      title={title}
      subtitle={subtitle}
      size={bySearch ? "md" : "sm"}
      onClose={() => {
        if (!busy) onClose();
      }}
      footer={
        (changed || byLink) && (
          <>
            <GlassButton variant="ghost" disabled={busy} onClick={onClose}>
              取消
            </GlassButton>
            <GlassButton
              variant="tinted"
              loading={busy}
              disabled={!canSave}
              pendingLabel="正在保存"
              onClick={save}
            >
              {reset ? "确认恢复" : "保存头像"}
            </GlassButton>
          </>
        )
      }
    >
      <div className="avatar-preview">
        {link && !reset && (
          <div className="w-full" inert={busy || loading}>
            <GlassTabs<typeof mode>
              value={mode}
              onChange={(value) => {
                if (value === mode) return;
                setMode(value);
                setError("");
                setReadyUrl("");
              }}
              items={[
                { value: "upload", label: "上传图片", icon: <ImagePlus size={16} /> },
                { value: "link", label: "图片直链", icon: <Link2 size={16} /> },
                ...(finder
                  ? [{ value: "search" as const, label: "找头像", icon: <Search size={16} /> }]
                  : []),
              ]}
              ariaLabel="头像来源"
              className={finder ? "w-full avatar-tabs" : "w-full"}
            />
          </div>
        )}
        {reset ? (
          <>
            {current(true)}
            <p>{resetHint}</p>
          </>
        ) : byLink ? (
          <AvatarLink
            value={draft}
            busy={busy}
            fallback={current(true)}
            onChange={(text) => {
              setDraft(text);
              setError("");
              setReadyUrl("");
            }}
            onReady={setReadyUrl}
          />
        ) : null}
        {finder && !reset && (
          <AvatarSearch
            person={finder}
            active={bySearch}
            onPick={(bitmap, label) => {
              generation.current++;
              selectImage(bitmap, label);
              setMode("upload");
              setError("");
            }}
          />
        )}
        {/* Preserve the crop while comparing a link or other results. */}
        <div className="avatar-upload" hidden={reset || byLink || bySearch}>
          {source ? (
            <>
              <canvas
                ref={canvas}
                width={SIZE}
                height={SIZE}
                tabIndex={0}
                role="img"
                aria-label="头像预览，拖动或按方向键调整位置"
                onPointerDown={(event) => {
                  if (!event.isPrimary || event.button !== 0 || busy) return;
                  event.currentTarget.setPointerCapture(event.pointerId);
                  drag.current = { id: event.pointerId, x: event.clientX, y: event.clientY };
                }}
                onPointerMove={(event) => {
                  const point = drag.current;
                  if (point?.id !== event.pointerId) return;
                  const scale = SIZE / event.currentTarget.getBoundingClientRect().width;
                  pan((event.clientX - point.x) * scale, (event.clientY - point.y) * scale);
                  point.x = event.clientX;
                  point.y = event.clientY;
                }}
                onLostPointerCapture={() => {
                  drag.current = null;
                }}
                onKeyDown={(event) => {
                  const step = event.shiftKey ? 16 : 4;
                  switch (event.key) {
                    case "ArrowLeft":
                      pan(-step, 0);
                      break;
                    case "ArrowRight":
                      pan(step, 0);
                      break;
                    case "ArrowUp":
                      pan(0, -step);
                      break;
                    case "ArrowDown":
                      pan(0, step);
                      break;
                    default:
                      return;
                  }
                  event.preventDefault();
                }}
              />
              {credit && <p className="line-clamp-2 break-all text-[var(--ink-secondary)]">{credit}</p>}
              <p>{minZoom < 1 ? "拖动调整位置，缩小可保留更多画面" : "拖动图片调整位置"}</p>
              <div className="avatar-zoom">
                <Minus size={16} aria-hidden="true" />
                <input
                  ref={zoom}
                  type="range"
                  aria-label="缩放头像"
                  min={minZoom}
                  max={4}
                  step={0.01}
                  defaultValue={1}
                  disabled={busy}
                  onChange={(event) => {
                    const value = Number(event.currentTarget.value);
                    const factor = value / crop.current.zoom;
                    crop.current = { zoom: value, x: crop.current.x * factor, y: crop.current.y * factor };
                    draw(canvas.current!, source, crop.current);
                  }}
                />
                <Plus size={16} aria-hidden="true" />
              </div>
            </>
          ) : reset || byLink || bySearch ? null : (
            <>
              {current(false)}
              <p>{link ? "可选择或粘贴 JPG、PNG 和 WebP 图片" : "支持 JPG、PNG 和 WebP"}</p>
            </>
          )}
          <input
            disabled={busy || loading || reset || byLink || bySearch}
            ref={input}
            type="file"
            hidden
            accept="image/jpeg,image/png,image/webp"
            aria-label="头像图片"
            onChange={(event) => {
              const file = event.currentTarget.files?.[0];
              event.currentTarget.value = "";
              if (file) void pick(file);
            }}
          />
          <GlassButton
            variant={source ? "subtle" : "tinted"}
            disabled={busy}
            loading={loading}
            pendingLabel="正在读取"
            onClick={() => input.current?.click()}
          >
            <ImagePlus size={18} />
            {source ? "重新选择" : "选择图片"}
          </GlassButton>
        </div>
        {resetHint && !reset && !bySearch && (
          <GlassButton
            variant="ghost"
            disabled={loading || busy}
            onClick={() => {
              setError("");
              setReset(true);
            }}
          >
            <RotateCcw size={15} />
            恢复默认头像
          </GlassButton>
        )}
        {error && (
          <p role="alert" className="text-[var(--danger)]">
            {error}
          </p>
        )}
      </div>
    </GlassModal>
  );
}
