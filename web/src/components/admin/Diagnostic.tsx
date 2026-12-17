const causes: Record<string, string> = {
  CHAPTER_LIMIT: "章节数超过已配置的限制，请检查 AB_SCAN_MAX_CHAPTERS",
  SCAN_SOURCE_CHANGED: "扫描过程中目录发生变动，已安排文件稳定后重新检查。",
  SCAN_RECONCILE_REQUIRED: "书目边界或位置可能已变动，已安排核对整个绑定目录。",
  COVERAGE_INTERRUPTED: "部分目录尚未检查。请核对扫描时的目录项上限、目录变动和读取权限。",
  SCAN_ENTRY_LIMIT: "目录项超过已配置的限制，请检查 AB_SCAN_MAX_ENTRIES。设为 0 可取消限制。",
  SCAN_DIRECTORY_UNREADABLE: "无法打开子目录，请检查挂载、目录变动和读取权限",
  COVER_SPACE_EXHAUSTED: "封面存储已达上限",
  COVER_STORE_IO: "无法读写封面存储",
  COVER_WRITE_ENOSPC: "磁盘空间不足，无法保存封面",
  DERIVED_CONFIGURATION: "音频转换设置不可用",
  DERIVED_DATABASE: "音频转换时无法更新数据库",
  DERIVED_INVALID_OUTPUT: "转换后的音频未通过校验",
  DERIVED_IO: "音频转换时读写失败",
  DERIVED_LIMIT: "音频转换超出任务或缓存预算，请检查 AB_TRANSCODE_ATTEMPT_MIB、AB_TRANSCODE_CACHE_MIB 和 AB_TRANSCODE_CACHE_FILES",
  DERIVED_SOURCE_CHANGED: "转换期间源文件发生变化",
  DERIVED_SPACE: "转换缓存空间不足，请检查磁盘可用空间、其他转换任务及缓存配额",
  DERIVED_STOPPED: "音频转换已停止",
  DERIVED_TOOLCHAIN_CHANGED: "音频转换工具发生变化",
  DURATION_LIMIT: "音频时长超出限制",
  FFMPEG_ERROR_LIMIT: "音频转换错误信息过多",
  FFMPEG_FAILED: "音频转换失败",
  FFMPEG_TIMEOUT: "音频转换超时",
  FFPROBE_UNAVAILABLE: "音频检测工具不可用",
  FILE_SIZE_LIMIT: "文件大小超出限制",
  INVALID_COVER: "封面格式无效或图片损坏",
  INVALID_SIDECAR: "配套元数据文件格式无效",
  INVALID_SIDECAR_CHAPTERS: "配套元数据中的章节信息无效",
  MEDIA_GONE: "音频已变动或无法读取",
  SOURCE_AUDIO_UNAVAILABLE: "原音频已变动或无法读取，请检查书库目录和读取权限后重新扫描",
  MEDIA_UNAVAILABLE: "音频暂不可用",
  MEDIA_VERSION_CHANGED: "音频已更新，请重新打开书目",
  NO_SCAN_ROOT: "没有可扫描的目录，请先为书库绑定目录",
  NO_VERIFIED_TIMELINE: "无法确认音轨时长与时间轴",
  PLAYBACK_PREPARATION_FAILED: "播放准备失败",
  PLAYBACK_TARGET_CHANGED: "播放目标已变化",
  PROBE_INPUT_RETRY: "音频尚未稳定，稍后重新检测",
  PROBE_IO_RETRY: "音频检测时读取失败，等待重试",
  PROBE_OUTPUT_LIMIT: "音频检测结果超过 AB_SCAN_PROBE_BYTES 配置，设为 0 可取消限制",
  PROBE_REJECTED: "音频未通过检测，请检查文件格式与完整性",
  PROBE_TIMEOUT: "音频检测超时",
  ROOT_OFFLINE: "目录离线，请检查挂载和读取权限",
  SCAN_DATABASE_ERROR: "扫描时数据库操作失败",
  SCAN_POOL_TIMEOUT: "扫描等待数据库连接超时",
  SCAN_LOCK_TIMEOUT: "扫描等待其他数据库操作释放锁时超时",
  SCAN_STATEMENT_TIMEOUT: "扫描执行数据库查询超时",
  SCAN_FENCE_CHANGED: "扫描执行条件发生变化",
  SCAN_LEASE_EXPIRED: "本次扫描的执行时限已过",
  SCAN_LEASE_UNCONFIRMED: "无法确认当前扫描是否仍有效",
  SCAN_TARGET_MOVED: "扫描目标已移动",
  SCAN_TARGET_NEEDS_FULL_RECONCILIATION: "目录内容有变化，请重新完整扫描",
  SIDECAR_UNREADABLE: "无法读取配套元数据文件",
  SOURCE_PENDING: "文件尚未稳定，等待下次扫描",
  SOURCE_SET_CHANGED: "扫描期间目录中的文件发生变化",
  TRACK_LIMIT: "音轨数超过已配置的限制，请检查 AB_SCAN_MAX_TRACKS",
  TRACK_SPACE_EXHAUSTED: "音轨存储已达上限",
  TRACK_STORE_CHANGED: "音轨存储内容发生变化",
  TRACK_STORE_IO: "音轨读写失败",
  TRACK_WRITE_ENOSPC: "磁盘空间不足，无法保存音轨",
  UNSUPPORTED_MEDIA_TYPE: "不支持该媒体格式",
  WORKER_DRAINED: "后台服务正在停止接收任务",
  connection: "无法连接通知中继",
  http_error: "通知中继返回错误状态",
  invalid_response: "无法识别通知中继的响应",
  lease_expired: "本次通知投递超时",
  redirect: "通知中继返回了重定向，请检查地址",
  timeout: "通知中继响应超时",
};

// Explain common failures without losing the exact code needed for support.
export function Diagnostic({ code }: { code?: string | null }) {
  if (!code) return null;
  const message = Object.hasOwn(causes, code) ? causes[code] : "查看错误详情";
  return (
    <details className="diagnostic-code">
      <summary>{message}</summary>
      <span>
        {code === "SCAN_SOURCE_CHANGED" || code === "SCAN_RECONCILE_REQUIRED" ? "原因" : "错误码"} <code dir="ltr">{code}</code>
      </span>
    </details>
  );
}
