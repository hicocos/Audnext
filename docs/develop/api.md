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

将**站点源地址**与**App 源地址**分开配置，只包含 HTTPS 协议、主机和端口。表中路径均从根路径开始。实际 App 端口由管理员提供，不能从站点端口推算。

| 请求 | 入口与凭据 |
| --- | --- |
| 站点规则、登录、刷新 | 站点 `/api/v1`，按下文传请求体，不加访问令牌 |
| 书库、搜索、封面、个人进度与同步 | 站点 `/api/v1`，请求头 `Authorization: Bearer <access_token>` |
| App 书目详情、播放会话、音轨、HLS 清单与分段 | 使用独立 App 入口，如 `https://books.example.org:8444`。同时提供设备证书（mTLS）和原生 Bearer |
| 下载清单及文件 | 需要书库读权和下载组资格。按站点媒体策略选允许的入口，清单与文件使用同一身份 |
| 同源网页 | 站点 `/api/v1`，以 `transport: "web"` 登录，浏览器管理 Cookie，写请求带精确同源的 `Origin` |
| [书目插件](plugins.md)与 [ABS](audiobookshelf.md) | `/extensions` 只用原生访问 Bearer，`/abs` 只用兼容入口签发的凭据 |

**判断能否播放时，请从实际播放入口读取书目详情。** 同一设备用 Bearer 在普通站点读到的 `permissions.play` 会是 `false`。只接入目录浏览时可以在普通站点读详情，无需设备证书。

## 登录、刷新与退出

先读 `GET /api/v1/site`。如果 `setup_required` 为 true，先在网页创建管理员，客户端无需代为初始化。登录前关注 `maintenance`、`registration`、`registration_email_required` 和可选的 `geetest`。`web_playback`、可选的 `web_download` 与 `media_notice` 描述网页策略，App 不用它们判断自身权限。

若站点返回 `telegram_bot`，表示已开启强制绑定。未绑定读者登录时收到 `403 TELEGRAM_BINDING_REQUIRED`，可在网页完成首次绑定，或在私聊获取 12 位绑定码，连同原登录请求提交 `"telegram":{"code":"绑定码"}`。绑定后再次登录时省略这个字段。发送注册邮件和创建账号时，使用相同的 `telegram` 对象。密码、绑定码和票据不得写入日志或普通本地存储。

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

1. 在访问凭据临近到期时，向 `POST /api/v1/auth/refresh` 提交 `{"refresh_token":"当前刷新令牌"}`。**移除 Authorization 头和网页刷新 Cookie**。Web 刷新单独使用 Cookie、同源 Origin 和空请求体。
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

书库和书目页的 `limit` 为 1–100，默认 50。将 `next_cursor` 原样交给 URL 编码器作为下次的 `cursor`，值为 `null` 时停止。换账号、筛选或排序时清空游标。某些个人和管理接口使用 `after`，请按[接口速查](reference.md)分别处理。

## 从网页打开 App

存在 `media_notice.open_url` 时，网页会用当前书目的 `item_id` 替换 HTTPS 链接中的 `{item_id}`。App 只接收已关联域名的链接，核对当前站点和账号，登录后重新请求书目详情。打开链接不授予权限。不要在链接或二维码中加入密码、令牌或证书。

下一步可用刚才的两个 ID [验证音频和进度同步](playback.md)。遇到错误时，按[错误码与重试规则](reference.md#错误码与重试规则)排查。
