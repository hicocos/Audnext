export interface ServerVersion {
  current_version: string;
  status: "checking" | "up_to_date" | "update_available" | "ahead" | "unavailable";
  checked_at: string | null;
  latest: { version: string; published_at: string; notes: string } | null;
}

export function versionLabel(status: ServerVersion["status"], latest?: string) {
  switch (status) {
    case "checking": return "正在检查更新";
    case "up_to_date": return "已是最新";
    case "update_available": return latest ? "发现新版本 v" + latest : "发现新版本";
    case "ahead": return "领先于最新正式版";
    case "unavailable": return "暂时无法检查更新";
  }
}

export function checkAge(iso: string, now: number) {
  const minutes = Math.floor((now - Date.parse(iso)) / 60_000);
  if (!Number.isFinite(minutes) || minutes < -1 || minutes >= 24 * 60) return null;
  if (minutes < 1) return "刚刚";
  if (minutes < 60) return minutes + " 分钟前";
  return Math.floor(minutes / 60) + " 小时前";
}
