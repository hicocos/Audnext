# 连接 Audiobookshelf 客户端

兼容接口默认关闭，管理员可在书库的「账户 → 插件中心」开启「Audiobookshelf 兼容」。在客户端的服务器地址栏填站点 HTTPS 地址加 `/abs`，例如 `https://library.example.org/abs`，再用普通读者的书库账号登录。每次登录登记一个设备，使用该读者的服务期和设备额度。接口关闭时，包括匿名状态探测在内的兼容路由返回 `404`。

停用插件会撤销该插件的读者及播放会话。重新开启后，客户端需要再次登录。插件的访问和刷新凭据仅可用于 `/abs` 下的对应接口。

| 客户端操作 | 已实现的范围 |
| --- | --- |
| 连接 | 状态检查、登录、恢复会话、刷新和退出 |
| 浏览 | 授权书库、分页和排序、搜索、个性化书架、作者、演播者、系列、书目详情和封面。只有元数据的已发布书目也可浏览 |
| 收听记录 | 在听列表、读取、更新与清除个人进度 |
| 音频 | 已配置 mTLS App HTTPS 入口的部署支持直接播放、单段 Range 和跨轨进度。全部播放会话操作和音轨请求都要求该入口及访问凭据 |
| 兼容范围 | 以有声书为限。转码、播客、电子书、离线下载、媒体上传、上游管理 API 和实时 Socket.IO 超出范围 |

接口对照 Audiobookshelf 2.38.0，`GET /abs/status` 返回固定的 `serverVersion: "2.38.0"`。部分官方移动客户端直接请求匿名封面或音轨，可能显示占位封面或无法起播。客户端能否播放取决于其传递访问凭据和使用 mTLS 的能力。

完整的接口、请求字段、错误和示例见 [Audiobookshelf 兼容 OpenAPI 规范](../../api/audiobookshelf.openapi.json)。

对照资料见 [上游接口源码](https://github.com/advplyr/audiobookshelf/tree/1430c9fc642d586ff91c8d4cbed20aab2c47e473/server)和[官方移动端](https://github.com/advplyr/audiobookshelf-app)。

[有声书识别与整理](../audiobook-scanning.md)介绍本地扫描规则。扫描不依赖兼容接口开关。兼容接口会返回已识别的出版信息、类型、系列卷序和章节。

## 登录和浏览

`POST /abs/login` 接收 `username` 和 `password`。响应始终在 `user.accessToken` 返回访问令牌。带 `x-return-tokens: true` 登录时，`user.refreshToken` 包含刷新令牌，随后用 `x-refresh-token` 调用 `POST /abs/auth/refresh`。默认通过 `refresh_token` Cookie 返回刷新令牌，响应中的 `user.refreshToken` 为 `null`。发起基于 Cookie 的刷新和退出时，`Origin` 必须与部署配置完全一致。

每次刷新后使用新令牌。访问令牌默认有效 15 分钟，凭据族默认自登录起有效 30 天。用 `POST /abs/api/authorize` 恢复会话信息，或用 `POST /abs/logout` 撤销当前设备会话。

以下示例需要设置 `ABS_BASE`（如 `https://library.example.org/abs`），并将 `ABS_USERNAME`、`ABS_PASSWORD` 导出到环境。

```sh
session=$(jq -n '{username:env.ABS_USERNAME,password:env.ABS_PASSWORD}' |
  curl --fail --silent --show-error \
    -H 'Content-Type: application/json' -H 'x-return-tokens: true' \
    --data-binary @- "${ABS_BASE}/login")
access_token=$(printf '%s\n' "$session" | jq -er '.user.accessToken')

curl --fail --silent --show-error \
  -H "Authorization: Bearer ${access_token}" \
  "${ABS_BASE}/api/libraries?include=stats"
```

封面路径 `media.coverPath` 以 `/api/items/` 开头，须拼接在 `ABS_BASE` 之后。受保护的 `GET` 和 `HEAD` 优先使用 `Authorization`，未提供该头时接受单个 `token` 查询参数。

## 播放

使用部署提供且以 `/abs` 结尾的 App HTTPS 地址。向 `POST /api/items/{id}/play` 发送访问 Bearer，并在 TLS 连接出示该入口信任的客户端证书。从响应读取 `audioTracks[].contentUrl`，拼接在相同的 App 地址后，携带同一设备的访问凭据和证书请求音轨。可发送 `Range: bytes=0-1023` 获取音轨的前 1,024 字节。

`currentTime` 是相对整本书起点的秒数，计算时将音轨的 `startOffset` 加到轨内位置。向 `POST /api/session/{id}/sync` 报告进度，结束时调用 `POST /api/session/{id}/close`。
