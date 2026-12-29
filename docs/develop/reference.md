# 接口速查

按路径、操作名或用途查找接口。先看请求入口和认证，再看参数、请求体与响应。所有地址都指向你自己的部署。

## 查找接口

<!-- operation-index -->

| 我想做什么 | 按顺序查看 |
| --- | --- |
| 登录 App | `GET /api/v1/site` → `POST /api/v1/auth/login` → `GET /api/v1/me` → `POST /api/v1/auth/refresh` |
| [书库和续听](api.md#用少量请求搭建首页) | `GET /api/v1/libraries` → `GET /api/v1/items` → `GET /api/v1/items/{item_id}`。站点支持 `recent_item_sort` 时可按入库时间排序。个人在听用 `GET /api/v1/me/continue` |
| [站内消息](api.md#站内消息和反馈通知) | 站点支持 `site_messages` 时，用 `GET /api/v1/me/notifications?include_messages=true` 读取收件箱，用 `GET /api/v1/me/messages/{message_id}` 查看消息 |
| [Telegram 绑定与通知](api.md#登录刷新与退出) | `GET /api/v1/me/telegram/pair` 查看绑定状态，已绑定读者用 `GET /api/v1/me/telegram` 和 `PUT /api/v1/me/telegram` 管理偏好 |
| [专辑与音频收藏](api.md#专辑与音频收藏) | 整张专辑用 `GET /api/v1/me/shelf`，单集用 `GET /api/v1/me/track-favorites`，按专辑分组用 `GET /api/v1/me/track-favorites/albums` |
| [书单选集](api.md#书单选集) | `GET /api/v1/me/collections?named_only=true&include_tracks=true` → `PUT /api/v1/me/collections/{collection_id}` |
| [跳过片头片尾](playback.md#按专辑跳过片头片尾) | `GET /api/v1/items/{item_id}/skip-settings` → `PUT /api/v1/items/{item_id}/skip-settings` |
| 播放一本书 | `POST /api/v1/playback/sessions` → `GET /api/v1/playback/sessions/{session_id}/playback` → `GET /api/v1/media/{media_version_id}/{kind}/{resource_id}` |
| 保存进度 | `POST /api/v1/sync/batches` → `GET /api/v1/sync/batches/{batch_id}` → `POST /api/v1/playback/sessions/{session_id}/close` |
| 处理冲突 | `GET /api/v1/sync/conflicts/{conflict_id}` → `POST /api/v1/sync/conflicts/{conflict_id}/resolve` |
| 接入 ABS | `GET /abs/status` → `POST /abs/login` → `GET /abs/api/libraries` → `POST /abs/api/items/{id}/play` |
| 读插件目录 | `GET /extensions/{id}/{endpoint}` |
| [管理员检查服务端更新](../../api/README.md#服务端版本检查) | `GET /api/v1/admin/version` 读取当前版本和缓存，`POST /api/v1/admin/version/check` 立即检查 |

## 下载完整定义

- [原生 OpenAPI 3.1.1](../../api/openapi.json) 的服务器基路径为 `/`。业务路径已含 `/api/v1`，另外包含 `/extensions` 和受限的运维探针。
- [Audiobookshelf 兼容 OpenAPI 3.1.1](../../api/audiobookshelf.openapi.json) 的服务器基路径为 `/abs`。速查显示完整路径。导入工具时只加一次 `/abs`。
- [Python 联调示例](../../api/examples/app.py)与[示例插件包](../plugins/catalog-export.abplugin.json)可直接下载。接入不同部署时，优先使用和该部署一起发布的两份 JSON。

## 如何阅读认证要求

认证条件之间的「或」表示任选一种，同一组内的「+」表示必须同时满足。使用原生 Bearer 播放时，设备证书与访问令牌须同时提供。网页和官方客户端使用站点同源 Cookie。ABS 客户端在站点 HTTPS 地址加 `/abs` 后登录和播放，无需设备证书。刷新请求走各自的专用流程，避免统一的 HTTP 拦截器自动附加访问令牌。书库读、播放、下载、管理权限分别校验。

原生位置用整书毫秒，ABS 播放位置用整书秒数。原生列表通常读 `next_cursor`，ABS 书目列表按 `page` 从 0 翻页，v1 插件的 `has_more` 只表示结果被截断。

## 错误码与重试规则

应用错误用 `code` 判断分支，`message` 提示读者，排查时记录 HTTP 状态和 `request_id` 或 `X-Request-ID`。`HEAD` 只读响应头中的 `X-Error-Code`。TLS 握手失败或反向代理拒绝时可能没有 JSON 响应。日志中不要记录密码、凭据和含令牌的 URL。

| 状态与错误码 | 客户端处理 |
| --- | --- |
| `400 INVALID_REQUEST` | 检查大小写、路径、游标和重复参数。刷新请求移除访问令牌 |
| `401 UNAUTHENTICATED` | 区分原生、ABS 与已过期的凭据。业务请求只尝试一次串行刷新，登录或刷新自身出错时停止循环 |
| `403 GEETEST_REQUIRED` / `GEETEST_FAILED` | 重新读取站点规则，为本次请求获取新的验证结果 |
| `403 APP_PLAYBACK_REQUIRED` | 检查是否走 App 的 mTLS 端口，播放器与清单分段请求是否也携带证书和访问凭据 |
| `403 MEDIA_CHANNEL_RESTRICTED` / `FORBIDDEN` | 前者先查站点媒体策略和设备绑定，后者检查书库权限、活动会话、设备身份或同源要求 |
| `404 NOT_FOUND` | 检查可见性、所属设备、路径及插件开关。切勿仅凭回执查询的 404 丢弃队列 |
| `409 MEDIA_UNAVAILABLE` / `DIRECT_UNSUPPORTED` | 前者复查书目可用性，后者重新核实播放器支持的容器与编码 |
| `409 RESUME_POSITION_REQUIRED` / `MEDIA_VERSION_CHANGED` | 读取当前版本时间轴，请读者选择明确起点 |
| `409 PLAYBACK_TARGET_CHANGED` / `SESSION_SUSPENDED` | 结束过期轮询，核对当前目标。挂起时先续期再选目标。已关闭则创建新会话 |
| `409 IDEMPOTENCY_KEY_REUSED` / `BATCH_KEY_REUSED` | 同一个标识对应不同内容，先核对已提交请求。原请求重试复用原键与原文 |
| `409 SEQUENCE_MISMATCH` / `BRANCH_BASE_MISMATCH` | 对照 `details.expected_sequence` 或 `details.expected_base_revision` 和上次回执恢复队列，避免跳号 |
| `409 CONFLICT_PENDING` | 根据 `details.conflict_id` 读取候选。首批也可能以 `200` 和 `outcome=conflict_pending` 报告 |
| `410 MEDIA_GONE` | 停止复用旧地址和缓存，重新取书目与版本。若扫描后原文件被替换或属性发生变化，请管理员复核并重扫 |
| `410 SYNC_WINDOW_EXPIRED` / `SYNC_RECEIPT_EXPIRED` | 分别表示补传期限已过、旧回执已归档。保留未确认记录并停止盲目重试 |
| `413` / `415` / `422` | 检查正文大小、媒体类型和字段。`INVALID_POSITION` 时重算轨道边界与毫秒坐标 |
| `429` / `503` | 有 `Retry-After` 时按秒等待。固定配额看 `details.reason` 和 `details.limit`，先释放名额或缩小批次 |

[原生 API 入门](api.md) · [播放与同步](playback.md) · [ABS 接入](audiobookshelf.md) · [书目插件](plugins.md)
