export const packagePath = "/admin/plugin-packages";
export const packageLimit = "插件 JSON 最大 16 KiB，ZIP 最大 128 KiB。";

export type FileInput = { package: string } | { archive: string };

export function normalizeHash(value: string): string | undefined {
  const trimmed = value.trim();
  if (!trimmed) return;
  // Accept one sha256sum line without retaining or sending its filename.
  const match = /^(?:sha256[=:][ \t]*)?([a-f0-9]{64})(?: [ *]([^\r\n]+))?$/i.exec(trimmed);
  if (!match || /[a-f0-9]{64}/i.test(match[2] ?? ""))
    throw new Error("请填写一个完整的 64 位 SHA-256，或留空不校验。");
  return match[1].toLowerCase();
}

export function parsePluginLink(input: string, hash?: string) {
  const url = input.trim();
  let address: URL;
  try {
    address = new URL(url);
    const authority = url.slice(8).split(/[/?#]/, 1)[0];
    if (
      !/^https:\/\//i.test(url) ||
      new TextEncoder().encode(url).length > 4096 ||
      /[\p{Cc}\s\\\u202a-\u202e\u2066-\u2069]/u.test(url) ||
      address.protocol !== "https:" ||
      address.port ||
      address.username ||
      address.password ||
      !authority ||
      authority.includes("@")
    )
      throw new Error();
  } catch {
    throw new Error("请填写不含账号密码的 HTTPS 直链，使用默认端口 443。");
  }
  if (url.includes("#")) {
    if (!/^#sha256=[a-f0-9]{64}$/i.test(address.hash) || !address.hash.startsWith("#sha256=")) {
      throw new Error("链接末尾只支持 #sha256= 加 64 位文件摘要。");
    }
    if (hash && hash !== address.hash.slice(8).toLowerCase())
      throw new Error("输入的摘要与链接中的 SHA-256 不一致。");
  }
  return { url, host: address.hostname };
}

export function privateLinkSummary(value: string) {
  try {
    const url = new URL(value.trim());
    if (
      url.protocol === "https:" &&
      (url.username || url.password || url.search || url.hash || url.pathname.length > 80)
    )
      return "https://" + url.host + "/…";
  } catch {
    // Show malformed text so it can be corrected before verification.
  }
}

function binaryText(data: Uint8Array) {
  const parts = [];
  for (let i = 0; i < data.length; i += 8192) {
    parts.push(String.fromCharCode(...data.subarray(i, i + 8192)));
  }
  return btoa(parts.join(""));
}

export async function readPluginFile(file: File, expected?: string): Promise<FileInput> {
  if (!file.size) throw new Error("文件为空，请重新选择插件包。");
  if (file.name.toLowerCase().endsWith(".abnotice.json"))
    throw new Error("这是网页引导配置。请打开对应插件的网页引导，选择导入配置。");
  if (file.size > 128 * 1024) throw new Error(packageLimit);
  const bytes = new Uint8Array(await file.arrayBuffer());
  if (expected) await verifyLocal(bytes, expected);
  if (bytes[0] === 0x50 && bytes[1] === 0x4b) {
    if (!file.name.toLowerCase().endsWith(".zip")) throw new Error("请选择扩展名为 .zip 的插件压缩包。");
    return { archive: binaryText(bytes) };
  }
  if (bytes.length > 16 * 1024) throw new Error(packageLimit);
  try {
    return { package: new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes) };
  } catch {
    throw new Error("文件格式无效，请选择 UTF-8 编码的 JSON 或 ZIP 插件包。");
  }
}

export function checkLocalManifest(raw: string) {
  if (new TextEncoder().encode(raw).length > 16384) throw new Error(packageLimit);
  if (/^https:\/\//i.test(raw.trim())) throw new Error("这是下载地址。请切换到直链加载，再粘贴链接。");
  let parsed;
  try {
    parsed = JSON.parse(raw.replace(/^\ufeff/u, ""));
  } catch {
    throw new Error("无法读取 JSON，请检查文件或粘贴完整的插件清单。");
  }
  if (parsed?.format === "audnext.media-notice.v1")
    throw new Error("这是网页引导配置。请打开对应插件的网页引导，选择导入配置。");
  if (!parsed?.schema_version || typeof parsed.id !== "string" || !Array.isArray(parsed.permissions))
    throw new Error("未找到插件版本、ID 或权限。请选择 .abplugin.json 清单或插件 ZIP。");
}

async function checksum(data: Uint8Array<ArrayBuffer>) {
  if (!globalThis.crypto?.subtle) return;
  const digest = await crypto.subtle.digest("SHA-256", data);
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, "0")).join("");
}

export async function verifyLocal(data: Uint8Array<ArrayBuffer>, expected: string) {
  const computed = await checksum(data);
  if (computed && expected !== computed)
    throw new Error("文件与预期 SHA-256 不一致，已停止上传。请核对来源和版本。");
}

export async function verifyRaw(raw: string, expected: string) {
  const computed = await checksum(new TextEncoder().encode(raw));
  if (computed && expected !== computed) throw new Error("清单内容与服务器摘要不一致，请重新检查。");
}
