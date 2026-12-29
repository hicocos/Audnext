# 接入 Audiobookshelf 兼容 API

使用已有 Audiobookshelf（ABS）客户端时，先查看[插件配置与兼容范围](../plugins/audiobookshelf.md)。开发新播放器可从[原生 API 入门](api.md)开始，需要搬迁书库和个人记录请看[数据导入](../abs-import.md)。

## 在客户端填写地址

1. 管理员在「管理后台 → 插件中心」启用「Audiobookshelf 协议兼容层」。默认关闭，此时连 `GET /abs/status` 也会返回 `404`。
2. 在浏览器中打开 `https://books.example.org/abs`，把域名替换为自己的站点。点击「复制服务器地址」。
3. 在 App 中添加 Audiobookshelf 服务器，粘贴完整地址，保留结尾的 `/abs`。用本站普通读者账号登录，即可浏览和收听获准的书目。无需安装设备证书或更换端口。管理员账号不能在这里登录。

可以先匿名检查已启用的站点。兼容标识 `serverVersion` 为 `2.39.0`，表示所对照的 ABS 版本。

```bash
curl --fail --silent --show-error https://books.example.org/abs/status
```

同一账号的同一安装实例可重复登录，只占一个设备名额。停用插件会撤销兼容凭据并结束兼容播放会话，重新启用后须重新登录。

## 登录和浏览

如果登录返回 `TELEGRAM_BINDING_REQUIRED`，请读者先在网站完成绑定，再用原账号登录兼容客户端。

`POST /abs/login` 发送 `{"username":"reader","password":"replace-with-reader-password"}`，请求头带 `Content-Type: application/json` 和 `x-return-tokens: true`。取响应里的 `user.accessToken`、`user.refreshToken`。需要登录验证的站点还须按[极验流程](api.md#登录刷新与退出)提交 `geetest`。

客户端首次安装时生成并保存一个随机 UUID。每次密码登录都把它放在 `X-Device-Id` 头或 JSON 的 `deviceId` 字段，重试、切换网络和升级后继续使用原值。也兼容 `X-ABS-Device-Id`、`device_id` 和 `deviceInfo.deviceId`。同时传多个值时各值须一致，去掉首尾空白后为 1 至 256 个 UTF-8 字节。请勿使用硬件序列号、机型或所有安装共享的固定字符串。安装 ID 只用于匹配已验证账号下的设备，不能用它访问书库。同一安装 ID 占用一个名额，退出该安装会使它的所有登录失效。

没有安装 ID 时，服务器可用 `__Secure-audnext-abs-device` Cookie 或原有的 ABS 凭据匹配已登记的设备。Cookie 只发往 `/abs/login`，不能用于登录或读取书库。没有可用标识的 ABS 客户端，**同一账号合计占用一个共享设备名额**。不限制重登间隔，换网络、换客户端或重启服务都不会增加共享名额。不同账号分别计数，网页端和有安装 ID 的设备各自计数。

同一共享名额下，每次密码登录都获得独立的访问和刷新令牌。播放、进度上报和下载续传要使用发起操作的登录，令牌刷新后仍是同一次登录。一个 App 退出不影响其他登录，最后一次有效登录退出后释放名额。网页「我的 → 设备安全」撤销「Audiobookshelf（共享名额）」会结束该账号全部无标识 ABS 登录。播放和下载继续分别受账号并发上限约束。客户端应优先串行调用 `POST /abs/auth/refresh` 并保存返回的两枚新令牌。

| 操作 | 请求与结果 |
| --- | --- |
| 恢复登录 | `POST /abs/api/authorize`，携带 `Authorization: Bearer <user.accessToken>` |
| 列书库 | `GET /abs/api/libraries?include=stats`，取 `libraries[].id` |
| 列书目 | `GET /abs/api/libraries/{id}/items?limit=20&page=0`，取 `results[].id`。页码从 0 开始，省略 `limit` 或传 0 会返回所有匹配项 |
| 搜索 | `GET /abs/api/libraries/{id}/search?q=科幻&limit=10`，对关键词做 URL 编码。`limit` 分别限制各组结果 |
| 详情与封面 | `GET /abs/api/items/{id}`，有 `media.coverPath` 时按下文拼接，并附访问凭据 |
| 刷新 | `POST /abs/auth/refresh`，空正文，传 `x-refresh-token: <user.refreshToken>`。成功后同时替换两枚凭据 |
| 退出 | `POST /abs/logout`，空正文。依次优先使用刷新请求头、刷新 Cookie、访问 Bearer，退出当前登录。有安装 ID 时撤销该安装 |

默认登录方式把刷新凭据写到 `refresh_token` Cookie，JSON 中 `user.refreshToken` 为 `null`。使用 Cookie 刷新或退出时需要精确同源的 `Origin`。受保护的 GET、HEAD 缺少 Authorization 时也兼容单个 `token` 查询参数。优先使用请求头，避免令牌进入 URL 和日志。

站点配置了持久密钥 `AB_INVITE_KEY_FILE` 时，新版兼容入口签发的访问令牌包含 JWT `exp`（Unix 秒），客户端可以据此提前续期。没有持久密钥的站点继续签发不透明凭据。升级前发出的短期访问令牌在原有效期内仍可用。刷新令牌按原样保存并发送，每次续期后替换两枚凭据。服务端仍逐次检查登录状态、过期时间和书库权限。

### 用 curl 验证登录和书库权限

以下 Bash 示例使用 curl 和 jq，适用于无需人机验证的测试账号。将示例地址换成自己的站点。示例只输出书库名称，退出时注销本次登录。不要开启命令跟踪。

```bash
(
  set -euo pipefail
  base='https://books.example.org/abs'
  read -rp '用户名 ' username
  read -rsp '密码 ' password
  printf '\n'
  session=$(printf '%s\n' "$username" "$password" |
    jq -Rn '{username: input, password: input}' |
    curl -fsS -H 'Content-Type: application/json' -H 'x-return-tokens: true' \
      --data-binary @- "$base/login")
  unset password
  access=$(jq -er '.user.accessToken' <<<"$session")
  refresh=$(jq -er '.user.refreshToken' <<<"$session")
  logout() {
    printf 'x-refresh-token: %s\n' "$refresh" | curl -fsS -H @- -X POST "$base/logout" -o /dev/null
  }
  trap logout EXIT
  printf 'Authorization: Bearer %s\n' "$access" |
    curl -fsS -H @- "$base/api/libraries?include=stats" | jq -r '.libraries[].name'
)
```

## 作者、播放列表和书签

以下请求使用当前设备的 ABS 访问凭据。创建和修改时发送 JSON，无需原生接口的幂等键。

- 从 `GET /abs/api/libraries/{id}/authors` 取得作者 ID。用 `GET /abs/api/authors/{id}?include=items,series` 读取作品。`libraryItems` 包含全部可见作品，`series[].items` 按卷序分组，组内的 `media.metadata.series` 是单个对象。作者跨库共用 ID，需要限定书库时追加 `&libraryId=书库UUID`。`imagePath` 有值时可请求 `GET /abs/api/authors/{id}/image`。
- `GET /abs/api/playlists` 返回 `playlists`。`GET /abs/api/libraries/{id}/playlists?limit=20&page=0` 返回 `results`、`total`、`limit` 和 `page`。每个列表成员包含 `libraryItemId` 和展开的 `libraryItem`。大书单建议开启 gzip。
- 向 `POST /abs/api/playlists` 提交 `{"libraryId":"书库UUID","name":"通勤","items":[{"libraryItemId":"书目UUID"}]}`。可省略 `items` 创建空列表。
- 网页和兼容端共用单库的整本书单。收藏、跨库书单、没有所属书库的空书单及含单集的书单都不会出现在兼容端。已有书单加入单集后，兼容端无法再读取或编辑整份书单。可通过[原生书单接口](api.md#书单选集)管理选集。
- `GET /abs/api/playlists/{id}` 读取详情。`PATCH /abs/api/playlists/{id}` 可改名、改说明，或提交全部可见成员的新顺序。向 `POST /abs/api/playlists/{id}/batch/add` 或 `POST /abs/api/playlists/{id}/batch/remove` 提交 `{"items":[{"libraryItemId":"书目UUID"}]}`。移除最后一项会删除列表，也可以用 `DELETE /abs/api/playlists/{id}` 主动删除。
- `GET /abs/api/me/bookmarks` 读取全部可见书签，`GET /abs/api/me/bookmarks/{id}` 只读一本。向 `POST /abs/api/me/item/{id}/bookmark` 提交 `{"time":75.125,"title":"从这里继续"}`。时间按整书秒数计算，精确到毫秒。重复提交同一位置会更新标题。`PATCH /abs/api/me/item/{id}/bookmark` 仅更新已有记录，`DELETE /abs/api/me/item/{id}/bookmark/{time}` 按时间删除。若原生端在同一位置保留多条书签，操作只影响最近编辑的一条。

## 目录、合集和文件名

- 从 `GET /abs/api/libraries/{id}/stats` 读取有权查看的书库统计。使用 `GET /abs/api/libraries/{id}/items?collapseseries=1` 时，先筛选、折叠再分页。`collapsedSeries.libraryItemIds` 只含可见书目。系列筛选时 `media.metadata.series` 是对应的单个系列对象。
- 个性化首页支持继续收听、续听系列、最近添加、最近系列、发现、再次收听和新作者。空书架省略。按 `type` 区分书目、系列和作者。
- 向 `POST /abs/api/items/batch/get` 提交 `{"libraryItemIds":["书目UUID"]}`。返回的 `libraryItems` 按请求顺序去重。任一本书不存在或不可读时整批返回 404。
- 从 `GET /abs/api/collections`、`GET /abs/api/collections/{id}` 或 `GET /abs/api/libraries/{id}/collections` 读取本人单库书单。通过 `POST /abs/api/playlists/collection/{id}` 复制为独立的个人播放列表。普通读者不能修改共享合集。
- `GET /abs/api/search/providers` 仅提供本站可见书库。可按书名查询 `search/books` 和 `search/covers`，按 `q` 查询 `search/authors`，用 `search/chapters?id=书目UUID` 查章节。`asin` 只匹配读者可见的同名标签或 `ASIN:编码` 标签。不会调用管理员配置的外部服务。
- 文件列表显示 `libraryFiles[].metadata.filename` 或 `media.audioFiles[].metadata.filename`，例如 `0001 礼物.m4a`。内部标识 `ino` 只用来定位文件。章节标题取自 `media.chapters[].title`。无意义的占位名会优先采用对应的音轨标题。

## 音轨和整书下载

登录及恢复会话时读取 `user.permissions.download`。站点策略允许兼容下载且至少一个可读书库有下载权限时为真。每次下载还会检查对应书库的授权。

从书目详情的 `media.audioFiles[].ino` 或 `libraryFiles[].ino` 取音轨标识，使用 `GET /abs/api/items/{id}/file/{ino}/download`。`id` 是书目 ID，`ino` 是当前版本的音轨 UUID。不要用轨序号或本地文件路径。可用 `HEAD /abs/api/items/{id}/file/{ino}/download` 查看长度和 ETag，再用单段 Range 和 If-Range 续传。完整下载返回 200，部分下载返回 206。

访问 `GET /abs/api/items/{id}/file/{ino}` 时，同一次登录的有效直放会话可以读取该版本的音轨。没有对应会话时，按下载权限和名额处理。

`GET /abs/api/items/{id}/download` 返回单个音频文件或多轨 ZIP。`GET /abs/api/libraries/{id}/download?ids=书目UUID,书目UUID` 返回同库多书 ZIP，按书分别占用名额，遇无权书目整批拒绝。ZIP 在线生成，仅含授权音轨，支持 HEAD 查询长度，下载时请使用完整 GET。

## 播放与上报进度

使用登录时的同一个 HTTPS 地址。创建、查询、同步和关闭会话需要同一次兼容登录的访问凭据。书库需要允许收听，站点媒体策略也要允许 `audiobookshelf`。向 `POST /abs/api/items/{id}/play` 发送播放器实际支持的 MIME 类型。

```json
{"supportedMimeTypes":["audio/mpeg","audio/mp4"],"mediaPlayer":"example-player"}
```

保存响应的 `id` 作为会话 ID。同一次登录只保留一路播放，刷新令牌后仍是同一次登录。起播超时后，以相同播放方式重试相同书目和版本，只要起始进度未变、尚未提交进度且会话有效，就可以返回同一 ID。拿到相同 ID 时请保留该会话。

续播、换书或切换播放方式时，若返回新 ID，之前的会话和音频链接随即失效。请改用新 ID 和新地址。切换前请先同步进度，旧会话迟到的关闭请求不会改写当前进度。起播失败会保留原会话。其他登录独立计数，即使共用一个设备名额也不会互相结束播放。

用 `currentTime` 与 `audioTracks[].startOffset` 选择起播轨。把返回的 `contentUrl` 或 `coverPath` **追加**到含 `/abs` 的基地址，避免 URL 解析器丢掉前缀。以下示例同样适用于封面。

```js
function absUrl(base, path) {
  if (!/^\/(api|hls|public\/session)\//.test(path)) throw new Error("无效的 ABS 路径")
  const url = new URL(base.replace(/\/$/, "") + path)
  if (!/^\/abs\/(api|hls|public\/session)\//.test(url.pathname)) throw new Error("路径超出 ABS 入口")
  return url
}
// absUrl("https://books.example.org/abs", session.audioTracks[0].contentUrl)
```

当 `playMethod` 为 0 时，按原轨播放。请求 `forceTranscode: true` 或客户端不支持原格式时，`playMethod` 为 2，唯一音轨的 `contentUrl` 指向 `/hls/{id}/output.m3u8`。按播放列表的相对路径取 TS 片段，支持跳转。强制直放 `forceDirectPlay` 优先。HLS 地址同样只在有效的播放会话内可用。

新版直放地址使用 `GET /abs/public/session/{id}/track/{index}`，可供无法转发登录头的系统播放器使用。`id` 是本次播放的临时凭据，`index` 取自 `audioTracks[].index`。可用 `Range: bytes=0-1023` 读取音轨前 1,024 字节。显式提交的访问头或 `token` 必须有效且属于发起播放的登录。旧站点返回的 `/api/session/{id}/track/{index}` 仍须带访问凭据。临时链接只允许读取当前会话的音轨，无法浏览书库或修改进度。会话结束、过期、退出登录、收回播放授权或停用插件后链接失效。请勿分享或记录完整的播放地址。

部分系统播放器解析以 `/` 开头的地址时会舍弃基地址里的 `/abs`。随附的 Nginx 入口会将站点根目录下带会话 ID 的 `/public/session/{id}/track/{index}`、`/hls/{id}/output.m3u8` 和 `/hls/{id}/output-{毫秒}.ts` 的 GET 和 HEAD 请求转回原兼容入口，沿用相同的鉴权和并发限制。客户端仍应保留 `/abs`，以兼容其他反向代理。

ABS 播放时间用**整书秒数**。第二轨从 60 秒开始，轨内已经播放 15.5 秒，`currentTime` 就是 75.5。向 `POST /abs/api/session/{id}/sync` 提交本次增量，`timeListened` 只填自上次上报以来的实际听时，单次最多记 120 秒。跳转时只提交 `currentTime`。

```json
{"currentTime":75.5,"timeListened":12}
```

结束时调用 `POST /abs/api/session/{id}/close`，可空正文或附最后一次进度。同步与关闭成功都返回 **200 空正文**，不要强制解析 JSON。若其他进度接口已经保存了相同版本、音轨和毫秒位置，同步会保留这次听时并沿用已确认的进度修订。不同位置并发更新仍可能返回 `409 CONFLICT_PENDING`，此时保存 `details.conflict_id`，由读者在原生端[解决进度冲突](playback.md#两台设备同时收听)。

## 离线同步和个人记录

- `PATCH /abs/api/me/progress/batch/update` 接收进度数组，每条带 `libraryItemId`，可提交 `currentTime`、`progress`、`isFinished`、`hideFromContinueListening`。无效或已移除的书目会跳过。
- `GET /abs/api/me/progress/{id}/remove-from-continue-listening` 隐藏单本，单本 PATCH 可设 `hideFromContinueListening: false` 恢复。系列使用 `GET /abs/api/me/series/{id}/remove-from-continue-listening` 或 `readd-to-continue-listening`。这些 GET 会更新个人设置，勿自动预取。
- `POST /abs/api/session/local` 上传一个离线会话，成功返回 200 空正文。`POST /abs/api/session/local-all` 接收 `{"sessions":[…]}`，逐条查看 `results[].success` 和 `progressSynced`。两种批量写入均受读者同步条数上限约束。单条至少提供稳定的 `id`、`libraryItemId`、`updatedAt` 和 `currentTime`。起止时间用 Unix 毫秒，`timeListening` 是会话累计听时秒数。重复同步不会重复累计，旧记录不会覆盖较新的进度。离线听时只参与个人统计。
- `GET /abs/api/me/listening-sessions` 和 `GET /abs/api/me/item/listening-sessions/{id}` 支持 `page` 和 `itemsPerPage`。用 `GET /abs/api/me/listening-stats` 和 `GET /abs/api/me/stats/year/{year}` 查看个人汇总及年度情况，按 UTC 统计。
- `GET /abs/api/me/sessions` 只显示本人兼容会话，`DELETE /abs/api/me/sessions/{id}` 撤销指定登录。共享名额下每次登录单独列出，带安装 ID 的设备按安装列出。向 `PATCH /abs/api/me/password` 提交 `password` 和 `newPassword`。旧凭据全部失效。携带同一登录的有效 `x-refresh-token` 时，保存返回的 `user.accessToken` 和 `user.refreshToken`。Cookie 模式使用新的刷新 Cookie，未提交刷新凭据时需要重新登录。

## 兼容范围与排查

| 现象 | 先检查 |
| --- | --- |
| `404 NOT_FOUND` | 检查地址是否保留 `/abs`、插件是否启用、书目是否仍可见及音轨是否属于当前版本。接口不存在时也会返回同一提示 |
| 下载返回 403 或 429 | 403 时检查目标书库的下载权限和媒体策略。429 时按 Retry-After 等待下载名额 |
| 登录返回 429 | `details.reason=devices` 表示设备名额用完，可用已有刷新令牌续期，或在网页「我的 → 设备安全」撤销不用的设备。`authentication_rate` 表示重试过密，按 Retry-After 等待后再试 |
| 登录成功但封面为空 | 检查 `coverPath` 是否为空，是否保留 `/abs`，图片加载器是否附加了兼容访问凭据 |
| 可浏览、无法起播 | 检查播放授权、同时播放数量、媒体策略和音频格式。确保客户端保留了地址里的 `/abs`，且使用了本次播放的会话 ID |
| 创建播放会话返回 429 | `details.reason=active_playback` 表示同时播放的名额已满。先用当前登录重新起播，无需删除设备。若其他登录占满名额，请在对应客户端结束播放或退出，反复登录不会释放旧名额 |
| `409 DIRECT_UNSUPPORTED` | 取消强制直放，提交播放器支持的 MIME 类型 |
| 登录后频繁掉线 | 检查刷新后是否替换了两枚令牌，以及是否误用原生凭据。优先刷新，避免反复创建登录会话 |

支持有声书目录、个性化书架、搜索、作者详情、封面、个人进度、书签、播放列表、直放、HLS 转码、离线记录和授权下载。播客、电子书、上传、上游管理接口及 Socket.IO 超出兼容范围。完整字段见 [ABS OpenAPI](../../api/audiobookshelf.openapi.json)，导入工具时 `servers.url` 已包含 `/abs`。
