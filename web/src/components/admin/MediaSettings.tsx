import { useRef, useState } from "react";
import { Download, Headphones, MonitorSmartphone, RotateCcw, ScanLine, Upload } from "lucide-react";
import { GuideTrial } from "./GuideTrial";
import { AppLinks } from "@/components/book/AppLinks";
import { GlassButton, GlassInput, GlassSelect, GlassSwitch } from "@/components/glass";
import { describeError } from "@/lib/api";
import {
  bookTemplate,
  defaultGuide,
  guideDraft,
  guideIssues,
  parseGuideFile,
  sampleItemId,
  serializeGuide,
  type Guide,
  type GuideField,
} from "@/lib/mediaNotice";

export function GuidePreview({ draft, message }: { draft: Guide; message: string }) {
  const [trial, setTrial] = useState(false);
  const notice = guideDraft(draft);
  const issues = guideIssues(notice);
  return (
    <div className="guide-preview" aria-label="网页引导预览" role="region">
      <div className="flex items-center justify-between flex-wrap gap-1.5">
        <h3 className="inline-flex items-center gap-1.5 text-sm font-semibold">
          <MonitorSmartphone size={16} aria-hidden="true" /> 读者视角
        </h3>
        <span className="text-xs text-[var(--ink-muted)]">示例书目</span>
      </div>
      <div className="guide-sample">
        <div className="guide-sample-book" aria-hidden="true">
          <Headphones size={27} />
        </div>
        <div className="font-semibold text-base">山间小路</div>
        <div className="text-xs text-[var(--ink-muted)]">已听 12 分 48 秒</div>
        <p className="text-sm font-medium">{notice.message || message}</p>
        {notice.description && (
          <p className="text-xs leading-relaxed text-[var(--ink-secondary)]">{notice.description}</p>
        )}
        <div className="guide-actions">
          <AppLinks preview itemId={sampleItemId} notice={notice} />
        </div>
      </div>
      <p className="text-xs text-[var(--ink-muted)] leading-relaxed">
        {Object.keys(issues).length
          ? "请修正标记的内容，无效地址不会生成按钮。"
          : notice.open_url || notice.download_url || notice.ios_url || notice.android_url
            ? "点击预览按钮可检查目标地址和二维码，不会打开外部页面。"
            : "仅展示文字。填写链接后，读者可以直接打开或下载客户端。"}
      </p>
      {!issues.open_url && draft.open_url.includes("{item_id}") && (
        <GlassButton variant="subtle" size="sm" onClick={() => setTrial(true)}>
          <ScanLine size={16} aria-hidden="true" />
          用真实书目试扫
        </GlassButton>
      )}
      {trial && <GuideTrial draft={draft} close={() => setTrial(false)} />}
    </div>
  );
}

interface Props {
  pluginId: string;
  draft: Guide;
  message: string;
  onChange: (draft: Guide) => void;
  busy: boolean;
  onReading: (reading: boolean) => void;
}

export function MediaSettings({ pluginId, draft, message, onChange, busy, onReading }: Props) {
  const [previous, setPrevious] = useState<Guide>();
  const [feedback, setFeedback] = useState("");
  const [failure, setFailure] = useState("");
  const [reading, setReading] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const issues = guideIssues(draft);
  const suggestion = bookTemplate(draft.open_url);
  const disabled = busy || reading;
  const update = (patch: Partial<Guide>) => {
    setPrevious(undefined);
    setFeedback("");
    setFailure("");
    onChange({ ...draft, ...patch });
  };
  const field = (
    key: Exclude<GuideField, "qr_mode" | "home_action">,
    label: string,
    placeholder: string,
    hint?: string,
  ) => {
    const url = key.endsWith("_url");
    const issue = issues[key];
    return (
      <GlassInput
        label={label}
        placeholder={placeholder}
        autoComplete="off"
        disabled={disabled}
        inputMode={url ? "url" : "text"}
        type={url ? "url" : "text"}
        spellCheck={url ? false : undefined}
        autoCapitalize={url ? "none" : undefined}
        value={draft[key]}
        maxLength={url ? 1024 : key.endsWith("_label") ? 24 : key === "description" ? 360 : 200}
        aria-invalid={!!issue}
        hint={issue || hint}
        onChange={(e) => update({ [key]: e.target.value })}
      />
    );
  };

  function replace(next: Guide, note: string) {
    setPrevious(draft);
    setFeedback(note);
    setFailure("");
    onChange(next);
  }

  async function importFile(file: File) {
    if (disabled) return;
    setReading(true);
    onReading(true);
    setFailure("");
    try {
      if (file.size > 16_384) throw new Error("引导配置文件超过 16 KiB。");
      const text = new TextDecoder("utf-8", { fatal: true }).decode(await file.arrayBuffer());
      replace(parseGuideFile(text, pluginId), "配置已读入草稿，保存后才会应用。");
    } catch (error) {
      setFailure(describeError(error));
    } finally {
      setReading(false);
      onReading(false);
    }
  }

  function exportFile() {
    const data = new Blob([serializeGuide(draft, pluginId)], { type: "application/json" });
    const url = URL.createObjectURL(data);
    const link = document.createElement("a");
    link.href = url;
    link.download = pluginId + ".abnotice.json";
    link.click();
    window.setTimeout(() => URL.revokeObjectURL(url), 30000);
  }

  return (
    <div className="guide-editor">
      <div className="min-w-0 space-y-4">
        <div className="space-y-2">
          {field("message", "提示文字", message, "留空使用默认提示，最多 100 个字符。")}
          <div className="flex items-center gap-x-3 gap-y-1 flex-wrap text-xs">
            <span className="text-[var(--ink-muted)]">快速填入</span>
            <button
              type="button"
              disabled={disabled}
              className="text-link min-h-8"
              onClick={() =>
                replace(
                  {
                    ...draft,
                    message: "请在 App 中继续收听",
                    description: "用相同账号登录，接着上次的进度听。",
                  },
                  "已填入续听提示。",
                )
              }
            >
              续听引导
            </button>
            <button
              type="button"
              disabled={disabled}
              className="text-link min-h-8"
              onClick={() =>
                replace(
                  { ...draft, message: "网页可浏览书目，收听请使用 App", description: "" },
                  "已填入简短提示。",
                )
              }
            >
              简短提示
            </button>
            {previous && (
              <button
                type="button"
                disabled={disabled}
                className="text-link min-h-8"
                onClick={() => update(previous)}
              >
                撤销替换
              </button>
            )}
          </div>
          {field("description", "补充说明", "可说明登录、安装或获取帮助的方式", "选填，最多 180 个字符。")}
        </div>
        <div className="guide-fieldset">
          {field(
            "open_url",
            "打开 App 的 HTTPS 链接",
            "https://app.example.org/books/{item_id}",
            "选填。可用 {item_id} 代入书目编号，请填写已关联 App 的链接。",
          )}
          {suggestion && (
            <div className="text-xs leading-relaxed text-[var(--ink-secondary)]">
              所有书目将打开同一地址。需要逐本打开时，可按 App 的地址格式加入编号。
              <button
                type="button"
                disabled={disabled}
                className="text-link min-h-8"
                onClick={() =>
                  replace({ ...draft, open_url: suggestion.url }, "已加入书目占位符。请用真实书目试扫核对。")
                }
              >
                {suggestion.label}
              </button>
            </div>
          )}
          {field(
            "download_url",
            "下载 App 的 HTTPS 链接",
            "https://app.example.org/download",
            "作为通用下载页。留空可隐藏对应按钮。",
          )}
          <GlassSwitch
            label="首页显示 App 入口"
            checked={draft.home_action === "app"}
            disabled={disabled}
            description="在首页推荐书目上优先显示打开按钮。只有下载链接时显示下载入口，未设置链接时保留查看详情。"
            onChange={(enabled) => update({ home_action: enabled ? "app" : "details" })}
          />
          <details className="plugin-disclosure">
            <summary>
              分平台下载地址
              {issues.android_url || issues.ios_url
                ? " · 请检查"
                : (draft.android_url || draft.ios_url) && " · 已填写"}
            </summary>
            <div className="space-y-3">
              {field("ios_url", "iOS 下载地址", "https://apps.apple.com/...")}
              {field("android_url", "Android 下载地址", "https://app.example.org/android")}
              <p className="text-xs text-[var(--ink-muted)] leading-relaxed">
                手机优先显示匹配的平台，读者也可手动切换。只填一个平台也可以。
              </p>
            </div>
          </details>
          <details className="plugin-disclosure">
            <summary>
              按钮文字与二维码
              {issues.download_label || issues.open_label
                ? " · 请检查"
                : (draft.open_label || draft.download_label || draft.qr_mode !== "download") && " · 已自定义"}
            </summary>
            <div className="space-y-3">
              <div className="grid gap-3 sm:grid-cols-2">
                {field("open_label", "打开按钮", "打开 App")}
                {field(
                  "download_label",
                  "扫码或下载按钮",
                  draft.qr_mode === "book" ? "扫码收听" : "下载 App",
                )}
              </div>
              <GlassSelect
                label="扫码方式"
                value={draft.qr_mode}
                disabled={disabled}
                hint="二维码由浏览器生成。选择本书时需要填写打开链接。"
                onChange={(e) => update({ qr_mode: e.target.value as Guide["qr_mode"] })}
              >
                <option value="download">扫码下载 App</option>
                <option value="book">扫码打开本书</option>
                <option value="none">只提供链接，不显示二维码</option>
              </GlassSelect>
              <p className="text-xs text-[var(--ink-muted)]">按钮文字各限 12 个字符，留空使用默认文字。</p>
            </div>
          </details>
        </div>
        <p className="text-xs leading-relaxed text-[var(--ink-secondary)]">
          这些文字和链接会公开给访客，请勿填写密钥、临时签名或私有地址。
        </p>
        <div className="flex items-center flex-wrap gap-2">
          <input
            ref={input}
            type="file"
            hidden
            accept=".json,application/json"
            aria-label="选择引导配置"
            onChange={(e) => {
              const file = e.target.files?.[0];
              e.target.value = "";
              if (file) void importFile(file);
            }}
          />
          <GlassButton
            size="sm"
            variant="subtle"
            disabled={busy}
            loading={reading}
            pendingLabel="读取中"
            onClick={() => input.current?.click()}
          >
            <Upload size={14} aria-hidden="true" />
            导入配置
          </GlassButton>
          <GlassButton
            size="sm"
            variant="subtle"
            disabled={disabled || !!Object.keys(issues).length}
            onClick={exportFile}
          >
            <Download size={14} aria-hidden="true" />
            导出配置
          </GlassButton>
          <GlassButton
            size="sm"
            variant="ghost"
            disabled={disabled}
            onClick={() => replace(defaultGuide, "已恢复默认提示，保存后才会应用。")}
          >
            <RotateCcw size={14} aria-hidden="true" />
            恢复默认
          </GlassButton>
        </div>
        <p className="text-xs text-[var(--ink-muted)]">仅导入、导出本页引导内容，不含访问权限或启用状态。</p>
        {failure && (
          <p role="alert" className="text-sm text-[var(--danger)]">
            {failure}
          </p>
        )}
        {feedback && (
          <p role="status" className="text-sm text-[var(--accent-strong)]">
            {feedback}
          </p>
        )}
      </div>
      <div className="guide-side">
        <GuidePreview draft={draft} message={message} />
      </div>
    </div>
  );
}
