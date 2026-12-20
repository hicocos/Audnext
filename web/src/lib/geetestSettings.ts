import { challenge, type CaptchaMode, type CaptchaScene, type Challenge, type Presentation } from "./geetest";
import type { AccountRequestFn } from "./types";

export const modes: { value: CaptchaMode; label: string; setup: string }[] = [
  { value: "smart", label: "极验 · 智能验证", setup: "按极验控制台的智能策略决定是否出题。" },
  {
    value: "slide",
    label: "极验 · 滑动验证",
    setup: "需在极验控制台开启风控融合或指定滑动题。本站只接受滑动验证结果。",
  },
  {
    value: "invisible",
    label: "极验 · 无感验证",
    setup: "请在极验控制台开启无感探针和风险结果返回。缺少端侧或模拟器检测结果时，验证会失败。",
  },
];
export const scenes: { id: CaptchaScene; label: string }[] = [
  { id: "login", label: "账号登录" },
  { id: "join", label: "提交注册" },
  { id: "registration_code", label: "邮箱验证码" },
  { id: "invite", label: "检查邀请码" },
  { id: "recover", label: "重设密码" },
  { id: "avatar", label: "上传头像" },
  { id: "checkin", label: "每日签到" },
];

export interface Policy extends Presentation {
  scenes: Record<CaptchaScene, CaptchaMode | null>;
  login_after: number;
  invite_after: number;
  check_ip: boolean;
}

export interface Rules {
  enabled: boolean;
  policy: Policy;
}

export interface Settings extends Rules {
  revision: number;
  key_available: boolean;
  provider: { captcha_id: string; verified: boolean } | null;
}

// Checking the ID and key does not establish whether this ID can run an invisible probe.
export function needsInvisibleTest(saved: Settings, next: Rules) {
  return next.enabled && scenes.some(({ id }) =>
    next.policy.scenes[id] === "invisible" && (!saved.enabled || saved.policy.scenes[id] !== "invisible")
  );
}

export async function testCaptcha(request: AccountRequestFn, saved: Settings, mode: CaptchaMode) {
  const input = { revision: saved.revision, mode };
  const params = await request<Challenge>("/admin/geetest/challenge", "POST", input);
  const geetest = await challenge(params.captcha_id, saved.policy, params);
  await request("/admin/geetest/test", "POST", { ...input, geetest });
}

export interface CredentialInput {
  captcha_id: string;
  captcha_key?: string;
}

export function credentialProblem(provider: Settings["provider"], id: string, key: string) {
  if (!/^[\da-f]{32}$/i.test(id)) return "请输入 32 位验证 ID";
  if (!key && provider?.captcha_id !== id) return "请填写与这个 ID 对应的验证密钥";
  if (key && !/^[!-~]{16,128}$/.test(key)) return "密钥需为 16 至 128 位，不能包含空格或中文。";
  return "";
}

// A null mode is disabled. A missing key is unsupported by this API version.
export function availableScenes(selected: Policy["scenes"]) {
  return scenes.filter(({ id }) => Object.hasOwn(selected, id));
}

export function toggleAll(selected: Policy["scenes"], on: boolean) {
  const next = { ...selected };
  for (const { id } of availableScenes(selected)) next[id] = on ? (selected[id] ?? "smart") : null;
  return next;
}
