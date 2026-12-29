# 播放会话与进度同步

一次播放会产生两个相关的编号。`session_id` 用于控制播放器，`branch_id` 用于按顺序上传这次播放的事件。关闭会话会释放播放名额，**不会自动保存当前位置**。

## 先验证设备证书和音频

本节以 Bearer 客户端为例。网页和官方客户端使用同源会话，可直接查看[创建会话](#创建会话并等待就绪)。

按[原生 API 入门](api.md)取得读者的设备号和书目 ID。向管理员索取 App 入口及设备证书。站点需启用[独立 mTLS 端口](../../deploy/docker/README.md#使用原生-app)，设备私钥只保留在设备端。若策略要求 `bound_app`，客户端证书的完整主题必须是 `CN=<当前 device_id>`，换设备号后要重新配对。

在 [app.py](../../api/examples/app.py) 所在目录运行，替换示例地址、两个 ID 和证书路径。

```bash
python3 app.py https://books.example.org reader \
  --device-id 10000000-0000-4000-8000-000000000041 \
  --app-origin https://books.example.org:8444 \
  --cert ./device.pem --key ./device.key \
  --item-id 10000000-0000-4000-8000-000000000001
```

看到 `206` 和字节范围后，说明已成功创建会话并读取起播音轨。示例声明 MP3 和 AAC/MP4，不播放声音，最多读 1024 字节，最后关闭会话。**仅在测试账号上加 `--sync`**，它会在起点提交一次暂停事件，推进进度修订，不增加收听时长。

## 创建会话并等待就绪

使用 Bearer 时，`/api/v1/playback/sessions` 下的请求和播放资源都通过 App 入口，携带设备证书和 `Authorization: Bearer <access_token>`。网页和官方客户端走站点同源入口，使用访问 Cookie，写请求带同源 `Origin`。

创建、选目标和续期分别使用新的 UUID 作为 `Idempotency-Key`，同一次请求重试沿用原键和原文。

向 `POST /api/v1/playback/sessions` 发送 JSON。用登录的 `device.device_id` 和书目列表的 `item_id` 替换示例值，按播放器实际能力填写格式。

```json
{
  "device_id": "10000000-0000-4000-8000-000000000041",
  "item_id": "10000000-0000-4000-8000-000000000001",
  "capabilities": {
    "formats": [{"container": "mp3", "codec": "mp3"}],
    "hls": true
  },
  "preference": "auto"
}
```

省略 `media_version_id` 使用当前版本，省略 `start_position` 由服务器恢复已确认进度，没有进度则从书首开始。显式指定起点时传完整位置对象。`auto` 逐轨优先直放。设备支持 MP4/AAC 时，不适合直放的 AAC 音轨优先单独重封装，其他不兼容音轨按设备能力转码。`direct_only` 仍要求全书均可直放。

收到 `201` 后，将响应里的 `session` 和 `timeline` 与本次播放绑定。即使书库随后重扫，仍使用本会话的媒体版本和时间轴。

| 字段或状态 | 客户端操作 |
| --- | --- |
| 顶层 `state=preparing` | 等待 `retry_after_seconds` 秒，再调 `GET /api/v1/playback/sessions/{session_id}/playback?target_id=…`。使用顶层 `target_id`，不要重新创建会话 |
| 顶层 `state=ready` | 从 `position` 开始，选择对应的 `resources[]`。忽略已被新目标替换的旧请求结果 |
| `session.state=active` | 会话有效。看 `active_until` 安排续期，媒体仍可能在准备中 |
| `session.state=suspended` | 续期后重新选择目标。若已 `closed`，继续播放需新建会话 |
| 创建结果不明且用户已取消 | 向 `POST /api/v1/playback/sessions/cancel-creation` 传**原创建键与原创建正文**。成功为 `204`，后续播放换新键 |

## 选音轨、跨轨与跳转

原生位置使用**整书毫秒**。从 `timeline.tracks` 选取最后一条满足 `offset_ms <= book_ms` 的轨道，计算 `track_ms = book_ms - offset_ms`。普通轨尾属于下一轨，只有全书终点可以等于最后一轨的时长。章节用 `start_ms` 和 `end_ms` 标记，可以跨轨。

例如第一轨长 60 秒，第二轨长 90 秒。第 60 秒是第二轨的 0 毫秒，第 75 秒对应以下位置，全书终点为 150000 毫秒。

```json
{
  "media_version_id": "10000000-0000-4000-8000-000000000011",
  "track_id": "10000000-0000-4000-8000-000000000022",
  "track_ms": 15000,
  "book_ms": 75000
}
```

- **直放与逐轨 MP4**。按 `position.track_id` 匹配资源。没有对应资源时重新选择目标，返回的 `mode` 可能随音轨变化。将 `resource.url` 拼在 App 源地址后。播放器内的秒数为 `(book_ms - time_origin_ms) / 1000`。
- **HLS**。选择 `kind=manifests` 的资源，此时 `track_id` 可为 `null`。清单和后续分段都需传递证书和访问令牌。清单忽略 Range。到达 `window_end_ms` 且还有内容时，按该整书坐标重新选目标。
- **字节范围**。音轨可发送 `Range: bytes=0-1023`。对 `206` 核实 `Content-Range`。带强 ETag 的 `If-Range` 未命中会返回完整 `200`，不能追加到旧缓存。收到 `416` 先重查长度。
- **跳转**。向 `POST /api/v1/playback/sessions/{session_id}/playback` 发送 `{"position": <完整位置对象>}`，保存返回的 `target_id` 并重新判断就绪状态。选目标只更新媒体，请另记一条 `seek` 事件。

### 连续播放与解码回退

`session.track_selection=true` 时，客户端可在当前音频完全缓冲后，以 `window_end_ms` 或音轨结束位置请求下一段，附上 `if_target_id` 指向当前目标。只在播放位置仍匹配时接入结果。收到 `409 PLAYBACK_TARGET_CHANGED` 时丢弃过期预取。预取不会提交收听进度。新目标生效后旧分片可能失效，因此须等清单结束且最后一片读完。连续播放从下一段的零毫秒开始。

设备解析或解码失败时，已声明支持 HLS 的自动模式客户端可在选择目标时传 `force_transcode=true`。该开关仅影响这一次请求，同一音轨的后续窗口按需再传。进入下一轨后恢复自动选择。旧站点未声明逐轨能力时只传 `position`。

单音轨 M4A/AAC 的容器及音频起始时间均在正负 250 毫秒以内时允许原音直放。封面图片可保留，包含其他视频或多个音频流时仍需单独处理。升级后重新扫描书库可复查旧版拒绝的 AAC 文件，不改写原始音频。

## 按专辑跳过片头片尾

用读者的同源会话或 Bearer 访问 `GET /api/v1/items/{item_id}/skip-settings`。该书须可见，账号须有读权和播放权。返回 `item_id`、`revision`、`intro_seconds` 和 `outro_seconds`，初始修订和两项秒数均为 0。设置跟随账号和书目，同一本书更换音频版本后仍生效。

向同一路径发送 `PUT`，带新的 `Idempotency-Key`。用读取到的修订号和两项整数秒数提交。例如首次设置跳过 30 秒片头和 15 秒片尾。

```json
{"expected_revision":0,"intro_seconds":30,"outro_seconds":15}
```

两项各允许 0–180 秒，0 表示关闭。保存和清零都会递增独立的修订号，不改动进度、听时或听完状态。重试沿用原键和原文。收到 `409 REVISION_MISMATCH` 时重新读取并让读者确认，避免覆盖另一设备的修改。

客户端优先使用章节，未标记章节时按音轨计算。片头和片尾覆盖整集时完整播放该集。自动跳过前只结算实际收听片段，再记录跳转后的 `seek`。手动拖动、书签和分享链接保留指定位置。

## 提交一段真实收听

`POST /api/v1/sync/batches` 可走普通站点，使用原设备的访问 Bearer 或同源会话。每批只含一个分支，发送前把批次 ID、事件 ID、序号与完整正文持久化。按分支串行提交，使用 `batch_id` 和 `event_id` 去重。每批 1–100 个事件，同时遵守 `GET /api/v1/me` 的 `limits.sync_batch` 和部署的正文上限。

假设 `session.initial_base_revision` 为 7，`session.start_position` 正是上面的 75000 毫秒。用户以 1 倍速连续听了 10 秒，首批请求如下。实际接入时从 `session` 原样复制设备、会话、分支、书目和媒体版本 ID，批次和事件各生成新 UUID。

```json
{
  "batch_id": "10000000-0000-4000-8000-000000000080",
  "branch_id": "10000000-0000-4000-8000-000000000061",
  "base_revision": 7,
  "events": [{
    "event_id": "10000000-0000-4000-8000-000000000070",
    "session_id": "10000000-0000-4000-8000-000000000051",
    "device_id": "10000000-0000-4000-8000-000000000041",
    "item_id": "10000000-0000-4000-8000-000000000001",
    "media_version_id": "10000000-0000-4000-8000-000000000011",
    "sequence": 1,
    "action": "listen",
    "client_at": "2026-12-03T10:00:10Z",
    "interval_start": {
      "media_version_id": "10000000-0000-4000-8000-000000000011",
      "track_id": "10000000-0000-4000-8000-000000000022",
      "track_ms": 15000, "book_ms": 75000
    },
    "position": {
      "media_version_id": "10000000-0000-4000-8000-000000000011",
      "track_id": "10000000-0000-4000-8000-000000000022",
      "track_ms": 25000, "book_ms": 85000
    },
    "listened_ms": 10000
  }]
}
```

- 序号从 1 开始，跨批连续递增。`client_at` 必须出现，可用以 `Z` 结尾的 UTC 时间或 `null`。
- 只有 `listen` 会记收听历史。首条的 `interval_start` 等于会话起点，之后等于上一事件的 `position`。终点必须向前。按实际听时填 `listened_ms`，每段 1–120000 毫秒。倍速、暂停和拖动时分别结算，不能把跳过的部分算成听时。
- `play`、`pause`、`seek`、`stop` 只传位置，省略 `interval_start` 和 `listened_ms`。标记听完另调 `PUT /api/v1/items/{item_id}/completion`，使用该完成记录自己的修订号。

## 读回执并恢复队列

`200` 表示批次已提交。先核对 `durable=true`、`batch_id`、`branch_id`、`event_ids`、`accepted_through_sequence` 与请求摘要 `request_sha256`。计算摘要时，递归按键名升序排列对象、保留数组顺序，编码为无多余空白的 UTF-8 JSON，再取 SHA-256 小写十六进制。将回执和下一批的状态落盘，再移除已确认的事件。上述示例成功应用后，下次序号为 2，基线为 8。

| `outcome` | 如何继续 |
| --- | --- |
| `applied` | 已更新续播位置。下一批用 `next_base_revision` 和 `accepted_through_sequence + 1` |
| `history_only` | 只补历史。沿用原分支坐标并采用回执的新基线。新播放需要新会话 |
| `conflict_pending` | 事件已保存，`next_base_revision` 为 `null`。保存 `conflict_id`，仅暂停这个分支，等待读者选择 |

断网或超时后，原设备先查 `GET /api/v1/sync/batches/{batch_id}`。查到回执就按原结果继续。`404` 也可能意味着权限变化，核实身份和书目可见性后才用原 ID 和原正文重传。不要换新编号重复计时。`410 SYNC_WINDOW_EXPIRED` 表示不能再收新事件，仍可查询旧回执。`410 SYNC_RECEIPT_EXPIRED` 表示回执已归档，保留本地记录并停止重传。

### 两台设备同时收听

1. 读取 `GET /api/v1/sync/conflicts/{conflict_id}`，向读者展示本分支的 `branch_position` 和最新的 `current.position`。服务端进度变动或媒体版本无法映射都可能产生冲突。
2. 请求 `POST /api/v1/sync/conflicts/{conflict_id}/resolve`，带新 `Idempotency-Key`。将当前 `current.revision`、`current_media_version_id` 分别填入 `expected_revision`、`expected_media_version_id`。若版本为空，等书目有可用版本后再选。
3. 选择 `branch` 保留本设备位置，旧分支继续同步进度。选择 `current` 保留服务器位置，或选择 `position` 并额外传入现行版本的完整位置，原分支改为 `history_only`。使用解决响应的 `next_base_revision` 继续原序号。若返回 `REVISION_MISMATCH` 或 `MEDIA_VERSION_CHANGED`，重新读取并让读者确认。

## 续期、关闭与离线

- **续期**。在 `active_until` 之前调用 `POST /api/v1/playback/sessions/{session_id}/renew`，带新幂等键、空正文。当前服务最多续两小时，且不晚于 `sync_deadline_at`。控制状态可通过 `GET /api/v1/playback/sessions/{session_id}` 查询。
- **关闭**。停止播放器，落盘最后一段收听和停止事件，再用空正文调用 `POST /api/v1/playback/sessions/{session_id}/close`。成功返回 `200` 和 `state=closed`。原设备保有读权和播放权时，仍可在 `sync_deadline_at` 前补传。
- **离线下载**。通过 `GET /api/v1/items/{item_id}/media-versions/{media_version_id}/download` 获取清单，按 `files[].url` 下载，验证强 ETag、长度和 SHA-256。下载授权的 `offline_valid_until` 和事件同步期限独立计算。计划离线补传时，先为同一版本创建会话。详见[离线参考客户端](../../clients/offline/README.md)。

更多状态和字段见[接口速查](reference.md)。播放遇到 `403` 时先区分入口、媒体策略和书库授权。
