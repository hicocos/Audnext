import { useEffect, useState, type ReactNode } from "react";
import { LoaderCircle, RefreshCw } from "lucide-react";
import { GlassButton, GlassInput } from "@/components/glass";
import { avatarLink } from "@/lib/entityAvatar";

interface PreviewProps {
  url: string;
  fallback: ReactNode;
  onReady: (url: string) => void;
}

// Each address has its own mounted preview. A slow previous response must
// never enable Save for an unverified URL, including during an IME edit.
function Preview({ url, fallback, onReady }: PreviewProps) {
  const [state, setState] = useState<"waiting" | "loading" | "ready" | "failed">("waiting");
  const src = avatarLink(url);
  useEffect(() => {
    if (!src || state === "ready" || state === "failed") return;
    const wait = state === "waiting";
    const timer = window.setTimeout(() => setState(wait ? "loading" : "failed"), wait ? 360 : 15000);
    return () => window.clearTimeout(timer);
  }, [state, src]);

  if (!src) {
    return (
      <>
        {fallback}
        {url.trim() && <p role="alert">请填写有效的 HTTPS 图片直链，地址中不能包含用户名或密码。</p>}
      </>
    );
  }
  if (state === "failed") {
    return (
      <>
        {fallback}
        <p role="alert" className="text-[var(--danger)]">
          无法加载图片，请检查直链是否允许外部访问。
        </p>
        <GlassButton variant="subtle" size="sm" onClick={() => setState("loading")}>
          <RefreshCw size={15} />
          重试预览
        </GlassButton>
      </>
    );
  }
  return (
    <div className="avatar-link-image">
      {state !== "ready" && (
        <span role="status">
          <LoaderCircle className="animate-spin" size={24} aria-hidden="true" />
          <span className="sr-only">正在加载头像</span>
        </span>
      )}
      {state !== "waiting" && (
        <img
          src={src}
          referrerPolicy="no-referrer"
          alt="头像预览"
          hidden={state !== "ready"}
          onLoad={() => {
            setState("ready");
            onReady(src);
          }}
          onError={() => setState("failed")}
        />
      )}
    </div>
  );
}

interface AvatarLinkProps extends Omit<PreviewProps, "url"> {
  value: string;
  busy: boolean;
  onChange: (text: string) => void;
}

export function AvatarLink({ value, busy, onChange, fallback, onReady }: AvatarLinkProps) {
  return (
    <>
      <Preview key={value} url={value} fallback={fallback} onReady={onReady} />
      <div className="w-full text-left">
        <GlassInput
          label="图片地址"
          type="url"
          inputMode="url"
          placeholder="https://…"
          autoComplete="off"
          autoCapitalize="none"
          spellCheck={false}
          disabled={busy}
          value={value}
          onChange={(event) => onChange(event.target.value)}
          hint="请使用公开的 HTTPS 图片。读者的浏览器会直接访问该地址。"
        />
      </div>
    </>
  );
}
