# Audnext API 接入指南

开发 Audnext 网页、移动端或运维工具时使用原生接口。连接现有 Audiobookshelf 客户端时使用兼容接口。两份契约均可导入支持 OpenAPI 3.1 的工具。[原生 API](openapi.json) · [Audiobookshelf 兼容 API](audiobookshelf.openapi.json) · [OpenAPI 3.1.1 规范](https://spec.openapis.org/oas/v3.1.1.html)

| 调用方 | 入口 | 认证方式 |
| --- | --- | --- |
| 同源网页 | `/api/v1` | 登录选择 `transport: "web"`，由浏览器管理 Cookie。读者持有对应书库播放权限时可直接使用网页播放器。 |
| 原生客户端 | `/api/v1` | 登录选择 `transport: "bearer"`，以 `Authorization: Bearer …` 访问。受保护的播放操作同时要求部署配置的 mTLS App 入口。 |
| Audiobookshelf 客户端 | `/abs` | 管理员开启兼容插件后，普通读者在该入口登录并取得专用凭据。停用后返回 404，再次开启需重新登录。[兼容范围](../docs/plugins/audiobookshelf.md) |
| 第三方目录插件 | `/extensions/{id}/{endpoint}` | 插件已安装且启用时可用，读取需要 Audnext 原生 Bearer。端点名称和输出字段由插件包声明。[插件包格式](../docs/plugins/README.md) |

## 第一次调用

先访问站点的 `GET /api/v1/site` 读取公开规则。登录时向 `POST /api/v1/auth/login` 提交 JSON，填写 `username`、`password`、`transport` 和 `device_name`。已登记的客户端可复用服务端返回的 `device_id`。需要二次验证时，按契约补交 `second_factor`。

Web 使用同源 HTTPS。访问 Cookie 的路径是 `/api/v1`，刷新 Cookie 的路径是 `/api/v1/auth/refresh`。两者均设置 `Secure`、`HttpOnly` 和 `SameSite=Strict`。浏览器会为同源写请求发送 `Origin`。如同时发送 `Authorization`，服务端优先校验该请求头。

以下示例可在已登录的 Audnext 网页控制台运行。它读取第一个可见书库，按页列出书名，并处理空书库和会话过期的情况。

```js
async function getPage(path, params) {
  const url = new URL(path, location.origin)
  url.search = new URLSearchParams(params).toString()
  const response = await fetch(url, { credentials: "same-origin" })
  if (!response.ok) {
    const code = response.headers.get("X-Error-Code") || response.status
    throw new Error(response.status === 401 ? "请重新登录" : String(code))
  }
  return response.json()
}

const libraries = await getPage("/api/v1/libraries", { limit: 1 })
const library = libraries.items[0]
if (library) {
  const params = { library_id: library.library_id, limit: 50 }
  do {
    const page = await getPage("/api/v1/items", params)
    console.table(page.items.map(({ item_id, title }) => ({ item_id, title })))
    params.cursor = page.next_cursor
  } while (params.cursor)
} else {
  console.log("当前账号没有可见书库")
}
```

使用服务端返回的 `next_cursor` 原值获取下一页。换书库或修改筛选、排序条件后，从第一页重新查询。

## 从书目到播放

1. 从书目列表取得 `item_id`。向 `POST /api/v1/playback/sessions` 提交当前设备 ID、播放偏好及支持的格式，并附上 `Idempotency-Key`。网络中断后重试同一次创建时，复用原键和请求内容。
2. 读取 `201` 响应中的 `session.session_id`、`target_id` 和 `state`。如果是 `preparing`，按 `retry_after_seconds` 等待，再请求 `GET /api/v1/playback/sessions/{session_id}/playback?target_id=…`。如果返回 `409 MEDIA_UNAVAILABLE`，当前媒体不可播放。
3. 当 `state` 为 `ready`，使用响应中 `resources[].url` 提供的地址。音轨支持字节范围请求，例如 `Range: bytes=0-1023`。成功的部分响应为 `206`，范围越界为 `416`。原生播放位置用毫秒，ABS 的整书播放时间用秒。
4. 通过 `POST /api/v1/sync/batches` 提交播放进度，结束播放时调用 `POST /api/v1/playback/sessions/{session_id}/close` 释放会话。关闭会话只释放播放名额和当前目标。原设备仍可在会话返回的 `sync_deadline_at` 之前补传已暂存的进度事件。服务端接受批次后，再从本地待同步队列移除。

网页使用同源 Cookie 读取音轨，App 使用设备 Bearer 并连接 mTLS 入口。原始封面与下载文件在站点入口均接受同源 Cookie 或设备 Bearer。封面要求书库读权，下载还要求该书库的下载组授权。交付整本离线音频需按下载端点的认证和权限要求访问。[离线客户端说明](../clients/offline/README.md)

## 注册、续期和通知

| 场景 | 调用顺序 |
| --- | --- |
| 邀请入站 | 管理员通过 `POST /api/v1/admin/invites` 签发邀请码，读者通过 `POST /api/v1/auth/join` 注册，成功后再登录。邀请码有效期从签发开始，账号有效期从注册成功开始。 |
| 积分续期 | 已登录读者通过 `GET /api/v1/me/membership-points` 读余额和费率，再调用 `POST /api/v1/me/renew-membership`。会员到期后可在 168 小时保留期内使用 `/api/v1/auth/membership-points` 和 `/api/v1/auth/renew-membership`，按契约提供账号凭据。 |
| 邮件通知 | 管理员用 `PUT /api/v1/admin/smtp` 保存发信配置，再用 `POST /api/v1/admin/smtp/test` 测试。返回 `204` 表示 SMTP 服务器已接受邮件。读者通过 `/api/v1/me/email` 设置接收偏好，通过 `/api/v1/me/email/verify` 验证地址。[账号与通知](../docs/accounts.md) |

## 处理错误和监控

原生 API 的 JSON 错误包含 `code`、`message` 和 `request_id`。客户端用稳定的 `code` 选择处理流程，用 `message` 向用户解释。排查问题时保留 HTTP 状态码和 `X-Request-ID`。`HEAD` 请求通过响应头读取错误码。

| 响应 | 客户端处理 |
| --- | --- |
| `401` | 会话失效时按原传输方式刷新，刷新失败后重新登录。 |
| `403` / `404` | 区分书库权限、请求入口、资源可见性和插件开关。 |
| `409` / `422` | 根据错误码读取最新状态或修正输入。收到 `IDEMPOTENCY_KEY_REUSED` 时检查是否用同一键提交了不同请求。 |
| `429` / `503` | 有 `Retry-After` 时按秒等待。达到收藏夹等固定配额时，需先释放配额。 |

运维探针位于独立受限入口。`/healthz` 用于判断进程存活，`/readyz` 用于判断服务能否接收流量。API 进程的 `/metrics` 需要专用机器 Bearer，worker 的指标从其受限监听地址抓取。[部署与运维](../deploy/README.md)
