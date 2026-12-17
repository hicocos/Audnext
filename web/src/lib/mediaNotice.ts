import type { MediaNotice } from "./types";

export type Guide = Required<MediaNotice>;
export type GuideField = keyof Guide;
export type LinkKey = "open_url" | "download_url" | "ios_url" | "android_url";

export const sampleItemId = "00000000-0000-4000-8000-000000000001";
export const defaultGuide: Guide = {
  message: "",
  description: "",
  open_url: "",
  open_label: "",
  download_url: "",
  download_label: "",
  ios_url: "",
  android_url: "",
  qr_mode: "download",
  home_action: "details",
};
const keys = Object.keys(defaultGuide) as GuideField[];
const secretNames = new Set([
  "access_token",
  "refresh_token",
  "id_token",
  "token",
  "password",
  "api_key",
  "apikey",
  "signature",
  "sig",
  "x-amz-signature",
  "x-goog-signature",
]);
const textLimits = { message: 100, description: 180, open_label: 12, download_label: 12 };
const invalidChars = /[\p{Cc}\u202a-\u202e\u2066-\u2069]/u;

// Enumerate the public fields explicitly. Importing or resetting guidance
// cannot modify a site's security settings, installed package, or revision.
export function guideDraft(source?: MediaNotice): Guide {
  const draft = { ...defaultGuide };
  if (source) {
    for (const key of keys) {
      if (key === "qr_mode") {
        draft.qr_mode = source.qr_mode ?? "download";
      } else if (key === "home_action") {
        draft.home_action = source.home_action ?? "details";
      } else {
        draft[key] = source[key]?.trim() ?? "";
      }
    }
  }
  return draft;
}

export function guideSettings(draft: Guide): MediaNotice {
  const { message, open_url, download_url, qr_mode, home_action, ...extras } = guideDraft(draft);
  return {
    message,
    open_url,
    download_url,
    ...Object.fromEntries(Object.entries(extras).filter(([, value]) => value)),
    ...(qr_mode === "download" ? {} : { qr_mode }),
    ...(home_action === "details" ? {} : { home_action }),
  };
}

export function sameGuide(left: Guide, right: Guide): boolean {
  return keys.every((key) => left[key].trim() === right[key].trim());
}

function urlIssue(value: string, template: boolean): string | undefined {
  if (!value) return;
  if (new TextEncoder().encode(value).length > 1024) return "链接过长，请控制在 1,024 字节内。";
  const authority = value.slice(8).split(/[/?#]/u, 1)[0];
  if (!value.startsWith("https://") || !authority || /[\s\\]/u.test(value) || invalidChars.test(value))
    return "请填写完整的 https:// 地址，不能含空格或反斜线。";
  if (/[{}@]/u.test(authority)) return "域名中不能包含占位符或账号密码。";
  const expanded = template ? value.replace("{item_id}", sampleItemId) : value;
  if (/[{}]/u.test(expanded))
    return template ? "可使用一次 {item_id} 代入书目编号。" : "下载链接不能使用占位符。";
  try {
    const url = new URL(expanded);
    if (url.protocol !== "https:" || !url.hostname || url.username || url.password)
      return "请填写不含账号密码的 HTTPS 链接。";
    for (const part of [url.search, url.hash.slice(1)].flatMap((s) => s.split("?"))) {
      for (const name of new URLSearchParams(part).keys()) {
        if (secretNames.has(name.toLowerCase())) return "该链接会公开给读者，请移除签名、密钥或登录凭据。";
      }
    }
  } catch {
    return "地址无效，请检查域名和端口。";
  }
}

export function guideIssues(input: Guide): Partial<Record<GuideField, string>> {
  const draft = guideDraft(input);
  const issues: Partial<Record<GuideField, string>> = {};
  for (const key of Object.keys(textLimits) as (keyof typeof textLimits)[]) {
    const value = draft[key];
    if (invalidChars.test(value)) issues[key] = "请使用单行纯文本，移除换行或控制字符。";
    else if ([...value].length > textLimits[key]) issues[key] = "请控制在 " + textLimits[key] + " 个字符内。";
  }
  for (const key of ["open_url", "download_url", "ios_url", "android_url"] as const) {
    const issue = urlIssue(draft[key], key === "open_url");
    if (issue) issues[key] = issue;
  }
  if (draft.qr_mode === "book" && !draft.open_url)
    issues.open_url = "显示本书二维码需要先填写打开 App 的链接。";
  return issues;
}

// Suggestions are applied only after an explicit click. A fixed landing page
// is also valid. Do not guess which ID to replace in a multi-ID URL.
export function bookTemplate(value: string) {
  const address = value.trim();
  if (!address || address.includes("{item_id}") || urlIssue(address, true)) return;
  const authority = address.slice(8).split(/[/?#]/u, 1)[0];
  const tail = address.slice(8 + authority.length);
  const ids = [...tail.matchAll(/%7bitem_id%7d|\b[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}\b/gi)];
  if (ids.length > 1) return;
  let label: string;
  let url: string;
  if (ids.length === 1) {
    const id = ids[0][0];
    label = id.startsWith("%") ? "还原书目占位符" : "用书目占位符替换 UUID";
    url = "https://" + authority + tail.replace(id, "{item_id}");
  } else {
    label = "在末尾加入书目编号";
    const route = address.split("#").at(-1) ?? "";
    const join = address.endsWith("=")
      ? ""
      : route.includes("?")
        ? /[?&]$/.test(route)
          ? "item_id="
          : "&item_id="
        : address.endsWith("/")
          ? ""
          : "/";
    url = address + join + "{item_id}";
  }
  if (!urlIssue(url, true)) return { label, url };
}

export function parseGuideFile(text: string, pluginId: string): Guide {
  if (new TextEncoder().encode(text).length > 16_384) throw new Error("引导配置文件超过 16 KiB。");
  let parsed;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new Error("无法读取配置，请选择导出的网页引导 JSON。");
  }
  if (parsed?.format !== "audnext.media-notice.v1" || parsed.plugin_id !== pluginId)
    throw new Error("请选择此插件导出的网页引导配置，不能导入插件安装包或其他插件的配置。");
  const value = parsed.settings;
  if (
    !value ||
    typeof value !== "object" ||
    Array.isArray(value) ||
    !["message", "open_url", "download_url"].every((key) => Object.hasOwn(value, key)) ||
    Object.entries(value).some(
      ([key, field]) => !Object.hasOwn(defaultGuide, key) || typeof field !== "string",
    ) ||
    ("qr_mode" in value && !["download", "book", "none"].includes(value.qr_mode)) ||
    ("home_action" in value && !["details", "app"].includes(value.home_action))
  ) {
    throw new Error("无法识别引导字段，请检查配置版本及格式。");
  }
  const draft = guideDraft(value);
  const error = Object.values(guideIssues(draft))[0];
  if (error) throw new Error("配置中存在无效内容。" + error);
  return draft;
}

export function serializeGuide(draft: Guide, pluginId: string) {
  return JSON.stringify(
    { format: "audnext.media-notice.v1", plugin_id: pluginId, settings: guideSettings(draft) },
    null,
    2,
  );
}

export interface GuideLink {
  key: LinkKey;
  name: string;
  url: string;
  host: string;
}

const names = { open_url: "本书", download_url: "通用", ios_url: "iOS", android_url: "Android" };

export function guideLinks(input: MediaNotice, itemId?: string) {
  const draft = guideDraft(input);
  function target(key: LinkKey): GuideLink | undefined {
    const value = draft[key];
    if (!value || urlIssue(value, key === "open_url")) return;
    if (key === "open_url" && !itemId) return;
    const url = value.replace("{item_id}", encodeURIComponent(itemId ?? ""));
    return { key, name: names[key], url, host: new URL(url).host };
  }
  const open = target("open_url");
  const downloads = (["download_url", "ios_url", "android_url"] as const).flatMap((key) => target(key) ?? []);
  const choices = open && draft.qr_mode === "book" ? [open, ...downloads] : downloads;
  return { open, downloads, choices, qr: draft.qr_mode !== "none" };
}

// A display preference only. The service decides who can access audio.
export function preferredLink(choices: GuideLink[], userAgent: string) {
  if (choices[0]?.key === "open_url") return choices[0];
  const platform = /Android/i.test(userAgent)
    ? "android_url"
    : /iPhone|iPad|iPod/i.test(userAgent)
      ? "ios_url"
      : "download_url";
  return choices.find((choice) => choice.key === platform) ?? choices[0];
}
