# 原生 API 入门

开发 iOS、Android 或桌面 App，先用普通读者账号拿到一本书的 `item_id`，再接入[播放会话与进度同步](playback.md)。已有 Audiobookshelf 客户端可直接看[兼容接入](audiobookshelf.md)。

## 先跑通登录和书目列表

准备自己的站点地址和读者账号。下文用 `https://books.example.org` 代表示例站点。**请勿向文档站发送账号、令牌或设备证书。**

下载 [app.py](../../api/examples/app.py)，用 Python 3.11 或更高版本运行。脚本只用标准库，在终端提示输入密码。将示例域名和 `reader` 换成实际值。

```bash
python3 app.py https://books.example.org reader
```

成功时会看到站点、设备号、前 20 个可见书库，以及跨书库查询的前 20 本有音频的书。记下设备号和一本 `available` 书目的 ID。脚本会轮换一次凭据并在结束时退出，不写收听进度。

- 再次运行请加 `--device-id <上次的设备号>`。退出只结束本次登录，频繁新建设备会用完账号名额。
- 自签名站点加 `--ca /path/server-ca.pem` 信任该站点的服务端证书链。播放所需的客户端证书单独提供。
- 脚本不内置极验 SDK。遇到 `GEETEST_REQUIRED` 时按下文的登录验证流程接入。
- 书目为空时，先看书库列表。没有可见书库就检查读权，有书库时去掉 `has_audio=true` 区分只有书目信息的书和已有音频的书。

## 选对请求入口

先确定登录方式。[官方客户端](../../README.md#-连接客户端)与网页使用同源 Cookie。下文的 Python 示例使用 Bearer 会话。自建 Bearer 播放器需要分别配置**站点源地址**与**设备证书入口**，只包含 HTTPS 协议、主机和端口。实际 App 端口由管理员提供，不能从站点端口推算。

| 请求 | 入口与凭据 |
| --- | --- |
| 站点规则、登录、刷新 | 站点 `/api/v1`，按下文传请求体，不加访问令牌 |
| 书库、搜索、封面、个人进度与同步 | 站点 `/api/v1`，请求头 `Authorization: Bearer <access_token>` |
| Bearer 播放所需的书目详情、会话、音轨和 HLS 资源 | 使用独立 App 入口，如 `https://books.example.org:8444`。同时提供设备证书（mTLS）和原生 Bearer |
| 下载清单及文件 | 需要书库读权和下载组资格。按站点媒体策略选允许的入口，清单与文件使用同一身份 |
| 同源网页和官方客户端 | 站点 `/api/v1`，以 `transport: "web"` 登录，按路径分别使用访问和刷新 Cookie，写请求带精确同源的 `Origin` |
| [书目插件](plugins.md)与 [ABS](audiobookshelf.md) | `/extensions` 只用原生访问 Bearer，`/abs` 只用兼容入口签发的凭据 |

**判断能否播放时，请从实际播放入口读取书目详情。** 同一设备用 Bearer 在普通站点读到的 `permissions.play` 会是 `false`。只接入目录浏览时可以在普通站点读详情，无需设备证书。

## 登录、刷新与退出

先读 `GET /api/v1/site`。如果 `setup_required` 为 true，先在网页创建管理员，客户端无需代为初始化。登录前关注 `maintenance`、`registration`、`registration_email_required` 和可选的 `geetest`。`web_playback`、可选的 `web_download` 与 `media_notice` 描述网页和使用同源会话的官方客户端所遵循的媒体策略。使用设备 Bearer 播放时，请以设备证书入口返回的书目权限为准。

Telegram 有两种独立的公开信号。返回 `telegram_service` 时，私聊服务正在运行，客户端可以提供机器人入口。返回 `telegram_bot` 时，新注册还需绑定。后者可能仅约束新账号。登录时先省略 `telegram`，收到 `403 TELEGRAM_BINDING_REQUIRED` 后再显示绑定码输入框，用原登录请求补交 `"telegram":{"code":"绑定码"}`。绑定成功后再次登录省略这个字段。收到 `409 TELEGRAM_ALREADY_BOUND` 时清除绑定码，返回普通登录。切换站点或用户名时也应清除绑定码。校验 12 位长度前先去除空白和短横线。网站邮箱验证、注册和手动绑定沿用原有 12 位码或注册票据。不要记录密码、绑定码、票据或完整链接。

- `GET /api/v1/me/telegram/pair` 返回当前账号的 `bound`、`required` 和机器人的 `running`、`username`。站点返回 `telegram_bot`、当前机器人运行且账号未绑定时，若普通读者的 `required=false`，可提示自愿绑定并允许稍后处理。管理员的工单授权另行办理。
- 已登录读者向 `POST /api/v1/me/telegram/pair` 提交 `{"action":"bind","password":"当前网站密码","code":"本人私聊获取的12位绑定码"}`，使用当前会话并发送同源 `Origin`。成功返回 `{"bound":true}`，不会创建或替换会话。密码错误返回 `422 CURRENT_PASSWORD_INCORRECT`，码无效或过期返回 `422 TELEGRAM_PROOF_INVALID`，已绑定返回 `409 TELEGRAM_ALREADY_BOUND`。受限的未绑定账号仍须使用登录接口。
- 也可用 `action=issue` 验证密码，十分钟内在私聊使用 `/bind TG-…` 或 `?start=bind_TG-…`。这个码只允许在私聊消费。绑定后通过 `GET /api/v1/me/telegram` 查看提醒。
- `GET /api/v1/me/telegram` 返回当前读者的到期提醒 `subscribed` 和站点通知 `announcements`。新绑定默认均开启，退订后换绑也会保留关闭状态。是否可以实际投递仍受服务开关、会籍和社群状态限制。
- `PUT /api/v1/me/telegram` 保留原有 `revision`、`subscribed`。只有同时提交 `series=true` 才订阅多次提醒，具体日期用 `schedule.days` 展示。旧客户端无需改动。配置已变化时重新获取后确认。
- `PUT /api/v1/me/telegram` 也接受当前 `revision` 搭配单个字段 `announcements` 或 `leaderboard`，分别管理公告或匿名榜。用 `auto_renew=false` 关闭自动续期。只有私聊报价确认可以开启。`GET /api/v1/me/telegram` 返回授权上限 `auto_renew_limit` 及各服务可用状态。
- 站点返回 `book_requests=true` 时，允许 `POST /api/v1/me/feedback` 使用 `category=request`、`source=personal`。第一行是作品名称，全文最多 1200 字。重复或达到三张未完成工单上限分别返回 `409 REQUEST_DUPLICATE` 和 `409 REQUEST_LIMIT`。读取工单时 `source` 还可能为 `telegram`。原有状态、通知和版本判断不变。
- 管理端凭据、策略、菜单、频道、工单授权、广播预览确认见[接口契约](../../api/openapi.json)和[机器人说明](../telegram.md)。
- `PUT /api/v1/admin/telegram/menu` 中的 `lines` 按钮仍以 `urls` 保存纯 HTTPS 网址。可选的 `url_prefixes` 与网址一一对应，存放名称及分隔符。机器人逐项拼接前缀和网址，再以换行连接各项。省略前缀时保持每行一个网址。编辑其他设置时请原样回传这两个字段。

### Bearer 登录示例

向 `POST /api/v1/auth/login` 发送以下 JSON。所有 JSON 请求使用 `Content-Type: application/json`。首次省略 `device_id`，再次登录时传回服务端登记的设备号。

```json
{
  "username": "reader",
  "password": "replace-with-reader-password",
  "transport": "bearer",
  "device_name": "Reader iOS"
}
```

在 `200` 响应中保存下列字段。按站点、账号、设备隔离本地数据，凭据保存在系统安全存储中。

| 字段 | 用途 |
| --- | --- |
| `user_id`、`device.device_id` | 标识账号与设备。创建播放会话时把后者传给顶层 `device_id` |
| `access_token`、`access_expires_at` | 业务请求使用的短期凭据及到期时间 |
| `refresh_token`、`refresh_expires_at` | 一次性刷新凭据及本次登录的最终到期时间 |

1. 在访问凭据临近到期时，向 `POST /api/v1/auth/refresh` 提交 `{"refresh_token":"当前刷新令牌"}`。**移除 Authorization 头和网页刷新 Cookie**。同源会话刷新则单独使用刷新 Cookie、同源 `Origin` 和空请求体。
2. 同一登录只允许一个刷新请求在途。成功后原子替换两枚令牌和过期时间，再唤醒等待的请求。旧访问和刷新凭据均失效。收到 `401` 时最多刷新一次，刷新失败则重新登录。结果不明的写入先查回执。
3. 退出前先保存待同步事件、关闭播放会话。用当前访问 Bearer 调用 `POST /api/v1/auth/logout`，空请求体，成功为 `204`。清除本机凭据，保留未确认事件与设备号。

若登录返回 `403 GEETEST_REQUIRED`，重新读站点规则，取 `geetest.scenes.login`。智能验证使用场景的 `captcha_id`，滑动或无感验证先向 `POST /api/v1/geetest/challenge` 提交 `{"scene":"login"}`。验证完成后在登录 JSON 增加 `geetest`，包含 `lot_number`、`captcha_output`、`pass_token` 和字符串 `gen_time`。每次使用新结果。详见[注册与验证规则](../../api/README.md#极验行为验-40)。

### 用 curl 取得临时访问令牌

如果要单独调试某个接口或[书目插件](plugins.md)，在 Bash 里用 curl 和 jq 运行下列命令。替换站点与用户名。第一次运行会登记设备，后续在同一终端复用 `DEVICE_ID`。切换站点或账号前先退出并清空设备号。

```bash
ORIGIN=https://books.example.org
READER=reader

audnext_sign_in() {
  local password response
  unset ACCESS_TOKEN
  read -r -s -p '密码 ' password || return 1
  printf '\n'
  response=$(printf '%s' "$password" |
    jq -Rs --arg user "$READER" --arg device "${DEVICE_ID:-}" '
      {username:$user, password:., transport:"bearer", device_name:"App 联调"}
      + (if $device == "" then {} else {device_id:$device} end)' |
    curl --fail --silent --show-error -H 'Content-Type: application/json' \
      --data-binary @- "$ORIGIN/api/v1/auth/login") || return 1
  DEVICE_ID=$(jq -er '.device.device_id' <<< "$response") || return 1
  ACCESS_TOKEN=$(jq -er '.access_token' <<< "$response")
}

audnext_sign_in &&
  printf 'Authorization: Bearer %s\n' "$ACCESS_TOKEN" |
  curl --fail --silent --show-error --header @- \
    "$ORIGIN/api/v1/items?cards=true&limit=5" | jq '.items[] | {item_id,title}'
```

令牌只保留在当前终端。结束联调后调用退出接口。

```bash
printf 'Authorization: Bearer %s\n' "$ACCESS_TOKEN" |
  curl --fail --silent --show-error --header @- --request POST "$ORIGIN/api/v1/auth/logout"
unset ACCESS_TOKEN
```

## 邀请码与续期码

邀请码用于注册，续期码只延长已有读者的会员期限。保留续期码的 `R-` 前缀。码、密码、完整邀请链接和预览凭据不得写入日志或查询字符串。

### 读者兑换

1. 登录后向 `POST /api/v1/me/renewal-code/preview` 提交 `{"code":"R-XXXX-XXXX-XXXX"}`。核对返回的原到期时间 `previous_expiry`、天数 `days` 和预计新期限 `membership_expires_at`。后两者为 `null` 代表转为长期会员。此步不扣次数或积分。
2. 用户明确确认后，在 `valid_until` 之前向 `POST /api/v1/me/renewal-code/confirm` 只提交 `{"preview_id":"预览返回的 UUID"}`。保留同一预览编号重试，成功重放返回原回执。实际到期时间以回执为准。已到期账号从确认时起算。
3. 到期后 7 天内，可改用 `POST /api/v1/auth/renewal-code/preview` 和 `POST /api/v1/auth/renewal-code/confirm`。两次请求都需发送精确同源的 `Origin`，分别在 JSON 内补充 `username`、`password` 和本次登录场景所需的 `geetest`。完成后重新登录。此入口不签发会话，也不会绕过绑定、社群或停用规则。

每个账号同时只有一份网页预览，最长有效 5 分钟。收到 `409 RENEWAL_PREVIEW_CHANGED` 时重新预览并让用户再次确认。收到 `409 RENEWAL_USER_LIMIT` 或 `409 MEMBERSHIP_PERMANENT` 时结束操作。`422 RENEWAL_CODE_INVALID` 表示此码不可用或不适用于当前账号。网页与私聊共用总次数及每人上限。

### 管理端发放与查询

- 仅站点管理员可用。向 `POST /api/v1/admin/codes` 发送非零 UUID 的 `Idempotency-Key` 与批次参数。例如 `{"kind":"renewal","quantity":1,"membership_days":30,"max_uses":50,"per_user_limit":1}` 表示每人一次、共 50 次的 30 天续期码。指定 `kind=invite` 时可同时传入 `group_id` 和 `group_revision`。指定注册用户名的邀请必须是单个单次码，注册时用户名不匹配返回 `INVITE_DESIGNATED`。
- 首次响应含批次编号、已生成数量和总量。若未完成，由签发人向 `POST /api/v1/admin/codes/batches/{batch_id}/generate` 提交 `offset=generated`。每次最多生成 200 个。只在返回的进度达到总量时结束。
- `POST /api/v1/admin/codes/list` 按 `kind` 和从 1 开始的 `page` 查询，每页 20 条。可传 `q`、`batch_id`、`status` 或 `batches=true`。批次视图的数量覆盖整个命中批次。单码列表仅返回可重显码的尾号。用 `GET /api/v1/admin/codes/{code_id}/redemptions` 传 `kind` 和 `page` 查近 180 天的使用记录。
- `POST /api/v1/admin/codes/reveal` 提交 `kind` 以及 `ids` 或 `batch_id` 之一，按需读取可用码。整批读取时把 `next_after` 作为下一页的 `after`，直到返回 `null`。只保留摘要的历史码仍可兑换，不能重新显示。
- `POST /api/v1/admin/codes/change` 提交相同的选择范围以及 `action`，支持 `disable`、`enable`、`revoke`、`delete`。先显示预览数量，再按原条件带回 `snapshot` 确认。若记录变化则刷新重选。删除仅适用于没有使用过的码。若 `more=true`，继续分次预览和确认。

## 站内消息和反馈通知

当 `GET /api/v1/site` 返回 `site_messages=true`，可在以下操作中传 `include_messages=true`。旧站点省略这个参数。新站点默认仍只返回反馈通知，旧版客户端进行批量操作时不会影响管理员消息。

- `GET /api/v1/me/notifications/summary` 读取未读总数和最多五条摘要。`GET /api/v1/me/notifications?recent=true` 按创建时间和编号倒序分页，可加 `unread=true`。用上一页最后的 `notification_id` 作为 `after`，翻页时保留其余参数。
- `kind=message` 的条目显示 `title`，用 `GET /api/v1/me/messages/{message_id}` 读取正文，`message_id` 取该条目的 `notification_id`。其他条目沿用 `GET /api/v1/me/feedback/{feedback_id}`。成功打开详情后再调用 `PUT /api/v1/me/notifications/{notification_id}/read`。已撤回、已删除或无权查看时返回 404，请刷新列表。
- `PUT /api/v1/me/notifications/{notification_id}/read-through` 的查询参数控制标记范围。以已展示的最新消息为界，之后到达的仍未读。批量清理时，在 `POST /api/v1/me/notifications/cleanup` 预览和确认的 JSON 中传入相同的 `include_messages` 与 `unread`。

管理员先向 `POST /api/v1/admin/messages/preview` 提交 `title`、`body`、`audience` 和 `target_ids`。标题最多 100 字，正文最多 4,000 字，均按纯文本展示。全站选 `all`，编号数组留空。角色组选 `groups`，指定用户选 `users`，编号数量受管理员批量限额约束。

全站消息可在草稿中传 `include_future_users=true`，默认关闭。角色组和指定用户消息传 true 会返回 422。启用后，新账号注册成功时会自动收到未读消息。网页和支持站内消息的客户端共用收件箱接口。

预览返回 `recipient_count` 和 `snapshot`。核对后将原草稿作为 `draft`，与 `snapshot` 一起发给 `POST /api/v1/admin/messages`，请求头 `Idempotency-Key` 使用新的 UUID。网络重试复用原键和原请求体。范围或内容变化返回 409，重新预览后再确认。使用 `GET /api/v1/admin/messages` 查看发送记录，使用 `DELETE /api/v1/admin/messages/{message_id}` 撤回。

预览和发送收据的 `recipient_count` 只计算当次发送人数。发送记录中的 `recipient_count` 统计累计收件人数，`new_user_count` 单独列出注册时收到的人数。管理员可向 `PUT /api/v1/admin/messages/{message_id}/future-users` 提交 `enabled` 和 `revision`，后者取自发送记录的 `future_users_revision`。仅未撤回的全站消息可调整。开启时不补发给现有账号，关闭时保留之前投递的消息。收到 409 时重新获取发送记录。

管理员使用 `DELETE /api/v1/admin/messages/{message_id}/history` 删除已撤回的发送记录。消息仍有效时返回 `409 MESSAGE_NOT_RECALLED`。用户明确确认「撤回并删除」后，传入 `recall=true` 可在同一事务中完成两项操作。成功和重复删除均返回 204。已删除的消息无法重新投递，原发送键重试会返回 409。

## 用少量请求搭建首页

| 页面 | 调用与取值 |
| --- | --- |
| 书库切换 | `GET /api/v1/libraries?limit=20`，保存 `items[].library_id`。书库状态和单本书的可用状态分别判断 |
| 首页 | `GET /api/v1/me/library-home?recent_limit=10` 一次取得 `counts`、`recently_added` 和 `continue_series`。可带 `library_id` |
| 续听 | `GET /api/v1/me/continue?preview=true&limit=20` 获取预览及分页。读一本书的已确认位置用 `GET /api/v1/items/{item_id}/progress` |
| 搜索与书墙 | `GET /api/v1/items?cards=true&has_audio=true&availability=available&limit=20`。用 `card` 中的作者、演播者、收藏与进度渲染列表，避免逐本请求详情 |
| 书目与封面 | `GET /api/v1/items/{item_id}` 读取 `permissions`、`availability` 与 `timeline`。有封面时可在 `cover.url` 后加 `/120`、`/240`、`/360` 或 `/480`。按尺寸分别缓存 ETag，复查时发 `If-None-Match` |
| 账号限额 | `GET /api/v1/me` 返回生效的 `limits`。构建同步队列时读取 `limits.sync_batch` |

书目查询可加 `library_id`、`q` 和 `sort=relevance`，用 URL 编码传中文。省略 `sort` 时按标题排序、按字面子串匹配。需要按卷序查书时同时传 `sort=volume` 和 `series_id`。

当 `GET /api/v1/site` 返回 `recent_item_sort: true` 时，`GET /api/v1/items?sort=recent&cards=true` 按最近入库分页，可叠加 `library_id`、`q` 和 `listening`。与首页一样，按最早保留的媒体版本创建时间从新到旧排列，同一时间按书目 ID 升序，无媒体版本的书目排在最后。旧站点未声明该能力时请沿用原排序。

书库和书目页的 `limit` 为 1–100，默认 50。将 `next_cursor` 原样交给 URL 编码器作为下次的 `cursor`，值为 `null` 时停止。换账号、筛选或排序时清空游标。某些个人和管理接口使用 `after`，请按[接口速查](reference.md)分别处理。

## 专辑与音频收藏

用 `GET /api/v1/me/shelf` 读取收藏的专辑，用 `PUT /api/v1/me/shelf/{item_id}` 收藏、`DELETE /api/v1/me/shelf/{item_id}` 取消。详情的 `favorite` 和列表的 `card.favorite` 始终表示整张专辑。重复收藏保留原时间。

站点的 `GET /api/v1/site` 返回 `track_favorites: true` 时，播放器可收藏正在播放的单条音频。旧站点缺少此字段时隐藏播放器的音频收藏入口。

| 操作 | 请求与约定 |
| --- | --- |
| 点亮播放器爱心 | `GET /api/v1/me/track-favorites/{item_id}` 返回 `media_version_id` 和 `track_ids`。核对媒体版本后，用当前位置的 `track_id` 匹配。音频边界沿用播放时间轴，内嵌章节可以跨越多条音轨。 |
| 收藏与取消 | `PUT /api/v1/me/track-favorites/{item_id}/{track_id}` 和 `DELETE /api/v1/me/track-favorites/{item_id}/{track_id}` 无需请求体或幂等键。成功返回 204。Cookie 写入须带同源 Origin。重复收藏不改变时间，取消只影响这条音频。 |
| 按专辑 | `GET /api/v1/me/track-favorites/albums` 按最近收藏时间分页。每组返回 `item`、`track_count` 和 `last_added_at`。收藏了单条音频就可以成组，无需先收藏整张专辑。 |
| 专辑内的音频 | `GET /api/v1/me/track-favorites?item_id=…` 按音轨序号排列。切换专辑或视图时清除上个列表的游标。 |
| 全部音频与播放 | `GET /api/v1/me/track-favorites?limit=24&include_total=true` 按收藏时间倒序返回 `item`、`track`、`media_version_id`、`playable` 和 `added_at`。跳过 `playable=false` 的条目。播放前重新读取专辑详情，核对权限、版本和音轨编号，从该轨的 `offset_ms` 播放。 |

专辑追加新集时，同一序号的文件和音频流未变，服务端会返回新版本的音轨和起点。列表中 `media_version_id` 与 `item.media_version_id` 不同的音频可移除，不能沿用旧位置播放。对旧版音轨发起收藏会返回 `409 MEDIA_VERSION_CHANGED`。已隐藏或失去读权的专辑不会出现在列表中，仍可取消自己的收藏。

## 书单选集

`GET /api/v1/site` 返回 `collection_tracks: true` 时，用 `GET /api/v1/me/collections?named_only=true&include_tracks=true&preview=true` 读取书单和播放状态。`named_only` 排除旧队列，`include_tracks` 让含单集的书单也可见。旧站点缺少能力字段时只用 `item_ids` 和 `base_item_ids` 编辑整本书单，并过滤名称为空或 ID 为全零 UUID 的记录。

只要数量时用 `summary=true`。此时 `items` 为空，`item_count` 是整本与单集的可见总数，`track_count` 是其中的单集数。传 `contains_item` 查询整本是否已加入，同时传 `contains_track` 和 `include_tracks=true` 可查询指定音轨。两种查询都读响应中的 `contains_item`。

### 追加和编辑

用 `PUT /api/v1/me/collections/{collection_id}` 保存，带新的 `Idempotency-Key`。创建时用非零 UUID，`expected_revision` 为 0。以下示例向修订号为 3 的书单追加一本书和另一张专辑中的一集。请替换为当前账号可读的书目和音轨 ID。

```json
{
  "name": "通勤",
  "expected_revision": 3,
  "base_entries": [],
  "entries": [
    {"item_id": "10000000-0000-4000-8000-000000000001"},
    {"item_id": "10000000-0000-4000-8000-000000000002", "track_id": "10000000-0000-4000-8000-000000000003"}
  ]
}
```

- **追加**时传 `base_entries: []` 和新增条目。整本与单集各占一项。同专辑的单集归到首次出现的位置，按集序排列。
- **移除或重排**时把涉及的原条目放入 `base_entries`，把修改后的条目放入 `entries`。移除一项时后者为空数组。已有单集在两个数组中都用 `source_track_id` 的值填入 `track_id`。省略 `base_entries` 会替换全部可见条目，不可见条目始终保留。
- **处理冲突**时，收到 `409 REVISION_MISMATCH` 应重新读取书单，核对变更后再提交。新增单集遇到 `409 MEDIA_VERSION_CHANGED` 时，重新读取专辑并选择当前版本的音轨。
- **删除整份书单**用 `DELETE /api/v1/me/collections/{collection_id}?expected_revision=…&include_tracks=true`。省略 `include_tracks` 时，含单集的书单会保留，即使请求返回 204。

### 播放选集

播放使用当前的 `track.track_id` 和 `media_version_id`。若 `track_current=false` 或 `preview.playable=false`，跳过该项，仍允许移除。播放前对照专辑详情核对音轨序号、起点和时长。进度、书签和播放边界均使用[原专辑的整书毫秒坐标](playback.md#选音轨跨轨与跳转)。

## 从网页打开 App

存在 `media_notice.open_url` 时，网页会用当前书目的 `item_id` 替换 HTTPS 链接中的 `{item_id}`。App 只接收已关联域名的链接，核对当前站点和账号，登录后重新请求书目详情。打开链接不授予权限。不要在链接或二维码中加入密码、令牌或证书。

下一步可用书目详情中的 ID [验证音频和进度同步](playback.md)。遇到错误时，按[错误码与重试规则](reference.md#错误码与重试规则)排查。
