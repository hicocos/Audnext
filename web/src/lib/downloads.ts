import { ApiError, assertIdentity, openAttachment } from "./api.ts";
import { anySignal, checkAbort } from "./abort.ts";
import type { Identity } from "./types";

interface DownloadManifest {
  item_id?: unknown;
  media_version_id?: unknown;
  files?: unknown;
}

const idPattern = "[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}";
const downloadPath = new RegExp("^/api/v1/media/(" + idPattern + ")/downloads/(" + idPattern + ")$", "i");
const formats = new Map([
  ["audio/mpeg", "mp3"],
  ["audio/mp4", "m4a"],
  ["audio/flac", "flac"],
  ["audio/ogg", "ogg"],
  ["audio/wav", "wav"],
]);
const maxBuffered = 16 * 1024 * 1024;

export interface Attachment {
  url: string;
  type: string;
  bytes?: number;
  digest?: string;
  etag?: string;
}

export function attachments(manifest: unknown, item: string, version: string): Attachment[] {
  const value = manifest as DownloadManifest | null;
  if (value?.item_id !== item || value.media_version_id !== version || !Array.isArray(value.files)) {
    throw new ApiError(502, "INVALID_DOWNLOAD_MANIFEST", "下载清单暂不可用", 0);
  }
  return value.files.map((file) => {
    const path = file?.url;
    const match = typeof path === "string" && downloadPath.exec(path);
    if (!match || match[1] !== version || (file.resource_id && match[2] !== file.resource_id)) {
      throw new ApiError(502, "INVALID_DOWNLOAD_FILE", "下载文件地址无法核验", 0);
    }
    const { length_bytes, content_type, sha256, etag } = file;
    if (
      (length_bytes != null && (!Number.isSafeInteger(length_bytes) || length_bytes < 1)) ||
      (sha256 != null && (typeof sha256 !== "string" || !/^[0-9a-f]{64}$/i.test(sha256))) ||
      (content_type != null && !formats.has(content_type))
    ) {
      throw new ApiError(502, "INVALID_DOWNLOAD_FILE", "下载文件信息不完整，请重新打开书目", 0);
    }
    return {
      url: path,
      type: content_type || "",
      bytes: length_bytes ?? undefined,
      digest: sha256?.toLowerCase(),
      etag: typeof etag === "string" ? etag : undefined,
    };
  });
}

export function trackName(title: string, index: number, type: string): string {
  const extension = formats.get(type);
  if (!extension) return "";
  const name = title
    .normalize("NFC")
    .replace(/[<>:"/\\|?*\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/g, "")
    .replace(/^\.+/, "")
    .trim();
  return (
    [...(name || "有声书")].slice(0, 52).join("") +
    " - 第" +
    String(index + 1).padStart(2, "0") +
    "轨." +
    extension
  );
}

export function canVerify(file: Attachment): file is Attachment & { bytes: number; digest: string } {
  return !!file.bytes && file.bytes <= maxBuffered && !!file.digest && formats.has(file.type);
}

export type DownloadProgress =
  { phase: "request" } | { phase: "transfer"; percent: number } | { phase: "verify" };

export async function readTrack(
  response: Response,
  file: Attachment,
  progress: (state: DownloadProgress) => void,
  signal: AbortSignal,
): Promise<Blob> {
  if (!canVerify(file) || !response.body) {
    throw new Error("浏览器无法读取音轨，请重试");
  }
  const bytes = new Uint8Array(file.bytes);
  const reader = response.body.getReader();
  let total = 0;
  try {
    while (true) {
      checkAbort(signal);
      const { done, value } = await reader.read();
      if (done) break;
      if (total + value.byteLength > bytes.length) throw new Error("文件大小与下载清单不符，请重新打开书目");
      bytes.set(value, total);
      total += value.byteLength;
      progress({ phase: "transfer", percent: Math.floor((total / file.bytes) * 100) });
    }
  } finally {
    await reader.cancel().catch(() => undefined);
    reader.releaseLock();
  }
  checkAbort(signal);
  if (total !== file.bytes) throw new Error("音轨下载不完整，请重试");
  progress({ phase: "verify" });
  const sha = await crypto.subtle.digest("SHA-256", bytes);
  const actual = Array.from(new Uint8Array(sha), (v) => v.toString(16).padStart(2, "0")).join("");
  checkAbort(signal);
  if (actual !== file.digest) throw new Error("文件校验失败，请重新下载");
  return new Blob([bytes], { type: file.type });
}

// A native browser download is essential for large recordings: it can stream
// directly to disk and resume. Only buffer bounded, verifiable audio files.
export async function downloadAttachment(
  identity: Identity,
  file: Attachment,
  name: string,
  signal: AbortSignal,
  onProgress: (state: DownloadProgress) => void,
): Promise<"verified" | "requested"> {
  if (!downloadPath.test(file.url)) throw new Error("无效的下载地址");
  const stream = canVerify(file) && !!globalThis.crypto?.subtle && typeof ReadableStream !== "undefined";
  const stall = new AbortController();
  const combined = anySignal([signal, stall.signal]);
  let timer: number | undefined;
  const keepAlive = () => {
    window.clearTimeout(timer);
    timer = window.setTimeout(() => stall.abort(new DOMException("下载超时", "TimeoutError")), 30000);
  };
  keepAlive();
  try {
    const response = await openAttachment(identity, file.url, stream ? "GET" : "HEAD", combined);
    const length = response.headers.get("Content-Length");
    const type = response.headers.get("Content-Type")?.split(";")[0].trim();
    if (
      response.status !== 200 ||
      (length && file.bytes && Number(length) !== file.bytes) ||
      (file.type && file.type !== type) ||
      (file.etag && file.etag !== response.headers.get("ETag"))
    ) {
      void response.body?.cancel().catch(() => undefined);
      throw new Error("音轨与下载清单不符，请重新打开书目");
    }
    const blob = stream
      ? await readTrack(
          response,
          file,
          (progress) => {
            keepAlive();
            onProgress(progress);
          },
          combined,
        )
      : null;
    checkAbort(combined);
    assertIdentity(identity);
    const url = blob ? URL.createObjectURL(blob) : file.url;
    const link = document.createElement("a");
    link.href = url;
    link.download = name;
    try {
      link.click();
    } finally {
      if (blob) window.setTimeout(() => URL.revokeObjectURL(url), 10000);
    }
    return blob ? "verified" : "requested";
  } finally {
    window.clearTimeout(timer);
  }
}
