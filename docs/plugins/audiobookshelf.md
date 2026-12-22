# 连接 Audiobookshelf 客户端

兼容接口默认关闭，管理员可在「管理后台 → 插件中心」启用「Audiobookshelf 协议兼容层」。在浏览器打开站点 HTTPS 地址加 `/abs`，例如 `https://library.example.org/abs`。点击「复制服务器地址」，在听书 App 里添加 Audiobookshelf 服务器，粘贴地址并使用普通读者账号登录。浏览和播放共用这个地址，无需安装设备证书。管理员账号不能在兼容客户端登录。同一账号下，能识别为同一次安装的重复登录只占一个设备名额，使用该读者的服务期和设备额度。接口关闭时，包括匿名状态探测在内的兼容路由返回 `404`。

启用[Telegram 强制绑定](../telegram.md)的站点，读者须先在网站完成绑定，再登录兼容客户端。

停用插件会撤销该插件的读者及播放会话。重新开启后，客户端需要再次登录。插件的访问和刷新凭据仅可用于 `/abs` 下的对应接口。

| 客户端操作 | 已实现的范围 |
| --- | --- |
| 连接 | 状态检查、登录、恢复会话、刷新、退出、查看及撤销自己的兼容设备会话、使用原密码改密 |
| 浏览 | 授权书库、统计、分页、排序、搜索、系列折叠、批量详情、个性化书架、作者详情、作者作品和本地头像、演播者、系列、书目详情和封面。只有元数据的已发布书目也可浏览 |
| 收听记录 | 在听列表、批量进度、隐藏续听项、离线同步、个人历史、听书统计和年度总结。书签与原生端共用 |
| 播放列表 | 与原生端共用同一书库内只含整本的书单，可查看自己的合集并复制为播放列表。加入单集后，整份书单只在支持选集的客户端和网页显示 |
| 音频 | 支持原轨直接播放、单段 Range、跨轨进度和 HLS 转码。创建和管理播放会话需要有效的兼容访问凭据，播放遵循书库授权和同时播放数量限制 |
| 下载 | 支持单轨、整书及同库多书下载。每次请求检查目标书库的下载授权和媒体策略，下载名额与原生端共用 |
| 兼容范围 | 以有声书为限。播客、电子书、媒体上传、上游管理 API 和实时 Socket.IO 超出范围 |

接口对照 Audiobookshelf 2.39.0，`GET /abs/status` 返回固定的 `serverVersion: "2.39.0"`。部分客户端请求封面时没有附加登录凭据，可能显示占位封面。

首次接入可按[客户端配置与联调步骤](../develop/audiobookshelf.md)验证。若站点启用媒体策略，播放和下载须分别在策略的 `playback` 和 `download` 中允许 `audiobookshelf`。下载暂停开关同样生效。完整的接口、请求字段、错误和示例见 [Audiobookshelf 兼容 OpenAPI 规范](../../api/audiobookshelf.openapi.json)。

对照资料见 [上游接口源码](https://github.com/advplyr/audiobookshelf/tree/59fedc7ebd3f1b623a335ec14736de6f6d8c0331/server)和[官方移动端](https://github.com/advplyr/audiobookshelf-app)。

[有声书识别与整理](../audiobook-scanning.md)介绍本地扫描规则。扫描不依赖兼容接口开关。兼容接口会返回副标题、分类、系列卷序和章节。为兼容旧客户端，语言、出版社和出版年代的筛选列表固定为空。

文件列表优先显示音轨标题和格式后缀，如 `0001 礼物.m4a`。一轨对应一章时，重复的 `Chapter 1` 等占位标题会使用对应音轨名。已有的分章名称、位置、书签和播放进度均保留。若 App 仍显示旧名称，重新加载书目详情以更新本地缓存。

## 设备名额

继续使用原来的 `/abs` 地址。提供安装 ID 的 App 按安装计数。没有可识别的安装 ID 时，同一账号的所有 ABS 客户端合计只占 **1 个设备名额**，与登录间隔、网络地址、客户端版本无关。例如一个网页登录和三台无标识 ABS 手机合计占 2 个名额。播放、下载的并发上限仍按账号执行。

共享名额下，各次登录独立续期、退出。最后一个有效登录退出时释放共享名额。在网页「我的 → 设备安全」撤销「Audiobookshelf（共享名额）」会退出所有无标识 ABS 客户端。只想退出一台时，请在对应 App 内退出。详见[客户端接入](../develop/audiobookshelf.md#登录和浏览)。

若 App 显示旧目录、封面空白或提示书库加载失败，先检查 `/abs/login` 的响应。出现 `429` 且 `details.reason` 为 `devices` 时，在网页「我的 → 设备安全」检查有效设备，撤销不再使用的 Audiobookshelf 登记。撤销会使该设备上的兼容会话全部失效，已同步进度和书签会保留。若原因为 `authentication_rate`，请停止反复刷新，按 Retry-After 等待。

## 登录和浏览

`POST /abs/login` 接收 `username` 和 `password`。响应始终在 `user.accessToken` 返回访问令牌。为兼容旧版客户端，登录和刷新时 `user.token` 返回同一枚短期令牌。带 `x-return-tokens: true` 登录时，`user.refreshToken` 包含刷新令牌，随后用 `x-refresh-token` 调用 `POST /abs/auth/refresh`。默认通过 `refresh_token` Cookie 返回刷新令牌，响应中的 `user.refreshToken` 为 `null`。发起基于 Cookie 的刷新和退出时，`Origin` 必须与部署配置完全一致。

每次刷新后使用新令牌。访问令牌默认有效 15 分钟，凭据族默认自登录起有效 30 天。用 `POST /abs/api/authorize` 恢复会话信息，或用 `POST /abs/logout` 退出。带安装 ID 的设备会退出该安装的全部登录，共享名额下只退出当前登录。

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

向 `POST /abs/api/items/{id}/play` 发送访问 Bearer。从响应读取 `audioTracks[].contentUrl`，拼接在同一个服务器地址（含 `/abs`）后，携带同一设备的访问凭据请求音轨。可发送 `Range: bytes=0-1023` 获取音轨的前 1,024 字节。

客户端请求转码或声明不支持原格式时，服务器返回整书 HLS 播放列表。播放器按需请求音频片段。兼容客户端与原生端共用转码队列和缓存限额。

部分播放器会自动请求 `/abs/public/session/{id}/track/{index}`。这里的会话 ID 是本次播放的临时凭据，只能读取这次获准的音轨。关闭会话、过期、退出登录、撤销播放授权或停用插件后，原链接无法再次读取音频。只分享服务器地址，不要分享音轨链接或将完整请求地址写入日志。

`currentTime` 是相对整本书起点的秒数，计算时将音轨的 `startOffset` 加到轨内位置。向 `POST /abs/api/session/{id}/sync` 报告进度，结束时调用 `POST /abs/api/session/{id}/close`。


## 离线和下载

单轨下载可续传。整本多轨书和同一书库的多本书会打包为 ZIP，只含当前授权的音轨。一次下载多本书时，按书占用下载名额，名额不足时可减少所选书目。下载权限由管理员分别授权。

离线记录按同一会话的累计听时合并。重复同步不会叠加听时，过期的离线记录不会覆盖较新的进度或撤销清空操作。离线听时用于个人统计，不参与站点听书奖励。

在兼容端修改密码需要当前密码。修改后旧登录凭据失效。使用刷新令牌的客户端应保存新凭据，其他设备请重新登录。
