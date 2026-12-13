import { ApiError } from "./api.ts";
import { UUID_RE } from "./format.ts";

const exactPrefix = "audiobook:device:";
const foldedPrefix = "audiobook:device-folded:";

export function savedDevice(username: string, storage = localStorage) {
  return storage.getItem(exactPrefix + username) ?? storage.getItem(foldedPrefix + username.toLowerCase());
}

export function rememberDevice(username: string, id: string, storage = localStorage) {
  try {
    storage.setItem(exactPrefix + username, id);
    storage.setItem(foldedPrefix + username.toLowerCase(), id);
  } catch {
    // An optional shortcut for the next sign-in must not fail the current one.
  }
}

export function forgetDevice(id: string, storage = localStorage) {
  try {
    // Case variants can have their own legacy entries. Match the revoked
    // device itself, leaving new IDs and unrelated playback drafts untouched.
    for (let i = storage.length - 1; i >= 0; i--) {
      const key = storage.key(i);
      if (key && (key.startsWith(exactPrefix) || key.startsWith(foldedPrefix)) && storage.getItem(key) === id)
        storage.removeItem(key);
    }
  } catch {
    // A server-side revocation is final even when storage is unavailable.
  }
}

// Device labels are for people, never identifiers. Use only a few coarse
// browser signals. No model, full UA, high-entropy hints or fingerprint.
type BrowserInfo = Pick<Navigator, "userAgent" | "maxTouchPoints"> & {
  userAgentData?: { mobile?: boolean; platform?: string };
};

const browsers: [RegExp, string][] = [
  [/MicroMessenger\/(\d+)/i, "微信"],
  [/QQBrowser\/(\d+)/i, "QQ 浏览器"],
  [/UCBrowser\/(\d+)/i, "UC 浏览器"],
  [/HuaweiBrowser\/(\d+)/i, "华为浏览器"],
  [/SamsungBrowser\/(\d+)/i, "三星浏览器"],
  [/(?:EdgA?|EdgiOS|Edge)\/(\d+)/i, "Edge"],
  [/(?:OPR|OPiOS)\/(\d+)/i, "Opera"],
  [/(?:Firefox|FxiOS)\/(\d+)/i, "Firefox"],
  [/(?:Chrome|CriOS|Chromium)\/(\d+)/i, "Chrome"],
  [/Version\/(\d+).*Safari\//i, "Safari"],
];

export function deviceLabel(info: BrowserInfo = navigator) {
  const agent = info.userAgent;
  const platform = info.userAgentData?.platform || "";
  const mobile = info.userAgentData?.mobile ?? /Mobile/i.test(agent);
  const device = () => {
    if (/iPad/i.test(agent) || (/Macintosh/i.test(agent) && info.maxTouchPoints > 1)) return "iPad";
    if (/iPhone|iPod/i.test(agent)) return "iPhone";
    if (/HarmonyOS/i.test(agent + platform)) return mobile ? "鸿蒙手机" : "鸿蒙平板";
    if (/Android/i.test(agent + platform)) return mobile ? "Android 手机" : "Android 平板";
    if (/Windows/i.test(agent + platform)) return "Windows 电脑";
    if (/CrOS|Chrome OS/i.test(agent + platform)) return "Chromebook";
    if (/Macintosh|macOS/i.test(agent + platform)) return "Mac";
    if (/Linux/i.test(agent + platform)) return "Linux 电脑";
    return mobile ? "手机" : "";
  };
  const browser = () => {
    if (/; wv\)/i.test(agent) && !/MicroMessenger/i.test(agent)) return "应用内浏览器";
    for (const [pattern, name] of browsers) {
      const match = pattern.exec(agent);
      if (match) return name + " " + match[1].slice(0, 4);
    }
    return "网页浏览器";
  };
  return [device(), browser()].filter(Boolean).join(" · ");
}

// Only an explicit rejection of a saved device may fall back to a new one.
// A timeout, bad password or quota response must never replay a login.
export async function withSavedDevice<T>(
  saved: string | null,
  signIn: (deviceId?: string) => Promise<T>,
): Promise<T> {
  if (!saved || !UUID_RE.test(saved) || saved === "00000000-0000-0000-0000-000000000000") return signIn();
  try {
    return await signIn(saved);
  } catch (reason) {
    if (!(reason instanceof ApiError && reason.status === 409 && reason.code === "STATE_CONFLICT"))
      throw reason;
    return signIn();
  }
}
