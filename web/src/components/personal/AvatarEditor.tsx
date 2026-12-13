import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Camera, ImagePlus, Minus, Plus } from "lucide-react";
import { GlassButton, GlassModal } from "@/components/glass";
import { AccountAvatar } from "@/components/layout/AccountMenu";
import { useApp } from "@/contexts/AppContext";
import { useToast } from "@/contexts/ToastContext";
import { describeError } from "@/lib/api";

const SIZE = 256;
type Crop = { x: number; y: number; zoom: number };
const center = (): Crop => ({ x: 0, y: 0, zoom: 1 });

function draw(canvas: HTMLCanvasElement, source: ImageBitmap, crop: Crop) {
  const scale = (SIZE / Math.min(source.width, source.height)) * crop.zoom;
  const w = source.width * scale,
    h = source.height * scale;
  const dx = (w - SIZE) / 2,
    dy = (h - SIZE) / 2;
  crop.x = Math.min(dx, Math.max(-dx, crop.x));
  crop.y = Math.min(dy, Math.max(-dy, crop.y));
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

export function AvatarEditor() {
  const { profile, saveAvatar } = useApp();
  const { notify } = useToast();
  const [open, setOpen] = useState(false);
  const [source, setSource] = useState<ImageBitmap | null>(null);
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
    crop.current = center();
    if (zoom.current) zoom.current.value = "1";
    draw(canvas.current!, source, crop.current);
    return () => source.close();
  }, [source]);

  function close() {
    generation.current++;
    drag.current = null;
    setOpen(false);
    setReset(false);
    setSource(null);
    setLoading(false);
    setError("");
  }

  async function pick(file: File) {
    const version = ++generation.current;
    setLoading(false);
    setError("");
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
      setReset(false);
      setSource(bitmap);
    } catch {
      if (version === generation.current) setError("无法读取图片，请重新选择");
    } finally {
      if (version === generation.current) setLoading(false);
    }
  }

  function pan(x: number, y: number) {
    if (!source || busy) return;
    crop.current.x += x;
    crop.current.y += y;
    draw(canvas.current!, source, crop.current);
  }

  async function save() {
    if (busy || loading || !(reset || source)) return;
    setBusy(true);
    setError("");
    try {
      await saveAvatar(reset ? null : await jpeg(canvas.current!));
      notify(reset ? "已恢复默认头像" : "头像已更新", "success");
      close();
    } catch (reason) {
      setError(describeError(reason));
    } finally {
      setBusy(false);
    }
  }

  const changed = reset || Boolean(source);
  return (
    <>
      <button type="button" className="edit-avatar" aria-label="修改头像" onClick={() => setOpen(true)}>
        <AccountAvatar />
        <span>
          <Camera size={13} aria-hidden="true" />
        </span>
      </button>
      <GlassModal
        open={open}
        title="修改头像"
        size="sm"
        onClose={() => {
          if (!busy) close();
        }}
        footer={
          changed && (
            <>
              <GlassButton variant="ghost" disabled={busy} onClick={close}>
                取消
              </GlassButton>
              <GlassButton
                variant="tinted"
                loading={busy}
                disabled={loading}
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
              <p>拖动图片调整位置</p>
              <div className="avatar-zoom">
                <Minus size={16} aria-hidden="true" />
                <input
                  ref={zoom}
                  type="range"
                  aria-label="缩放头像"
                  min={1}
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
          ) : (
            <>
              <AccountAvatar initialOnly={reset} />
              <p>{reset ? "将恢复为用户名首字头像" : "支持 JPG、PNG 和 WebP"}</p>
            </>
          )}
          <input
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
            variant={changed ? "subtle" : "tinted"}
            disabled={busy}
            loading={loading}
            pendingLabel="正在读取"
            onClick={() => input.current?.click()}
          >
            <ImagePlus size={18} />
            {source ? "重新选择" : "选择图片"}
          </GlassButton>
          {profile?.avatar_id && !changed && (
            <GlassButton
              variant="ghost"
              disabled={loading}
              onClick={() => {
                setError("");
                setReset(true);
              }}
            >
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
    </>
  );
}
