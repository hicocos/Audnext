import { useState, useRef } from "react";
import { QRCodeCanvas } from "qrcode.react";
import { Download, QrCode } from "lucide-react";
import { CopyButton, GlassButton, GlassModal, GlassTabs } from "@/components/glass";
import { botLink } from "@/lib/telegram";

type Entry = "register" | "bind" | "home";

export function TelegramShare({ username, registration }: { username: string; registration: boolean }) {
  const [action, select] = useState<Entry>(registration ? "register" : "bind");
  const [show, open] = useState(false);
  const qr = useRef<HTMLCanvasElement>(null);
  const current = action === "register" && !registration ? "bind" : action;
  const options: { label: string; value: Entry }[] = [
    { label: "已有账号", value: "bind" },
    { label: "主菜单", value: "home" },
  ];
  if (registration) options.unshift({ label: "新用户", value: "register" });
  const url =
    current === "home" ? "https://t.me/" + encodeURIComponent(username) : botLink(username, current);
  const title = { register: "注册入口", bind: "绑定入口", home: "主菜单入口" }[current];
  return (
    <div className="tg-border space-y-3">
      <div className="tg-line">
        <h3 className="text-sm font-medium">{title}</h3>
        <GlassTabs ariaLabel="分享入口" size="sm" value={current} items={options} onChange={select} />
      </div>
      <div className="tg-line">
        <a className="tg-link break-all" href={url} target="_blank" rel="noopener noreferrer">
          {url}
        </a>
        <div className="flex flex-wrap gap-2">
          <GlassButton size="sm" onClick={() => open(true)}>
            <QrCode size={16} />
            二维码
          </GlassButton>
          <CopyButton size="sm" kind="link" value={url}>
            复制链接
          </CopyButton>
        </div>
      </div>
      <GlassModal
        open={show}
        size="sm"
        title={title + "二维码"}
        onClose={() => open(false)}
        footer={
          <>
            <GlassButton onClick={() => open(false)}>关闭</GlassButton>
            <GlassButton
              variant="tinted"
              onClick={() => {
                if (!qr.current) return;
                const link = document.createElement("a");
                link.href = qr.current.toDataURL("image/png");
                link.download = username + "-" + current + ".png";
                link.click();
              }}
            >
              <Download size={15} />
              保存二维码
            </GlassButton>
          </>
        }
      >
        <div className="tg-qr">
          <QRCodeCanvas value={url} ref={qr} size={640} marginSize={4} level="M" title={title} />
          <p className="tg-small text-center">{url}</p>
          <p className="tg-small">
            {current === "bind"
              ? "扫码获取绑定码。已登录可直接绑定，无需退出或填写邀请码。"
              : current === "register"
                ? "扫码在私聊开始注册。邀请制站点仍需使用邀请码。"
                : "扫码打开机器人私聊，点「开始」进入菜单。"}
          </p>
        </div>
      </GlassModal>
    </div>
  );
}
