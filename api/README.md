# Audnext API 接入指南

开发 Audnext 网页、移动端或运维工具时使用原生接口。连接现有 Audiobookshelf 客户端时使用兼容接口。两份契约均可导入支持 OpenAPI 3.1 的工具。[原生 API](openapi.json) · [Audiobookshelf 兼容 API](audiobookshelf.openapi.json) · [OpenAPI 3.1.1 规范](https://spec.openapis.org/oas/v3.1.1.html)

| 调用方 | 入口 | 认证方式 |
| --- | --- | --- |
| 同源网页 | `/api/v1` | 登录选择 `transport: "web"`，由浏览器管理 Cookie。持有书库播放权限且站点允许网页播放时可直接使用网页播放器。 |
| 原生客户端 | `/api/v1` | 登录选择 `transport: "bearer"`，以 `Authorization: Bearer …` 访问。受保护的播放操作同时要求部署配置的 mTLS App 入口。 |
| Audiobookshelf 客户端 | `/abs` | 管理员开启兼容插件后，普通读者在同一 HTTPS 地址登录、浏览、同步离线进度、书签和单库整本书单、查询个人统计、直放或转码播放及按授权下载音轨和整书，无需设备证书。停用后返回 404，再次开启需重新登录。[兼容范围](../docs/plugins/audiobookshelf.md) |
| [Telegram 机器人](../docs/telegram.md) | `/admin/telegram`、`/admin/telegram/operations`、`/me/telegram/pair`、`/me/telegram`、`/auth/telegram` | 绑定、私聊服务与运营。原生客户端兼容方式见[身份接入](../docs/develop/api.md#登录刷新与退出)。 |
| 第三方目录插件 | `/extensions/{id}/{endpoint}` | 插件已安装且启用时可用，读取需要 Audnext 原生 Bearer。端点名称和输出字段由插件包声明。[插件包格式](../docs/plugins/README.md) |

首次部署时，网页根据 `GET /api/v1/site` 返回的 `setup_required` 显示初始化表单。向 `POST /api/v1/auth/setup` 提交 `username`、`password` 和可选的 `site_name` 后，收到 `204` 即可登录。已经完成初始化的实例返回 `409 SETUP_COMPLETE`。

## App 接入路径

| 任务 | 指南 |
| --- | --- |
| 建立原生会话、轮换凭据、搭建书墙 | [原生 API 入门](../docs/develop/api.md) · [Python 联调示例](examples/app.py) |
| 读取音轨、跨轨续听、补传和解决冲突 | [播放会话与进度同步](../docs/develop/playback.md) |
| 使用已有 ABS 客户端 | [连接 Audiobookshelf 客户端](../docs/develop/audiobookshelf.md) |
| 自定义只读书目接口 | [安装和编写书目插件](../docs/develop/plugins.md) |
| 查参数、认证和错误码 | [接口速查](../docs/develop/reference.md) · [构建本版本的可搜索离线文档](../docs/develop/README.md) |

## 第一次调用

先访问站点的 `GET /api/v1/site` 读取公开规则。登录时向 `POST /api/v1/auth/login` 提交 JSON，填写 `username`、`password`、`transport` 和 `device_name`。已登记的客户端可将上次响应的 `device.device_id` 作为登录请求的 `device_id`。App 向 `POST /api/v1/auth/refresh` 发送仅含 `refresh_token` 的 JSON，不附加 Authorization 或刷新 Cookie。刷新后同时替换两枚凭据。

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

## 极验行为验 4.0

极验关闭时，`GET /api/v1/site` 不返回 `geetest`。开启后，`geetest.scenes` 仅包含已启用的场景。使用场景的 `captcha_id` 按[极验 Web 接入文档](https://docs.geetest.com/gt4/deploy/client/web/)初始化，前端仅传回 `geetest` 对象，包含 `lot_number`、`captcha_output`、`pass_token` 和字符串 `gen_time`。密钥只由本站服务端用于签名。每次业务请求使用新结果。

| 场景 | 适用请求 |
| --- | --- |
| `login` | `/auth/login`、`/auth/membership-points`、`/auth/renew-membership` 及兼容入口 `/abs/login` |
| `join`、`invite`、`registration_code`、`recover` | 分别对应 `/auth/join`、`/auth/invite`、`/auth/registration-code`、`/auth/recover` |
| `avatar` | `POST /me/avatar/authorize`，仅发送验证结果，通过后再上传图片 |
| `checkin` | `POST /me/membership-points/claim`，仅在 `task` 为 `checkin` 时验证。听书领奖无需验证 |

`after=0` 表示每次验证。正数表示同一账号或邀请码每分钟允许先尝试的请求数。登录和重设密码先向本站提交业务请求，由服务端核对管理员身份。管理员凭正确密码、有效恢复码或当前会话免验。头像授权返回 `upload_token: null` 表示当前会话可直接上传。

收到 `403 GEETEST_REQUIRED` 时重新获取站点规则，完成验证后再提交一次。智能验证使用控制台默认策略。滑动和无感验证先向 `POST /geetest/challenge` 提交 `scene`，使用响应中的 `captcha_id` 及服务端签名的 `risk_type` 初始化 SDK，后者对应 Web 端的 `riskType`。方法由场景策略指定，详见[极验模式说明](https://docs.geetest.com/gt4/features/direct)。无感验证还要核对风险结果。过期、已使用或未通过的结果返回 `GEETEST_FAILED`。服务异常、方法或所需风险字段不符均拒绝。不得自动重试结果未知的写请求。

管理员通过 `GET /admin/geetest` 读取当前配置。`provider` 为 null 或包含 `captcha_id`、`verified` 的对象。所有管理写请求都带当前 `revision` 并校验来源。

- `POST /admin/geetest/credential` 提交 `captcha_id`、`captcha_key` 和本次 `geetest`，二次校验通过才保存。ID 不变可省略密钥。管理员免验不适用于凭据校验或测试。
- `PUT /admin/geetest` 保存总开关 `enabled` 和完整策略 `policy`。每个场景可选 `smart`、`slide`、`invisible` 或 null，需先验证凭据才能分配方法。
- `POST /admin/geetest/challenge` 提交 `mode` 领取测试参数，随后向 `POST /admin/geetest/test` 提交 `mode` 和 `geetest`。成功返回 204，总开关关闭时也可测试。
- `DELETE /admin/geetest/credential` 提交仅含版本号的 JSON，移除凭据、关闭验证并清空所有场景分配。

## 从书目到播放

App 用设备证书和原生 Bearer 从 App 入口调用 `GET /api/v1/items/{item_id}`，核对 `permissions.play` 和 `availability`。普通站点的 Bearer 请求不具备播放入口条件。`GET /api/v1/site` 的 `web_playback` 与可选的 `web_download` 只表示网页策略。启用媒体策略时，客户端还须满足相应的通道与设备绑定要求，见[媒体策略](../docs/develop/plugins.md#媒体策略与书目插件的区别)。

1. 从书目列表取得 `item_id`。向 `POST /api/v1/playback/sessions` 提交当前设备 ID、播放偏好及支持的格式，并附上 `Idempotency-Key`。网络中断后重试同一次创建时，复用原键和请求内容。
2. 读取 `201` 响应中的 `session.session_id`、`target_id` 和 `state`。如果是 `preparing`，按 `retry_after_seconds` 等待，再请求 `GET /api/v1/playback/sessions/{session_id}/playback?target_id=…`。如果返回 `409 MEDIA_UNAVAILABLE`，当前媒体不可播放。
3. 当 `state` 为 `ready`，使用响应中 `resources[].url` 提供的地址。音轨支持字节范围请求，例如 `Range: bytes=0-1023`。成功的部分响应为 `206`，范围越界为 `416`。原生播放位置用毫秒，ABS 的整书播放时间用秒。
4. 通过 `POST /api/v1/sync/batches` 提交播放进度，结束播放时调用 `POST /api/v1/playback/sessions/{session_id}/close` 释放会话。关闭会话只释放播放名额和当前目标。原设备仍可在会话返回的 `sync_deadline_at` 之前补传已暂存的进度事件。服务端接受批次后，再从本地待同步队列移除。

网页使用同源 Cookie 读取音轨，App 使用设备 Bearer 并连接 mTLS 入口。原始封面在站点入口接受同源 Cookie 或设备 Bearer。下载清单和文件默认也支持这两种凭据，站点媒体策略可进一步限制入口。封面要求书库读权，下载还要求该书库的下载组授权。交付整本离线音频需按下载端点的认证和权限要求访问。[离线客户端说明](../clients/offline/README.md)

## 注册、续期和通知

| 场景 | 调用顺序 |
| --- | --- |
| 注册入站 | `GET /api/v1/site` 返回注册模式和 `registration_email_required`。邀请制下需提供邀请码。可用 `POST /api/v1/auth/invite` 检查，成功返回 204。开启邮箱验证时先向 `POST /api/v1/auth/registration-code` 提交邮箱及适用的邀请码，再向 `POST /api/v1/auth/join` 提交用户名、密码，以及适用的 `invite`、`email`、`email_code`。用户名和密码各至少 6 个字符，均禁止汉字，用户名忽略大小写。通过注册人机验证时，网页可同时提交 `web_device_name`。若 201 响应包含 `device`，则已通过 Cookie 登录该新账号。仅返回 `user_id` 时账号也已创建，需另行登录。不要重复提交注册。 |
| 任务与优惠 | 管理员通过 `GET /api/v1/admin/membership-points/overview` 查看当日统计，通过 `GET/PUT /api/v1/admin/membership-points/policy` 维护政策。旧客户端省略 `rewards` 可保留现有规则。日价乘以天数后，恰好 7、30、365 天分别减免对应百分比，最终价格向上取整。 |
| 领取奖励 | 已登录读者从 `GET /api/v1/me/membership-points` 的 `progress.day` 读取北京时间当日日期。向 `POST /api/v1/me/membership-points/claim` 提交 `{"task":"checkin","day":"2026-03-06"}` 或将任务改为 `listening`。开启签到验证后，签到请求须附带本次 `geetest` 结果。以账号、任务和日期去重，重试返回最新钱包。任务规则见[积分与会员](../docs/accounts.md#积分与会员)。 |
| 积分续期 | 已登录读者通过 `GET /api/v1/me/membership-points` 读余额和费率，再调用 `POST /api/v1/me/renew-membership`。会员到期后可在 168 小时保留期内使用 `/api/v1/auth/membership-points` 和 `/api/v1/auth/renew-membership`，按契约提供账号凭据。 |
| 站内消息 | 站点声明 `site_messages=true` 时，收件箱加 `include_messages=true` 读取管理员消息和反馈。后台先预览收件人数再发送。详见[站内消息和反馈通知](../docs/develop/api.md#站内消息和反馈通知)。 |
| 邮件通知 | 管理员用 `PUT /api/v1/admin/smtp` 保存发信配置，再用 `POST /api/v1/admin/smtp/test` 测试。返回 `204` 表示 SMTP 服务器已接受邮件。读者通过 `/api/v1/me/email` 设置接收偏好，通过 `/api/v1/me/email/verify` 验证地址。[账号与通知](../docs/accounts.md) |
| 用户邮箱限制 | `/api/v1/admin/smtp` 的 `email_filter` 包含 `enabled`、`mode`（`allowlist` 或 `blocklist`）和 `keywords`（用逗号或换行分隔）。省略整个对象保留原设置。注册、绑定或换绑地址不符合[关键词规则](../docs/accounts.md#邮件)时返回 `422 EMAIL_RESTRICTED`。公开站点信息不包含名单。 |

## 书库管理与移动端增量接口

下表中的路径均以 `/api/v1` 开头。修改请求继续遵守同源校验、鉴权与接口规定的幂等要求。请求字段与状态码见 [OpenAPI](openapi.json)，用户操作见[账号、邀请与权限](../docs/accounts.md)。

| 用途 | 请求与兼容行为 |
| --- | --- |
| 用户组 | `GET/POST /admin/groups`、`PUT/DELETE /admin/groups/{group_id}` 及 `PUT /admin/groups/{group_id}/members`。更新、删除或成员变更必须提供当前修订，成功后使用最新响应。创建或更新组时可同时传完整的 `limits` 对象，新建时使用 `limits.revision=1`，更新时使用当前限额修订。权限与限额在一个事务中保存。 |
| 生效权限 | `GET /admin/users?include_groups=true` 返回 `groups`、`individual_grants` 和合并后的 `grants`，可用 `group_id` 筛选。原有授权写接口只修改个人授权。 |
| 角色组限额 | `GET /admin/groups` 返回每组 `limits`。用 `PUT /admin/groups/{group_id}/limits` 提交完整的 8 项限额及该对象的 `revision`。多组账号每项取最高值，无组账号沿用内置组限额。`GET /me` 返回实际生效的 `limits`。 |
| 注册授权 | `PUT /admin/rules` 的 `default_group_id` 决定无邀请码的开放注册授权。通过邀请码加入时只使用指定角色组。邀请码允许指定暂未分配书库的组，注册后只获得该组限额。开放注册的自定义默认组仍须分配书库。管理员明确选择的邀请组可含书库下载权限。默认注册组只能授予浏览、收听权限。编辑、管理和发布权限均须手动授权。 |
| 邀请码与续期码 | 管理员向 `POST /admin/codes` 提交 `kind`（`invite` 或 `renewal`）、`quantity`、会员期限和可选限制，必传非零 UUID 格式的 `Idempotency-Key`。续生成、查询、复制、预览和确认操作见[接入说明](../docs/develop/api.md#邀请码与续期码)。 |
| 读者兑换 | 已登录读者使用 `POST /me/renewal-code/preview` 和 `POST /me/renewal-code/confirm`。密码验证入口在 `/auth/renewal-code/` 下，两步分别验证密码和适用的人机验证。预览后仅用同一账号的 `preview_id` 确认，重试返回原回执。 |
| 兼容接口 | 原 `/admin/invites` 路径保留，默认创建单次、无截止时间的邀请码。旧列表中的已停用和过期码显示为 `revoked`。原 Telegram 运营接口保留单次码操作。新客户端请用统一管理接口，邀请链接仍使用 `/app/#invite=短码`。 |
| 头像 | 先用 `POST /me/avatar/authorize` 提交验证结果，关闭时发送空对象。若返回 `upload_token` 非空，在 60 秒内用同一会话将其放入 `X-Avatar-Upload` 请求头，再用 `PUT /me/avatar` 上传不超过 128 KiB 的 256 × 256 JPEG。凭证仅可使用一次。关闭验证时也可直接上传。`GET /me/avatar/{avatar_id}` 仅供本人读取。`DELETE /me/avatar` 恢复默认头像。 |
| 作者与演播者头像 | `GET /discovery/entities` 可返回 `avatar`。`avatar.url` 为 HTTPS 直链时由客户端直接显示，为 null 时使用 `GET /discovery/avatars/{avatar_id}`。站点管理员以 `PUT /admin/entities/{entity_id}/avatar` 提交 256 × 256 JPEG（至多 128 KiB）或 JSON 对象 `{"url":"https://images.example.org/photo.png"}`。用 `DELETE` 恢复默认图标。两种写操作均传 `If-Match`，值为带双引号的当前头像编号或 `"default"`。`409 AVATAR_CHANGED` 表示需重新读取。 |
| [人物头像搜索](../docs/plugins/avatar-search.md) | 管理员在 `PUT /admin/plugins/avatar-search` 启用后，按需向 `POST /admin/entities/{entity_id}/avatar/search` 提交单人查询。qidian、heiyan、kujiang、qimao 分别支持阅文书库、黑岩阅读、酷匠网、七猫中文网。matched_title 仅提示匹配的公开作品名，可用头像以实际显示为准。带 preview_id 的候选可通过 `GET /admin/entities/{entity_id}/avatar/previews/{preview_id}` 读取临时 JPEG，其余由浏览器匿名加载。确认后沿用人物头像 PUT 保存裁剪好的 JPEG。 |
| 反馈检索 | `GET /admin/feedback` 支持 `q` 搜索反馈正文和操作员可见的书名，最多 128 个字符，按字面匹配。可与 `item_id`、`status`、`category` 和分页参数 `after` 组合。 |
| 个人收听 | `GET /me/listening?days=7&time_zone=Asia%2FShanghai` 仅统计本人在当前可见书目上的收听。与总览共用时间口径，`previous` 为上一周期截至相同本地时间的去重汇总，`start_date` 为本期当地起始日，`previous_as_of` 为上期截止时刻。`previous_series` 和 `series` 按本地小时或日期偏移一一对应，空时段补零。 |
| 总览 | `GET /admin/operations/listening?days=7&time_zone=Asia%2FShanghai` 返回今日、近 7 天或近 30 天的收听趋势及前 5 本排行。`GET /admin/operations/attention?kind=ready` 分页返回待处理书库，均按管理权限限定范围。 |
| 设备和记录 | `GET /devices?state=active` 或 `revoked`。单个删除用 `DELETE /devices/{device_id}`，清空撤销历史用 `DELETE /devices?state=revoked`。个人安全记录支持 `DELETE /me/security-events/{event_id}` 和 `DELETE /me/security-events?through={event_id}`。 |
| 审计 | `GET /admin/events?scope=important&include_names=true`，另有 `routine` 和 `all`。邀请批次的生成和撤销记录使用 `batch_id` 关联。通过 `GET/PUT /admin/events/policy` 设置日常保留时间。向 `POST /admin/events/cleanup` 提交 `days` 和可选 `action` 预览，确认时原样带回条件、`through` 和 `expected=count`，再加 `confirm=true`。 |
| 入库 | 管理员用 `GET /admin/scan-directories?path=...` 预览目录，使用相对路径与返回的 `pin` 调用 `POST /admin/scan-roots`。新建书库默认授权内置角色组，传 `default_group_access=false` 可取消。书库管理者可查询 `GET /operations/libraries/{library_id}/roots`。扫描可指定 `root_id`，无有效目录返回 409。`GET /jobs` 支持 `library_id` 和 `hide_unchanged=true`。 |
| 重试 | `retry_of_job_id` 指向直接上一次任务。关联的重试成功后，`GET /jobs`、失败筛选、记录清理和运营概览会收起这条重试链上的失败记录。`GET /jobs/{job_id}` 保留原始状态和错误码，`retry` 提供成功或进行中的重试编号和状态。 |
| 自动扫描 | `GET /admin/operations/scan-automation` 读取全站策略、在线 worker 周期和临时清单积压。管理员用 PUT 提交当前 `revision`、`enabled`、`debounce_seconds`、`local_scans`、可空的 `reconcile_seconds`。版本冲突返回 409。绑定目录的 `pending` 提供待检查数量和时间，`attention?kind=waiting` 可定位书库。 |
| 扫描状态 | `deferred` 是本次自动执行的终态，后续检查已合并到目录变动中。局部扫描提供 `local_count`。原自动任务仅有覆盖中断时，成功核对相同目录后会从待处理记录收起，按 ID 查询仍可通过 `reconciled_by` 追溯恢复任务。 |
| 扫描设置 | 管理员通过 `GET/PUT /admin/rules` 读取和修改全站 `scanner_parse_subtitle`，默认关闭。更新需提交当前 `version` 和其他必填的站点规则字段。省略开关时保留原值。所有书库下次扫描使用新设置。 |
| 有声书识别 | `GET /operations/libraries` 返回每座书库的 `metadata_precedence`。使用 `PUT /operations/libraries/{library_id}/review` 提交 `review_new_items` 时可同时更新来源顺序，省略时保留原值。来源数组按优先级从低到高排列，默认值为 `["folderStructure","audioMetatags","nfoFile","txtFiles","opfFile","absMetadata"]`。六种来源各出现一次，下次扫描生效。详见[识别规则](../docs/audiobook-scanning.md)。 |
| 书库与最近入库 | `GET /items` 列出有权查看的书目。站点声明 `recent_item_sort: true` 后可用 `sort=recent` 按[入库时间分页](../docs/develop/api.md#用少量请求搭建首页)。旧站点省略该排序。 |
| 书目管理 | `GET /operations/items` 与单本详情可选 `include_cover=true` 和 `include_audio=true`。封面链接要求读权且书目可见。 |
| 专辑收藏 | `GET /me/shelf?cards=true&recent=true` 只返回个人收藏的专辑，按收藏时间倒序排列。 |
| 音频收藏 | 站点声明 `track_favorites: true` 后，`GET /me/track-favorites/albums` 按专辑汇总，`GET /me/track-favorites` 读取全部音频，可加 `item_id` 限定专辑。通过 `PUT`、`DELETE /me/track-favorites/{item_id}/{track_id}` 收藏或取消。参见[专辑与音频收藏](../docs/develop/api.md#专辑与音频收藏)。 |
| 续听与书单 | `GET /me/continue` 和 `GET /me/collections` 可加 `preview=true` 取得封面、时长和播放状态。书单可用 `summary=true` 查询可见数量，用 `collection_id` 只读指定书单。 |
| 片头片尾 | 用 `GET /items/{item_id}/skip-settings` 读取个人设置，`PUT` 保存两项秒数和预期修订号。详见[按专辑跳过片头片尾](../docs/develop/playback.md#按专辑跳过片头片尾)。 |

### 服务端版本检查

站点管理员通过 `GET /api/v1/admin/version` 读取运行中的服务端版本 `current_version`、检查状态 `status`、最近一次检查完成时间 `checked_at` 和最新正式版 `latest`。公开的 `GET /api/v1/site` 中 `version` 仍为站点规则修订号。无登录凭据返回 401，普通读者和书库运营员访问管理接口返回 403。

每个 API 进程在启动时及之后每 12 小时从 `https://api.github.com/repos/hicocos/Audnext/releases/latest` 检查一次，结果缓存在进程内。手动检查用 `POST /api/v1/admin/version/check`，无需请求体或幂等键。Cookie 请求须提供同源 `Origin`。并发检查复用同一请求，检查不会安装软件。

| 状态 | 显示方式 |
| --- | --- |
| `up_to_date`、`update_available`、`ahead` | 当前版本与正式版相同、发现新版、当前版本领先。`latest` 提供 `version`、`published_at` 和 `notes`。发布说明应按外部文本安全展示。 |
| `checking` | 检查进行中，`checked_at` 和 `latest` 为 `null`。稍后重新读取缓存。 |
| `unavailable` | GitHub 访问失败或响应无效。接口返回 200 和本机版本，`latest` 为 `null`。 |

### 书单选集

站点返回 `collection_tracks: true` 时，用 `GET /me/collections?named_only=true&include_tracks=true` 读取整本和选集书单。旧版整本接口及 Audiobookshelf 不展示含单集的书单。连接旧站点时过滤名称为空或 ID 为全零 UUID 的旧播放队列。

| 操作 | 字段 |
| --- | --- |
| 检查是否已加入 | 在概要查询中传 `contains_item` 检查整本，加 `contains_track` 和 `include_tracks=true` 检查单集。 |
| 追加 | 用最新的 `expected_revision`、`base_entries: []` 及新增的 `entries`。整本只传 `item_id`，单集另带当前的 `track_id`。旧版整本接口使用 `base_item_ids: []` 和 `item_ids`。 |
| 排序与移除 | 用 `base_entries` 指明涉及的原条目，已有单集用 `source_track_id` 标识。同一专辑的选集自动按集序归组。删除含单集的整份书单须带 `include_tracks=true`。 |

播放时使用当前音轨，先校验 `track_current`、`preview.playable` 和书目时间轴。失效单集可移除。参见[请求示例和版本冲突处理](../docs/develop/api.md#书单选集)。

## 处理错误和监控

原生 API 的 JSON 错误包含 `code`、`message` 和 `request_id`。客户端用稳定的 `code` 选择处理流程，用 `message` 向用户解释。排查问题时保留 HTTP 状态码和 `X-Request-ID`。`HEAD` 请求通过响应头读取错误码。

| 响应 | 客户端处理 |
| --- | --- |
| `401` | 会话失效时按原传输方式刷新，刷新失败后重新登录。 |
| `403` / `404` | 区分书库权限、请求入口、资源可见性和插件开关。 |
| `409` / `422` | 根据错误码读取最新状态或修正输入。收到 `IDEMPOTENCY_KEY_REUSED` 时检查是否用同一键提交了不同请求。 |
| `429` / `503` | 账号排队达到角色组限额会返回 `429` 和 `details.limit`，全站队列满会返回 `503`。有 `Retry-After` 时按秒等待。达到收藏夹等固定配额时，需先释放配额。 |

运维探针位于独立受限入口。`/healthz` 用于判断进程存活，`/readyz` 用于判断服务能否接收流量。API 进程的 `/metrics` 需要专用机器 Bearer，worker 的指标从其受限监听地址抓取。[部署与运维](../deploy/README.md)

## 记录删除与批量清理

路径以 `/api/v1` 开头。单条删除成功返回 204。批量清理使用 POST，先提交筛选条件，核对返回的 `count`，再附上原样的 `snapshot` 确认。响应中的 `more` 表示还有记录需要重新预览。每次最多 10,000 条。集合或对应进度版本变化时返回 409，不执行此次清理。

| 对象 | 单条操作 | 批量操作 |
| --- | --- | --- |
| 邀请码（旧接口） | `DELETE /admin/invites/{invite_id}` 或 `DELETE /admin/invites/batches/{batch_id}`，可用码需显式加 `?revoke=true`。未完成的批次只支持整批撤销并删除 | `/admin/invites/cleanup`，传 `status` 为 `inactive`、`used`、`revoked` 或 `active`，可传搜索词 `q`。仅 `active` 会使选中的可用码失效，均跳过未完成批次 |
| 任务记录 | `DELETE /jobs/{job_id}/history` | `/jobs/history/cleanup`，必传 `hide_unchanged`，可带 `library_id`、`type` 和结束状态 `state` |
| 消息 | `DELETE /me/notifications/{notification_id}` | `/me/notifications/cleanup`，传布尔值 `unread`，为真时只清未读 |
| 最近收听 | `DELETE /me/recent/{item_id}?shelf=in_progress&revision=…` | `/me/recent/cleanup`，传 `shelf` 为 `in_progress` 或 `completed` |
| 单本收听历史 | `DELETE /items/{item_id}/history/{event_id}` | `/items/{item_id}/history/cleanup`，首次传空对象 |
| 反馈 | `DELETE /me/feedback/{feedback_id}?revision=…` 和 `DELETE /admin/feedback/{feedback_id}?revision=…` 分别移除个人记录和后台已解决的记录 | 无 |
| 日常日志 | `DELETE /admin/events/{event_id}` 仅限日常日志，保留独立的个人记录 | 沿用 `/admin/events/cleanup` 已有的 `through` 和 `expected` 确认协议 |

最近收听的「已听完」列表使用 `/items?cards=true&listening=completed_history` 及 `card.completion_revision`。一般书目查询的 `completed` 和 `in_progress` 仍按实际收听状态筛选。邀请记录删除后，`generated` 代表累计生成进度，仍显示的数量等于 `active + used + revoked`。详细的保留范围见[记录管理](../docs/accounts.md#手动移除记录)。
