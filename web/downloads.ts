import { ApiError, attachmentReady, type Identity } from "./api.js";

interface DownloadManifest {
  item_id?: unknown;
  media_version_id?: unknown;
  files?: unknown;
}

const id = "[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}";
const downloadPath = new RegExp(`^/api/v1/media/(${id})/downloads/${id}$`, "i");

export function attachmentFiles(manifest: unknown, item: string, version: string): string[] {
  const value = manifest as DownloadManifest | null;
  if (value?.item_id !== item || value.media_version_id !== version || !Array.isArray(value.files)) {
    throw new ApiError(502, "INVALID_DOWNLOAD_MANIFEST", "下载清单暂不可用", 0);
  }
  return value.files.map(file => {
    const path = file?.url;
    if (typeof path !== "string" || downloadPath.exec(path)?.[1] !== version) {
      throw new ApiError(502, "INVALID_DOWNLOAD_FILE", "下载文件地址无法核验", 0);
    }
    return path;
  });
}

export async function downloadAttachment(identity: Identity, path: string, signal?: AbortSignal): Promise<void> {
  await attachmentReady(identity, path, signal);
  const link = document.createElement("a");
  link.href = path;
  link.download = "";
  link.click();
}
