import { ApiError, request } from "./api.ts";
import type { SiteInfo } from "./types";

export type CaptchaMode = "smart" | "slide" | "invisible";
export type CaptchaScene = "login" | "join" | "registration_code" | "invite" | "recover" | "avatar" | "checkin";

export interface Presentation {
  language: string;
  timeout_ms: number;
  hide_success: boolean;
  outside_close: boolean;
}

export interface PublicCaptcha extends Presentation {
  scenes: Partial<Record<CaptchaScene, { mode: CaptchaMode; captcha_id: string; after: number }>>;
}

export interface Proof {
  lot_number: string;
  captcha_output: string;
  pass_token: string;
  gen_time: string;
}

export class CaptchaError extends Error {}

export interface Challenge {
  mode: CaptchaMode;
  captcha_id: string;
  risk_type: string | null;
}

interface Setup {
  options: Presentation;
  params: Challenge;
}

type Configure = (signal: AbortSignal) => Promise<Setup>;

const PREPARE_TTL = 90_000;
let current: HTMLDialogElement | undefined;
let prepared: {
  scene: CaptchaScene;
  config: PublicCaptcha;
  widget: ReturnType<typeof createWidget>;
  expires: number;
} | undefined;

async function sceneSetup(scene: CaptchaScene, config: PublicCaptcha, signal: AbortSignal): Promise<Setup> {
  const { mode, captcha_id } = config.scenes[scene]!;
  const params =
    mode === "smart"
      ? { mode, captcha_id, risk_type: null }
      : await request<Challenge>("/geetest/challenge", "POST", { scene }, undefined, signal);
  return { options: config, params };
}

// Warm only an unconditional registration step, never a password or recovery
// check. No form data enters the sandbox. An unused widget expires unopened.
export function prepareRegistration(config: PublicCaptcha, scene: "join" | "registration_code") {
  if (current || config.scenes[scene]?.after !== 0) return;
  prepared?.widget.discard();
  const widget = createWidget((signal) => sceneSetup(scene, config, signal), config.timeout_ms);
  prepared = { scene, config, widget, expires: Date.now() + PREPARE_TTL };
  return () => {
    if (prepared?.widget === widget) widget.discard();
  };
}

function sceneChallenge(scene: CaptchaScene, config: PublicCaptcha) {
  if (prepared?.scene === scene && prepared.config === config && Date.now() < prepared.expires) {
    const { widget } = prepared;
    prepared = undefined;
    return widget.show();
  }
  return openWidget((signal) => sceneSetup(scene, config, signal), config.timeout_ms);
}

export function challenge(id: string, options: Presentation, params?: Challenge): Promise<Proof> {
  return openWidget(
    async () => ({ options, params: params ?? { mode: "smart", captcha_id: id, risk_type: null } }),
    options.timeout_ms,
  );
}

function openWidget(configure: Configure, timeout: number) {
  if (current) return Promise.reject(new CaptchaError("请先完成当前验证"));
  prepared?.widget.discard();
  return createWidget(configure, timeout).show();
}

// Start the sandbox and the server request in parallel. Keep the iframe in
// one dialog for its entire life: moving it would reload the document.
function createWidget(configure: Configure, timeout: number) {
  const widget = { show, discard };
  const dialog = document.createElement("dialog");
  dialog.className = "captcha-dialog";
  dialog.setAttribute("aria-label", "人机验证");
  const frame = document.createElement("iframe");
  const release = document.querySelector<HTMLMetaElement>('meta[name="app-release"]')?.content;
  const prefix = release && /^[a-f0-9]{32}$/.test(release) ? "/assets/" + release : "";
  frame.sandbox.add("allow-scripts");
  frame.title = "极验行为验证";
  frame.referrerPolicy = "no-referrer";
  frame.src = prefix + "/geetest-frame.html";
  const status = document.createElement("div");
  status.setAttribute("role", "status");
  status.textContent = "正在加载人机验证…";
  const cancel = document.createElement("button");
  cancel.type = "button";
  cancel.textContent = "取消验证";
  const channel = new MessageChannel();
  const controller = new AbortController();
  const { signal } = controller;
  let mode: CaptchaMode | undefined;
  let ready = false;
  let active: { resolve: (proof: Proof) => void; reject: (reason: unknown) => void } | undefined;
  const expired = () => fail(new CaptchaError("人机验证超时，请重试"));
  let timer = window.setTimeout(expired, timeout + 2000);

  function discard() {
    clearTimeout(timer);
    controller.abort();
    channel.port1.close();
    channel.port2.close();
    dialog.close();
    dialog.remove();
    if (current === dialog) current = undefined;
    if (prepared?.widget === widget) prepared = undefined;
  }
  function fail(reason: unknown) {
    if (signal.aborted) return;
    discard();
    active?.reject(reason);
  }
  function dismiss() {
    fail(new CaptchaError("已取消人机验证"));
  }
  function unavailable() {
    fail(new CaptchaError("无法加载人机验证，请检查网络或浏览器设置后重试"));
  }
  function reveal() {
    clearTimeout(timer);
    timer = window.setTimeout(expired, 120_000);
    status.remove();
    channel.port1.postMessage("show");
    frame.focus();
  }
  function show() {
    return new Promise<Proof>((resolve, reject) => {
      current = dialog;
      active = { resolve, reject };
      try {
        dialog.showModal();
        if (ready) reveal();
      } catch {
        unavailable();
      }
    });
  }

  channel.port1.onmessage = ({ data }) => {
    if (signal.aborted) return;
    switch (data?.type) {
      case "ready":
        if (ready) return;
        ready = true;
        if (active) reveal();
        else {
          clearTimeout(timer);
          timer = window.setTimeout(discard, PREPARE_TTL);
        }
        return;
      case "challenge":
        if (mode === "invisible") return fail(new CaptchaError("当前极验 ID 要求出题，请检查极验控制台的无感探针设置"));
        return;
      case "cancel":
        return dismiss();
      case "success": {
        const proof = data.proof;
        const fields = ["lot_number", "captcha_output", "pass_token", "gen_time"];
        if (!active || !ready || !fields.every((field) => typeof proof?.[field] === "string" && proof[field]))
          return unavailable();
        const { lot_number, captcha_output, pass_token, gen_time } = proof;
        discard();
        active.resolve({ lot_number, captcha_output, pass_token, gen_time });
        return;
      }
      default:
        unavailable();
    }
  };
  const loaded = new Promise<void>((resolve) => {
    frame.addEventListener("load", () => resolve(), { once: true, signal });
  });
  frame.onerror = unavailable;
  cancel.onclick = dismiss;
  dialog.oncancel = dismiss;
  window.addEventListener("pagehide", dismiss, { signal });
  window.addEventListener("hashchange", dismiss, { signal });
  dialog.append(frame, status, cancel);
  document.body.append(dialog);
  Promise.all([loaded, configure(signal)])
    .then(([, { options, params }]) => {
      if (signal.aborted) return;
      mode = params.mode;
      frame.contentWindow?.postMessage(
        {
          type: "geetest",
          id: params.captcha_id,
          language: options.language,
          timeout: options.timeout_ms,
          hideSuccess: mode === "invisible" || options.hide_success,
          riskType: params.risk_type,
          outsideClose: options.outside_close,
        },
        "*",
        [channel.port2],
      ); // An opaque sandbox has no target origin.
    })
    .catch((reason) => (reason instanceof ApiError ? fail(reason) : unavailable()));
  return widget;
}

export async function guardedRequest<T>(
  site: SiteInfo | null,
  scene: CaptchaScene,
  path: string,
  body: object,
  key?: string,
): Promise<T> {
  return guardedAction(site, scene, (geetest) =>
    request<T>(path, "POST", geetest ? { ...body, geetest } : body, key),
  );
}

export async function guardedAction<T>(
  site: SiteInfo | null,
  scene: CaptchaScene,
  post: (geetest?: Proof) => Promise<T>,
): Promise<T> {
  const config = site?.geetest;
  const rule = config?.scenes[scene];
  // Only the server can recognize an administrator by password or reset
  // code. Let it decide before loading any third-party code for these flows.
  if (config && rule && rule.after === 0 && scene !== "login" && scene !== "recover")
    return post(await sceneChallenge(scene, config));
  try {
    return await post();
  } catch (reason) {
    // Only this explicit pre-action rejection may prompt and resubmit. Never
    // retry a timeout, a rejected proof or an ambiguous write.
    if (!(reason instanceof ApiError) || reason.code !== "GEETEST_REQUIRED") throw reason;
    const proof = await openWidget(async (signal) => {
      const latest = (await request<SiteInfo>("/site", "GET", undefined, undefined, signal)).geetest;
      if (!latest?.scenes[scene]) throw reason;
      return sceneSetup(scene, latest, signal);
    }, config?.timeout_ms ?? 10_000);
    return post(proof);
  }
}
