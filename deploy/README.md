# 构建与单机部署

使用 Docker 的安装步骤见 [Docker Compose 部署指南](docker/README.md)。以下步骤适用于直接在 Linux 主机上运行各项服务。

同一台 Linux 主机运行 Nginx、PostgreSQL、API 和 worker。外部客户端只连接 Nginx 的 HTTPS 监听地址。API 和 worker 的探针绑定回环地址。基础设施接口见下表，完整契约保存在 [OpenAPI](../api/openapi.json)。

| 功能 | 入口 |
| --- | --- |
| 登录、轮换、退出 | `POST /api/v1/auth/login`、`POST /api/v1/auth/refresh`、`POST /api/v1/auth/logout` |
| 设备 | `GET /api/v1/devices`、`POST /api/v1/devices/{device_id}/revoke`、`DELETE /api/v1/devices/{device_id}` |
| 分组与日志 | `/api/v1/admin/groups`、`/api/v1/admin/events`、`/api/v1/admin/events/policy` |
| 授权书库 | `GET /api/v1/libraries`、`GET /api/v1/libraries/{library_id}` |
| 运维 | `GET /api/v1/ops/maintenance`、`GET /metrics` |
| API 与 worker 的进程探针 | `GET /healthz`、`GET /readyz`。Nginx 转发 API 探针给本机，worker 探针从本机独立访问。 |

## 构建环境

部署目标为 Debian 13（amd64）、PostgreSQL 17 和 Nginx。从源码部署时，使用 Rust 1.96.0 和 Node.js 24.23.0，在仓库根目录运行 `cargo build --release --locked --workspace` 及 `bash web/build.sh "$PWD/web/dist"`。服务端依赖固定在 [Cargo.lock](../Cargo.lock)，版本、来源及许可见[依赖表](dependencies.tsv)。构建后用同一提交的 API、worker、Web 静态文件和数据库迁移部署。

在仓库根目录执行 `export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"`，让下列命令使用同一编译产物目录。

## 升级到 0075

当前 `main` 分支的数据库版本为 `0075`。`v0.2.3` 使用 [0071](#升级到-0071)。从该正式版升级时，迁移命令会依次应用 [0072](#升级到-0072)、[0073](#升级到-0073)、[0074](#升级到-0074) 和 0075。已应用的版本会核对校验值并跳过。

1. 停止写入，备份数据库、配置、密钥、媒体和原始书库。保留原 `AB_INVITE_KEY_FILE`，所有 API 实例应使用同一份密钥。启用持久密钥后，新的 Audiobookshelf 访问令牌也用它派生的密钥签名。
2. 停止旧 API 和 worker，执行一次[迁移与授权](#postgresql-初始化授权和升级)。同步更新 API、worker 和网页，重新渲染并检查 Nginx 配置。[Compose 部署](docker/README.md#日常维护)启动时自动执行迁移和授权。
3. 确认两个服务的 `/readyz` 均成功，检查[站内消息](../docs/accounts.md#站内消息)和 [Telegram 通知偏好](../docs/telegram.md#提醒公告与投递)。启用 Audiobookshelf 时，验证直放与 HLS，尤其注意[保留兼容入口前缀](../docs/develop/audiobookshelf.md#播放与上报进度)。

`0075_telegram_reader_notifications` 为新绑定的普通读者默认开启站点公告和单次到期提醒。升级时只调整近 180 天内绑定、仍启用的普通读者，逐项保留有设置记录的选择。更早的绑定、管理员和已停用账号沿用原值。退订选择保留到读者重新开启或删除账号。升级不会主动发送公告，也不会开启多次提醒、匿名积分榜或积分自动续期。

同版本的 Telegram 线路名称功能沿用现有菜单字段，无需迁移数据库。先更新所有 API 实例，再在新版网页里填写线路名称。保存名称或分组空行后，菜单会带有 `url_prefixes`，旧版服务无法读取该字段。如需回退到只支持网址的版本，先备份菜单，在新版后台将线路改为每行一个网址、去掉名称和空行并保存，确认设置生效后再回退服务。

## 升级到 0074

`0074_site_messages_for_new_users` 为全站消息增加新用户接收开关。已有记录默认关闭。投递与账号创建在同一事务中完成，撤回后停止投递。详见[站内消息](../docs/accounts.md#站内消息)。

## 升级到 0073

`0073_remove_site_message_history` 保留已有发送记录。管理员确认删除后，消息标题、正文和所选对象会被清除，原编号仍可用作翻页位置，原发送键继续防止重复投递。详见[站内消息](../docs/accounts.md#站内消息)。

## 升级到 0072

`0072_site_messages` 添加管理员消息、收件记录和统一收件箱视图，保留已有反馈与已读状态。更新后检查服务就绪状态和 `GET /api/v1/site` 的 `site_messages` 字段。可以用「指定用户」只选择自己的账号验证消息的接收、已读和撤回。详见[站内消息](../docs/accounts.md#站内消息)。

## 升级到 0071

从 `v0.2.2` 升级到 `v0.2.3` 时，数据库从 `0069` 升至 `0071`。请先阅读 [0070 的备份和升级步骤](#升级到-0070)，再依次应用两次迁移。

`0071_membership_codes` 将 Telegram 续期码纳入[邀请码与续期码](../docs/accounts.md#邀请码与续期码)管理。保留已有邀请码及续期码的摘要、期限和使用状态。原 Telegram 续期码仍限一次，已发出的原码可继续兑换。能够与原延期记录关联的历史兑换会显示在使用记录中。升级不改变注册、积分、绑定和私聊开关。

Compose 启动时执行迁移和授权。原生部署请在停止旧 API 和 worker 后完成[迁移与授权](#postgresql-初始化授权和升级)，保留原 `AB_INVITE_KEY_FILE`，一起更新 API、worker、网页与 Nginx。密码验证的续期码入口使用登录限流。检查两个服务的就绪探针和管理后台的两类码。旧服务依赖已更名的表，不能与新结构混用。从更早版本升级时，同时查看下方各节。

## 升级到 0070

从 0069 升级时，先暂停写入并备份数据库、令牌加密密钥、站点配置、媒体及旧发布。执行[迁移与授权](#postgresql-初始化授权和升级)，重新渲染 Nginx 配置，一起更新 API、worker 与网页，再确认两个就绪探针正常。若需回退，请一起恢复数据库、配套密钥和旧服务。

`0070_telegram_portal` 将机器人运行状态与强制登录策略分开。旧实例沿用原有开关、令牌、绑定、菜单、社群规则及单次提醒。升级不会自行开启强制绑定、自动扣分、公告、管理员私聊或多次提醒。Telegram 管理接口沿用站点请求体上限（默认 256 KiB），代理读取超时至少 18 秒。使用外部反向代理时也请同步上限。

升级后在「站点管理 → Telegram 机器人」检查凭据与菜单。请先用测试账号验收自愿绑定和求书工单，再按需开放[其他服务](../docs/telegram.md)。请勿同时运行另一个轮询同一令牌的 Bot。

## 升级到 0069

[数据库迁移](../migrations/schema.sql)集中在一个文件内，按 `-- migration: 版本号_名称` 查找各段。空库从 0049 快照初始化，再顺序应用后续迁移。已有实例会校验历史记录并补齐到所安装版本，无需重建数据库或手动修改 `_sqlx_migrations`。

暂停写入并排空全部 API 与 worker，备份数据库、服务配置和密钥、媒体卷、原始目录以及完整的旧发布。使用新发布执行[迁移与授权命令](#postgresql-初始化授权和升级)，重新生成 Nginx 配置并一起更新 Web、API 和 worker。先核对两个就绪探针，再开放写入。回退时需恢复配套的数据库、密钥和旧发布。

### 从 v0.2.1 升级

`v0.2.1` 的数据库版本为 `0064`。升级到 `v0.2.2` 会依次执行以下迁移。

| 版本 | 对已有数据的影响 |
| --- | --- |
| `0065` | 新播放会话可记录设备支持的媒体格式，已有会话和进度保留。下次扫描会重新探测此前未通过直放检查的部分 MP4/AAC 文件。 |
| `0066` | 按账号和专辑保存跳过片头、片尾的秒数。两项默认关闭，单独管理修订号。 |
| `0067` | 单独保存音频收藏，已有专辑收藏和收藏时间保持不变。 |
| `0068` | 将非空旧播放队列按原序复制到「待听」书单。若已有「待听」且内容、顺序相同，沿用该书单。若同名但内容或顺序不同，依次尝试「待听 (2)」「待听 (3)」等名称。旧客户端仍可读写原队列，后续改动彼此独立。 |
| `0069` | 书单可同时容纳整本和单集。原书单的顺序和修订号保留。含单集的书单只对支持选集的原生客户端和网页可见，旧客户端及 Audiobookshelf 不会改写这些书单。 |

升级后重跑 `deploy/grants.sql`，按[后端验证指南](../docs/backend.md#本地检查)核对迁移记录和读者数据。Compose 的 `migrate` 服务已包含授权步骤。

### 更早版本的迁移

- `0037` 提供用户组、目录绑定和日志保留策略。
- `0038` 与 `0039` 保留旧邀请和既有账号，新增邀请批次、头像和可选的注册邮箱验证。原站已有仅大小写不同的用户名时，保留这两个账号的原拼写登录。新注册的用户名忽略大小写后必须唯一。
- `0040` 新建内置默认角色组。存在同名组时将为内置组添加后缀。原开放注册的默认书库会转为该组的浏览及收听授权，原有账号不自动入组。新建书库时默认授权内置组，可取消勾选。
- `0041` 把原站点的八项限额复制到每个组，后续独立编辑。没有角色组的账号使用内置组限额，原有个人权限不变。
- `0042` 增加按权限手动清理记录的支持。迁移不删除现有记录。重跑授权脚本后再启动新 API 和 worker。
- `0043` 增加元数据来源顺序和副标题设置。已有卷序保留为手工值。
- `0044` 将副标题拆分改为全站设置。所有已有书库都开启时继承开启，其余情况默认关闭。旧值保留在 `libraries.parse_subtitle` 供核对。站点管理员可在「站点规则与配额 → 扫描设置」修改。各书库独立管理元数据来源顺序。升级前请检查直接含有音频的父目录和原先独立入库的 CD 分盘，执行迁移和授权后重扫书库，详见[识别规则与升级说明](../docs/audiobook-scanning.md)。
- `0045` 增加积分任务、续期优惠和每日领取约束。保持原开关、费率、余额和期限，新增奖励和优惠默认均为 0。迁移会为播放记录增加索引，大型站点应预留时间与空间。重新运行授权脚本后再启动新版服务。
- `0046` 增加极验配置与一次性验证记录，默认关闭。重新执行授权脚本，并更新 API、worker、网页及 Nginx 模板。已有站点信息和账号保持不变。
- `0047` 增加[用户邮箱限制](../docs/accounts.md#邮件)，默认关闭。迁移后重跑授权脚本，更新 API、worker 和网页。已绑定的邮箱和通知偏好保持不变。
- `0048` 删除精选专题关联表及其索引。升级前请备份专题数据。书目、音频、收听记录和历史审计均保留。
- `0049` 更新版本可用性视图，为未安装的媒体副本和按入库时间查找版本建立索引。建索引时会读取现有表，升级前给数据库和 WAL 预留空间。这个版本保留已有的书目、音轨和播放回执。
- `0050` 增加版本到原音频的绑定、可用性视图和 64 位目录计数。停止旧 API 和 worker 后迁移、重跑授权，再启动新服务。确认 API 和 worker 均可读取书库，执行一次扫描以建立绑定。旧对象保留供历史版本使用。
- `0051` 移除书单和收听队列每单 100 本的数据库约束，保留已有成员、次序及修订号。网页、API 和 worker 需要一并更新。旧版接口仍会拒绝超过 100 本的编辑，回退前应核对新建的长书单及备份。
- `0052` 新增作者与演播者头像表，仅 API 读写。重跑授权脚本并更新网页、API、worker 和 Nginx。公网入口的图片来源策略需要允许 HTTPS 外链，反向代理要保留 `If-Match` 并避免缓存头像接口或暂存上传正文。现有书目默认继续使用原有图标，无需重扫。
- `0053` 在内置插件列表登记[人物头像搜索](../docs/plugins/avatar-search.md)，默认停用。按同一版本更新 Web、API、worker 和 Nginx。仅启用并主动查图时需要 API 出站 HTTPS，浏览器需能加载候选缩略图。查图接口的反向代理读取超时建议至少 18 秒。
- `0054` 为媒体策略插件增加设置列、启用限制和会话来源字段。更新数据库和授权后使用配套的 API 与 Web。
- `0055` 创建旧版 Telegram 配置。升级时仍需按顺序应用本迁移。
- `0056` 将 [Telegram 注册与绑定](../docs/telegram.md) 移到站点管理，移除旧插件入口。保留原有加密令牌，默认关闭，不自动绑定或冻结已有账号。执行迁移与 `deploy/grants.sql` 并更新 API、worker、网页和 Nginx。启用后 API 需要出站访问 `api.telegram.org:443`，配置与测试连接的代理读取超时建议至少 18 秒。无需暴露入站 Webhook。
- `0057` 增加 [Telegram 自助菜单和提醒](../docs/telegram.md)。保留 0056 的开关、令牌和绑定，该版本的提醒默认无人订阅。[0075](#升级到-0075) 调整了默认通知偏好。迁移后执行 `deploy/grants.sql`，同时更新 API、worker、网页和 Nginx。自 0070 起，Telegram 管理接口沿用站点请求体上限（默认 256 KiB）。反向代理和 `AB_HTTP_BODY_BYTES` 应保持一致。
- `0058` 增加[自动扫描策略和目录变动记录](../docs/audiobook-scanning.md#自动扫描与批量上传)。迁移后重跑 `deploy/grants.sql`，更新 worker、API 和 Web。升级不清空队列。旧版自动扫描的覆盖中断记录须等同一目录核对成功后才收起。
- `0059` 增加 [Telegram 频道与群组验证](../docs/telegram.md#频道与群组)。迁移后重跑 `deploy/grants.sql`，同步更新 API、worker、网页和 Nginx。保留现有令牌、绑定及总开关，加入限制和自动删除默认关闭。启用前将机器人设为目标管理员，检查权限并明确确认处置规则。
- `0060` 扩展 [Audiobookshelf 兼容接口](../docs/plugins/audiobookshelf.md)，为已有书签保留创建时间，为个人书单增加所属书库、说明和时间，允许记录兼容客户端下载名额。重新执行授权并同步升级 API、worker 和 Nginx。若启用了媒体策略，原有策略不会自动增加兼容下载权限。
- `0061` 为兼容读者增加离线播放历史、隐藏系列和完播时间。旧完播记录仅在已有进度时间时回填。一个 ZIP 请求可以同时占用多本书的下载名额。停服备份并验证可恢复后执行迁移及授权，同步更新 API、worker 和 Nginx。HLS 由现有转码 worker 生成，保持 API 与 worker 的 FFmpeg 版本一致。原文件、音轨和章节标识保持不变。
- `0062` 增加 ABS 安装标识和短时重试标识的摘要，同一账号下的有效安装标识唯一。
- `0063` 将每个账号的无标识 ABS 设备合并为一个共享名额。既有登录和未关闭的播放保留原有访问范围。新登录单独续期和退出，下载续传绑定本次登录。原地址不变。停写后执行迁移并重跑授权，更新 API、worker 和 Nginx 模板。
- `0064` 新增首次网页初始化管理员的数据库函数。停写后执行迁移和 `deploy/grants.sql`，一起更新 Web、API、worker 和入口配置。升级保留账号和书库。Compose 默认启用网页向导，原生部署沿用命令行创建管理员，可将 API 的 `AB_WEB_SETUP` 设为 `1` 启用网页向导。

新版 worker 可以执行升级前排队的 HLS 任务。新窗口只记录目标音轨和版本签名，缓存键随之变化，首次访问可能需要重新生成。新版 API 能读旧的完整播放回执，新回执使用媒体版本引用。请一起更新 API 和 worker，回退请使用升级前的配套备份。迁移核对方法见[后端验证指南](../docs/backend.md#本地检查)。

可选的 `AB_SCAN_BASE_DIR` 用于管理员目录选择器。应只指向受控的原始有声书挂载，不要放置密钥、数据库、备份或转码缓存。未配置时已登记的根仍能扫描。登录后可按[账号说明](../docs/accounts.md)使用用户组、邀请与日常日志保留策略。

## PostgreSQL 初始化、授权和升级

使用启用 ICU 的 PostgreSQL 17 和 UTF-8 专用数据库。通过 `pg_hba.conf` 对 API、worker 与迁移角色启用 SCRAM 或等效强认证。单机部署使用 TCP 回环，跨机器部署应在三个 DSN 中配置 `sslmode=verify-full` 及可信根证书。保留 `fsync = on`、`synchronous_commit = on` 和 `full_page_writes = on`。示例用 `max_connections = 30`、`superuser_reserved_connections = 3`、`reserved_connections = 0`。SQLx 连接固定 `synchronous_commit=on`、UTC 时区，并校验 PostgreSQL 主版本及预算。每个实例的应用上限和角色的总连接上限都应按实际实例数填写。

以数据库管理员进入交互式 `psql`，创建三个不同的登录角色和专用库。交互式 `\password` 将密码安全地读入，不带到命令行。

```sql
CREATE ROLE ab_owner LOGIN CONNECTION LIMIT 4;
CREATE ROLE ab_api LOGIN CONNECTION LIMIT 8;
CREATE ROLE ab_worker LOGIN CONNECTION LIMIT 2;
\password ab_owner
\password ab_api
\password ab_worker
CREATE DATABASE audiobook OWNER ab_owner ENCODING 'UTF8';
REVOKE ALL ON DATABASE audiobook FROM PUBLIC;
GRANT CONNECT ON DATABASE audiobook TO ab_api, ab_worker;
\connect audiobook
REVOKE CREATE ON SCHEMA public FROM PUBLIC;
```

用部署的密码或等效认证填充只读 DSN 秘密文件。每个文件最多 128 KiB，可通过挂载的符号链接指向普通文件。所有 DSN 指向同一数据库，API 只持有 API DSN，worker 只持有 worker DSN，迁移凭据只供维护命令使用。样例和资源限额见 [service.env.example](service.env.example)。部署进程需按实际实例数更新 PostgreSQL 的角色连接限制和样例中的实例预算。API 和 worker 连接池在会话内关闭 PostgreSQL JIT，以减少短查询的编译时间。数据库全局设置保持不变。迁移命令使用专用直连，不进入 API/worker 业务池。

```bash
export AB_MIGRATE_DATABASE_URL_FILE=/run/audiobook-secrets/migration-dsn
"$CARGO_TARGET_DIR/release/audiobook-api" migrate

# 通过 PostgreSQL 密码提示或受限 PGPASSFILE 提供迁移角色密码。
psql -h 127.0.0.1 -U ab_owner -d audiobook -v ON_ERROR_STOP=1 \
  -v api_role=ab_api -v worker_role=ab_worker -f deploy/grants.sql
```

空库安装和已有版本升级都使用上述入口。初始化和升级共用 SQLx 的 PostgreSQL 迁移锁，迁移和授权脚本可分别重跑。

- **首次安装**请提供空的专用数据库。程序在一个事务内建立 0049 的基线结构、写入默认数据并登记兼容的 49 条版本记录，再应用后续迁移。新库不创建旧精选专题表。没有迁移记录但 `public` 中已有业务表时，程序会停止，请先核对数据库地址及恢复状态。
- **已有实例**继续校验原来的版本和校验值，只执行未应用的迁移。已处于 0049 的实例不需要重新初始化。更早的库仍会执行适用的升级步骤，包括 0048 对旧精选专题表的清理。

请用 `audiobook-api migrate` 或 Compose 的 `migrate` 服务执行迁移。通用的 `sqlx migrate run` 无法识别单文件内的版本分段，直接用 psql 执行整个 `schema.sql` 会绕过迁移记录。

API 的 `/readyz` 校验迁移账本及当前角色所需的查询、插入和列更新权限，缺少权限时返回 503，应用授权后自动恢复。网关和容器同时请求就绪检查时共享这次查询的结果，后续独立请求仍会重新检查。worker 校验迁移账本及独立工作角色的扫描授权，缺少权限时停止领取。升级后确认 API 和 worker 均已就绪。回退前核对目标二进制与迁移账本是否兼容。

### 创建首位管理员

首次安装时，用迁移角色执行一次以下命令。密码从标准输入读取，长度为 12 至 1,024 个字符。已初始化的站点会拒绝再次创建首位管理员。

```bash
read -r -s -p '设置管理员密码' initial_password
printf '\n'
printf '%s\n' "$initial_password" | "$CARGO_TARGET_DIR/release/audiobook-api" bootstrap-user admin --operator
unset initial_password
```

登录后可在[管理后台绑定目录](#用网页绑定入库目录)并邀请读者。也可在已准备好根标记的目录上运行 `audiobook-api add-library admin '示例书库' "$root_dir"`，同时创建书库并授予该管理员管理权限。创建普通读者时使用 `bootstrap-user USERNAME`，书库授权另行分配。

忘记密码时，用迁移角色运行 `audiobook-api account-reset USERNAME` 签发一次性恢复码，再在登录页点击「忘记密码」，设置至少 9 个字符的新密码。

## 邀请码密钥

源码 Docker Compose 安装会将独立的 `invite-key` 自动保存在 `api-secrets` 卷。原生部署请给每个 API 实例配置相同的 `AB_INVITE_KEY_FILE`，文件内为 32 个随机字节的无填充 Base64URL 编码。可以在受保护的密钥目录内一次性生成，并把文件设为仅 API 账号可读。

```bash
(umask 077; set -C; python3 -c 'import secrets; print(secrets.token_urlsafe(32))' > invite-key)
```

请将此密钥与数据库配套备份。它决定能否再次复制可用的邀请码和续期码，注册验证码也用它进行校验。未配置时单个进程使用临时密钥。重启或换钥后，已经发给读者的邀请码和续期码仍可按原规则使用，但无法从原批次还原明文，尚未提交的邮箱验证码需重发。多实例部署务必共享同一把持久密钥。

## 极验配置

Telegram 机器人默认关闭。API 从 `AB_INVITE_KEY_FILE` 派生专用加密密钥，也可给全部 API 实例配置同一份 `AB_TELEGRAM_KEY_FILE`，格式和权限与邀请密钥相同。所用密钥文件须随数据库备份和恢复。令牌在「站点管理 → Telegram 机器人」填写，worker 无需访问密钥。详见[配置与恢复](../docs/telegram.md)。

极验为可选功能。启用前为所有 API 实例提供相同的持久密钥。默认从已有的 `AB_INVITE_KEY_FILE` 派生独立用途的加密密钥。也可在首次保存前指定单独的 `AB_GEETEST_KEY_FILE`，格式与邀请密钥相同，保存为受限的 32 字节随机密钥文件。它用于保护数据库中的极验密钥，实际的 `captcha_key` 通过管理后台填写。请单独备份所用密钥文件，切换密钥后须重新填写凭据。worker 无需访问极验密钥。

网页在独立沙箱中加载极验。启用注册或注册邮件验证时，读者开始填写注册表单后会提前加载对应的验证组件。登录和重设密码时，服务端确认需要验证后才会加载。请使用新版 `render-nginx.py` 和 `nginx.conf.in`，仅对验证子页面允许所需的外部资源。上层代理应保留验证子页面的响应头和 `X-Avatar-Upload` 请求头，并为头像上传禁用请求体落盘。API 需能通过 HTTPS 访问 `gcaptcha4.geetest.com`，主机时间应准确。启用第三方服务前请核对[极验数据说明](https://docs.geetest.com/gt4/compliance)和站点隐私告知。

站点管理员用正确密码登录时自动免验，可以在管理后台关闭总开关。旧版已保存的凭据可直接点击「验证并保存」复验，复验前不能新增场景分配。紧急情况下也可用迁移所有者在当前站点数据库执行以下语句，然后刷新登录页。此操作保留凭据和场景，旧上传凭证随配置版本失效。

```sql
UPDATE geetest_settings SET enabled=false,revision=revision+1 WHERE singleton AND enabled;
```

[验证方式和操作步骤](../docs/accounts.md#极验人机验证)

## SMTP 投递

「邮件与模板 → 注册时验证邮箱」默认关闭。启用该选项需要已开启发信服务，可与邀请制并用。注册验证码在邮件服务器确认接收后才会提示发送成功。

迁移 0032 默认停用 SMTP。启用密码认证前，为这个安装生成一个独立的随机 32 字节密钥，以无填充的 Base64URL 保存在受限的普通文件中。使用 `0600`，或在 API 与 worker 共用受限读组时使用 `0640`。原生服务通过 `AB_SMTP_KEY_FILE` 指向密钥文件。OCI 部署可在发行工具中使用 `compose --smtp` 挂载同一把密钥，详见 [Compose 邮件配置](ops/README.md#配置邮件通知)。两个服务使用同一个持久密钥，迁移进程无需读取。请单独保留密钥备份，恢复数据库时使用与密文匹配的密钥。更换密钥后，可使用管理员接口重新保存 SMTP 密码。

管理员通过 `/api/v1/admin/smtp` 读取和保存设置。`tls` 从建立连接时启用 TLS，`starttls` 要求服务器完成加密升级。两种模式都校验证书和 SMTP 主机名，使用系统 CA 存储。按服务商要求填写主机与端口。阿里云 DirectMail 支持 465 端口直接 TLS，也支持 80 端口强制 STARTTLS。用户名留空时使用发件地址。保存时省略 `password` 会保留当前密码，非空字符串会替换，显式 `null` 会清除。清除时如使用认证，同一次请求需关闭 `enabled` 或 `auth`。读取只返回 `password_set`。[阿里云 SMTP 文档](https://www.alibabacloud.com/help/en/direct-mail/user-guide/send-emails-using-smtp)

`POST /api/v1/admin/smtp/test` 接收 `{"to":"reader@example.invalid"}`，使用已保存的设置。修改和测试请求都须使用配置的站点 Origin。每个安装每 15 秒接受一次测试投递。SMTP 会话最多等待约 10 秒。测试发信的 API 在普通请求预算之外为 SMTP 预留了这个时段；收件服务器已接收邮件但回执丢失时，请先核对收件箱再考虑重发。

## HTTPS 启停与日常检查

网页和官方客户端使用站点同源 HTTPS 入口。读者登录后可按书库权限和网页播放策略创建会话并读取音频。使用设备 Bearer 播放的客户端和读者媒体探针需要独立的 mTLS 端口。按 [App 入口与下载组](ops/README.md#app-播放入口与下载组) 配置设备证书、私有 socket 和书库下载权限。

向各服务环境注入相应 DSN 文件、容量参数和 API 的公开 HTTPS origin，若入口使用非 443 端口须写进 origin。证书和密钥路径由运维注入并限制读取权限，静态和内部媒体目录需允许 Nginx worker 读取。运行目录须提前创建。按下文创建并授权媒体目录后再启动服务。下面的 shell 命令展示单机受控运行方式，持久托管时由进程管理器分别维护 PID、环境和标准输出。

```bash
"$CARGO_TARGET_DIR/release/audiobook-api" > /var/log/audiobook-api.jsonl 2>&1 &
api_pid=$!
"$CARGO_TARGET_DIR/release/audiobook-worker" > /var/log/audiobook-worker.jsonl 2>&1 &
worker_pid=$!

python3 deploy/render-nginx.py --listen 0.0.0.0:443 \
  --upstream 127.0.0.1:8081 --server-name audiobook.example \
  --state /run/audiobook-nginx --cert /etc/audiobook/tls/cert.pem \
  --key /etc/audiobook/tls/key.pem --web /srv/audiobook/web \
  --media /srv/audiobook/media --worker-user audiobook-nginx \
  --output /run/audiobook-nginx/nginx.conf
nginx -t -c /run/audiobook-nginx/nginx.conf
nginx -c /run/audiobook-nginx/nginx.conf

curl --fail --resolve audiobook.example:443:127.0.0.1 https://audiobook.example/healthz
curl --fail --resolve audiobook.example:443:127.0.0.1 https://audiobook.example/readyz
curl --fail http://127.0.0.1:8082/readyz

kill -TERM "$worker_pid"; wait "$worker_pid"
kill -TERM "$api_pid"; wait "$api_pid"
nginx -c /run/audiobook-nginx/nginx.conf -s quit
```

Nginx 的健康路由只允许回环探针访问。主机名可解析到多个地址时，从本机运行的探针用 `curl --resolve audiobook.example:443:127.0.0.1` 访问。用 Web 页登录测试读者账号，查看授权书库和设备，刷新会话后退出。运维通过 `audiobook-api metrics-token` 签发监控令牌，使用秘密管理器保存，调用 `/metrics` 时将 Authorization header 从受限文件注入。API 的结构化日志保留请求 ID、模板化路由、状态、分级原因和耗时，Nginx 访问日志保留关联 ID 和状态，指标使用固定标签。worker 以独立池和探针验证数据库及迁移，探测失败指数退避，达到配置上限后按该上限重试。API 和 worker SIGTERM 后进入排空，现有工作按同一截止时间完成，探针在监听关闭前报告未就绪。API 进程另保留至多 100 ms 的运行时关闭时间。

Nginx 模板的体积数字需和 `AB_HTTP_BODY_BYTES` 一起设置，代理时限需大于 API 请求时限。模板默认每 IP 登录 8 次/秒并允许有限突发，单来源超限返回 429。Nginx 全站连接、API 全局并发或等待额度、密码校验池等共享资源不足时返回 503。两种状态均带 `Retry-After`。API 指标将 503 记为 `error`，Nginx 记录含 429 在内的入口限流结果并保留请求 ID。

书库使用 NFC 和不区分大小写的根 ICU 排序规则按（规范名称，书库 UUID）排序，保留重音区别及原始展示值。设备按（创建时间，设备 UUID）递增，每页最多 100 条。续页游标携带两个排序键并在每页检查当前授权。升级前取得的旧格式游标需从第一页重新查询。ICU 版本变化时，按 PostgreSQL 的排序规则升级说明检查并重建相关索引。[PostgreSQL 17 排序规则](https://www.postgresql.org/docs/17/collation.html)

登录密码采用 Argon2id，访问与刷新凭据是独立的 256 位随机值，数据库保存 SHA-256 摘要。刷新一次性轮换，同家族旧访问凭据随之失效，家族自登录最长 30 天。日志及验收证据不保存凭据。数据库凭据过期后查询会拒绝，历史行可由维护角色按业务保留期批量删除家族及其关联凭据。

内部媒体前缀由 Nginx 拒绝直访。直接播放及会话见下文。

## 扫描与书库

### 用网页绑定入库目录

将 API 的 `AB_SCAN_BASE_DIR` 指向专用绝对路径，例如 `/srv/audiobook/originals`。API 和 worker 必须看到相同的只读目录与文件系统身份。两者均需要列目录、遍历子目录、读取标记和音频的权限，worker 还需能读取封面。在根目录准备一次 `.audiobook-root`，文件内容为独立 UUID，保留已有标记。配置变更后重启对应服务。

1. 例如在 `originals/文学/刘慈欣/三体{张三}/` 放入 `0001 科学边界.mp3`、`0002 台球.mp3` 和可选的 `cover.jpg`、`desc.txt`。由文件系统的管理者放入文件。网页扫描不会上传、删除或改写原件。
2. 打开「管理后台 → 扫描入库」，选择书库后点「绑定目录」，或点「新建书库并绑定目录」。在上例中选择「文学」，确认显示的绝对路径。若要分配多座书库，为每座书库选择互不重叠的目录。
3. 未单独放置标记的子目录可继承配置根的 UUID。服务另行校验子目录的设备号与 inode。预览后目录被替换时，需重新选择再绑定。目录选择器不跟随符号链接，不接受上级路径、隐藏目录或跨挂载路径。每页最多显示 256 个子目录，音频数统计整层。目录内容改变时请重新从第一页读取。
4. 点「开始扫描」。一座书库有多个绑定时可选其中一个或全部目录。新书默认发布策略在「扫描设置」中查看。任务详情显示检查的文件、复用缓存、音频解析和更新数量。没有变化的自动扫描默认收起，完整历史仍可展开。已有入库记录或扫描正在进行时禁止解除绑定。

### 命令行登记已有书库

安装 FFprobe。媒体探测使用 Debian FFmpeg/FFprobe 7.1.5-0+deb13u1 实测。worker 可通过 `AB_FFPROBE` 指定受控路径。使用支持 `openat2` 的 Linux。worker 以独立用户运行，给其原始目录和文件只读权限，并单独给封面和缩略图目录写权限。API 只读访问封面和缩略图，Nginx 在授权后发送原封面。三者的媒体派生目录配置应一致。

```bash
export AB_MEDIA_DIR=/srv/audiobook/media
install -d -o audiobook-worker -g audiobook-worker -m 0755 "$AB_MEDIA_DIR/covers" "$AB_MEDIA_DIR/tracks" "$AB_MEDIA_DIR/thumbnails"

# root_dir 和 library_id 分别为真实绝对路径与实际书库 UUID。
# 在目标文件系统已挂载时，由运维在受控根创建一次 UUID 标记。
( set -o noclobber; cat /proc/sys/kernel/random/uuid > "$root_dir/.audiobook-root" )
chmod 0444 "$root_dir/.audiobook-root"
"$CARGO_TARGET_DIR/release/audiobook-api" register-root "$library_id" "$root_dir"
```

默认在同一媒体卷预生成并缓存封面缩略图，单块 HDD 或 SSD 即可。升级已有部署时，确保 `$AB_MEDIA_DIR/thumbnails` 目录对 worker 可写、API 可读。worker 使用现有封面副本自动补图，无需重新登记书库或扫描音频。每个 API 进程的缩略图内存上限默认为 128 MiB，磁盘缓存上限默认为 8 GiB（8192 MiB），按需占用空间。要停用预生成和磁盘缓存，在 API 和 worker 的环境中同时设 `AB_THUMBNAIL_PREBUILD=0`。详见[封面缩略图缓存](docker/README.md#封面缩略图缓存)。

同一注册命令可重跑。根以设备、目录 inode 和磁盘 UUID 标记共同验证，拒绝重叠根。部署重挂载后如设备号或目录 inode 有变化，先对照挂载和备份确认身份，由维护角色更新该根的身份并递增代次，再重扫。已验证具备可信 inode 和 birth time 的本地文件系统，可在首次注册时显式启用 `--trust-local-moves`。自动关联限同根，要求已完成本轮覆盖，并基于设备号、inode 及其出生时间、相同有序强内容及章节布局确认唯一来源和唯一目的地。旧位置可以被其他已验证的文件占用。旧路径仍指向原文件或同一文件拥有多个候选目的地时，新增路径登记为独立书目。整轮统一裁决连贯移动和路径互换。整根目录覆盖复查在事务外执行，事务内通过扫描代次和涉及的位置、音轨及侧边文件检查保护提交。扫描入口拒绝符号链接和扫描根下的其他挂载。跨根导入产生独立书目。完成本轮根覆盖后，可由唯一可信移动来源接管已确认腾空的路径。目标在同一轮被腾空并复用时也保留旧书目与版本历史。覆盖中断时，候选移动延至后续完整扫描裁决，原书目继续保留。

扫描要求 `library_grants.can_manage`，书目编辑与发布可分别授权。管理员可在 Web 选择书库和模式提交，也可调用 `POST /api/v1/jobs` 发送 `{"type":"scan","library_id":"…","mode":"full"}`，并提交至少 16 字符的 `Idempotency-Key`。请求中可加 `root_id` 限制本次范围。轮询返回 ID 的任务接口读取文件进度。全量与增量均检查根覆盖和指纹，并复用稳定探测结果。文件变动默认按书目录等待 60 秒，优先局部扫描。完整核对默认每 900 秒一次，后台可调整等待时间、核对间隔和局部扫描开关。所有 worker 应保持相同配置。`AB_SCAN_RECONCILE_SECONDS=0` 在服务端关闭监听和自动入队，优先于后台设置。取消会等媒体进程回收后确认终态。有关作业查询、取消、重试、书架和元数据的路径见 [OpenAPI](../api/openapi.json)。

书库根下独立音频各成一本。目录书按 Audiobookshelf 2.38 的分组规则收录，支持分盘目录、作者和系列目录、`书名{演播者}` 目录和分集音频标签。请先阅读[有声书识别与整理](../docs/audiobook-scanning.md)，尤其要避免把散放的音频留在含多本书的作者目录中。单文件书使用 `<stem>.book.json` 和同名封面，目录书使用 `book.json` 和 `cover.jpg` 等封面。支持 JPEG、PNG 和 WebP。下面的例子使用整书毫秒，侧边章节完整替换内嵌章节。

```json
{
  "metadata": {
    "title": "旅行读本",
    "authors": ["作者甲"],
    "narrators": ["演播者乙"],
    "series": ["旅行"],
    "tags": ["自然"],
    "description": "书目摘要"
  },
  "chapters": [
    {"title": "第二轨章", "start_ms": 60000, "end_ms": 90000}
  ]
}
```

人工编辑及原生侧边文件始终优先。其余六种来源可在「扫描设置 → 有声书识别」中按书库排序。默认先取 ABS 元数据文件、OPF、文本和 NFO，再读取排序后第一轨的音频标签和目录结构。书目详情的 `metadata_sources` 返回展示字段来源。管理员 PATCH 以 `expected_revision` 校验竞争，幂等重放返回原确认。作者、演播者和系列的手工编辑沿用契约中的现有实体 ID，空数组可清空该项。封面优先选择书目录中的图片，缺失时从音轨提取内嵌图片。通过校验后在派生目录保存 JPEG 或 PNG，由 Nginx 在每次授权成功后发送。封面缓存独立于原媒体，需与数据库恢复点配对保留。

更新扫描服务时，停止旧 API 和 worker，应用迁移及授权后启动新 release。新版使用 v4 探测缓存键。首次全量或增量扫描会重新探测旧版缓存的音频，补齐碟号、轨号、封面和元数据。FFprobe 正常启动并以结构化输入错误报告无效数据或 EOF 时，稳定坏文件进入新版缓存，后续书目继续扫描。无变化重扫可复用该结果。FFprobe 启动、依赖加载或协议异常时，任务可通过 `FFPROBE_UNAVAILABLE` 识别。恢复工具后可重试原任务或提交新扫描，同一份文件会重新探测。若 FFprobe 报告结构化 I/O 错误，扫描会记录 `PROBE_IO_RETRY` 并继续处理其他文件。此类结构化输入错误每轮尝试一次，后续由文件提示、周期核对或手动扫描复查。探测超时按扫描任务退避策略处理。

探测期间若目录成员或源快照变化，事务回滚该书目候选，现行版本保留。目录不可读和显式目录项限额分别报告 `SCAN_DIRECTORY_UNREADABLE` 和 `SCAN_ENTRY_LIMIT`。其他根覆盖异常可用 `COVERAGE_INTERRUPTED` 识别。临时失去侧边文件读取权限时，任务及已有位置保留 `SIDECAR_UNREADABLE` 诊断，书目沿用上次已确认的投影。恢复权限后重扫会清除诊断。完整重扫确认侧边文件确实缺席时，正常按字段优先级回退。可使用手动重试或现有文件通知和周期核对复查。

新文件等待写入稳定时，完整覆盖的可信根保持在线。待稳定、可重试和稳定损坏的文件在迁移 `0006` 引入的 `scan_runs.file_diagnostics` 按根内相对路径记录。尚未核实身份的新文件等待后续发布。存在身份未决的输入时，可信根暂缓确认旧位置缺失，已验证书目保持可读。

迁移 `0007` 为可信根的书目位置增加文件身份记录。原成员均留在同一分组时，增轨与轨序变更可独立于根内其他待复查输入发布。硬链接参与原位置核对，每个扫描到的音轨占用一个成员名额。跨位置自动移动仍要求每条音轨只有一个硬链接。首次扫描可用旧轨道路径或唯一已验证字节恢复原键顺序，再核对旧移动指纹。旧版留下的已认领位置即使没有身份记录，根内存在未决来源时也保留原位置和版本，待后续扫描裁决。安全补填首份身份记录时沿用原书目修订、媒体版本和位置历史。

书架按加入时间与条目 ID 递增，任务列表按提交时间与任务 ID 递减。每页重新过滤当前授权。新版书架、任务游标携带时间边界，保留翻页期间退出筛选结果的边界。升级前取得的旧格式游标需从第一页重新查询。

每个 worker 同时处理一个扫描任务，任务内用 `AB_SCAN_PARALLELISM` 调节并发探测数（1 至 8，Compose 默认 4）。目录项数、每书轨章数、单个音频大小和对象存储配额默认均为 0，表示不设业务上限。FFprobe 结果按流解析，`AB_SCAN_PROBE_BYTES` 默认为 0，正数表示显式字节配额。任务队列、单次探测时长、子进程内存及封面解码仍受保护。配置和范围见 [环境样例](service.env.example)。NAS 的移动与挂载身份、生产规模和 SLO 需要在目标环境测量。进程强杀或数据库断开后的接管按[扫描任务恢复流程](#扫描任务部署和恢复)执行。

已领取扫描的数据库操作在同一 worker 连接池中排队，单次取连接最长等待 `AB_DB_ACQUIRE_MS + AB_DB_STATEMENT_MS`，覆盖一个后台 SQL 完成和原取连接时限。API、就绪检查和 worker 注册心跳使用 `AB_DB_ACQUIRE_MS`。取消轮询、续租和领取使用扫描池预算，续租另受到当次租期约束。数据库连接数、语句和锁等待上限沿用现有配置。

## 直接播放、升级与音轨存储

先按[升级步骤](#升级到-0075)执行当前版本的全部迁移和授权，并在启动前创建 `$AB_MEDIA_DIR/tracks`。该目录保留 worker 探测锁和卷标识，空书库也需要它。就绪探针检查迁移账本、分角色数据库权限及目录。给 Nginx 使用专用系统账号及组，渲染配置时通过 `--worker-user` 指定。

默认 `AB_SCAN_COPY_TRACKS=0`。扫描记录每条音轨的相对路径、文件身份、长度、时间戳和内容摘要，不在媒体卷上另存音频。API 在每次播放、跳转和下载请求中核验用户、设备、书目及版本，从已验证的根下只读打开原文件，检查文件身份后按请求范围发送。传输期间不占用数据库连接。Nginx 无需访问原始书库。正常重扫可复用未变化文件的探测结果。若文件被移动、替换或不再可读，旧访问会失败并记录 `audio_source_unavailable`，恢复原文件或修正权限后重新扫描。保留历史音频需要单独备份原始书库。

旧版对象和显式启用 `AB_SCAN_COPY_TRACKS=1` 的安装沿用内容寻址存储及 Nginx 静态发送。配置 `AB_TRACK_STORE_MIB` 和 `AB_TRACK_STORE_OBJECTS` 的正数值可为此存储指定配额。历史对象需随数据库备份。恢复时停止 worker，恢复对应卷并保留卷标识，将 `.quota.json` 移出音轨目录，随后启动 worker 并重扫。已丢失对象对应的请求返回 410。

网页和官方客户端通过同源会话播放，自建 Bearer 播放器使用 mTLS 和设备令牌。服务结合音轨、客户端能力和资源预算选择直接播放、重封装或转码。位置冲突保留双方进度，客户端可在同步期限内继续提交待确认事件。公开 HTTPS 入口支持同源 Cookie 网页播放和获授权的附件下载。使用 Bearer 令牌播放时必须走 App 入口。

## 扫描任务部署和恢复

升级到 0009 前先停止全部 v8 API 和 worker，确认旧 worker 的 FFprobe 和包装器后代已退出。由迁移角色检查遗留的 `running` 与 `cancel_requested` 行。若仍有在途行，新迁移会拒绝执行。只有取得进程清理证据后，数据库所有者才在隔离维护期间执行 `ALTER DATABASE audiobook SET ab.scan_v8_drained='on'`。用上文迁移入口执行 `audiobook-api migrate`，完成后立即执行 `ALTER DATABASE audiobook RESET ab.scan_v8_drained`，再重跑授权脚本。准备旧版库时，授权脚本按表存在情况跳过 0009 的表和列。应用 0009 后先应用授权，再启动新服务。v8 的排队项保持排队。已验证排空的运行项以原任务 ID 进入待重试，挂起的取消项转为已取消。两者原代次留在尝试表，证据为 `v8_operator_drain`。历史终态、提交收据、书目、媒体版本、续播坐标及其原字节继续保留。历史终态缺少独立的进程证据时，`processes_reaped` 为 false。任务列表按提交时间和 ID 翻页，旧列表游标从第一页重新读取。

升级到 `0010` 前同样停止全部旧 API 和 worker，确认旧扫描进程和探测子树已退出，再迁移并重跑授权。直接从 v8 升级时按序应用后续迁移。新 worker 首次打开派生卷时，按每批至多 256 个对象核对此前落盘的内容地址，保留所有历史媒体引用和仍有执行归属的字节。目录完成标记仅在完整对账后写入，中途退出时重启续做。此处核对的是派生卷，扫描根保持只读。

应用 `0011` 前排空并停止旧服务。迁移事务将每个会话原有的分支序号、基础修订、末位置及冲突 ID 复制到 `playback_branch_progress`，然后移除旧列。重跑授权后启动新服务。播放目标、会话 ID、媒体版本、收据和历史仍可按原标识访问。控制与进度使用独立行锁，进度依然在 PostgreSQL 同步提交成功后返回持久收据。

按请求 ID 关联 API 日志 `playback_create_timings`、`progress_commit_timings` 与常规 `request`、边缘访问记录。会话创建日志分别包含连接获取、认证、收据查询、时间轴与轨道检查、书目锁、插入和提交耗时。进度日志单列同步提交耗时，便于区分此前的 API 处理和持久化等待。

同一数据库默认有两个活动槽与 64 个延迟重试名额。库所有者在 worker 全部排空后可修改 `scan_limits.active_slots` 和 `scan_limits.delayed_retries`。每槽最多一个尝试，尝试内每个并发探测使用独立监督进程和锁，每库同时最多一个尝试。手工提交的 `priority` 默认为 50，范围 0–100。周期核对优先级为 10，已就绪的同优先级任务按就绪时间及 ID 排序。手工扫描按提交人计算排队任务数，达到角色组限额会返回 429 和 `details.limit`。全站扫描队列由 `AB_SCAN_QUEUE` 限制，相关 API 和 worker 配置用同一值，满时返回 503。两种响应都带有 `Retry-After` 和 `details.reason=scan_queue`。定时扫描还受内置默认角色组的扫描限额约束。延迟重试用独立名额，满时该次失败停在终态，尝试记录 `retry_capacity`。现有工作清空后恢复接收。

默认每任务最多三个尝试，租期 12 秒，约每三分之一租期续一次。租期用 PostgreSQL 时间核验，探测子树另受本机单调时钟约束。临时数据库、探测工具、超时、离线根和对象存储故障用 500 ms 起步指数退避，单次等待最高 60 秒。稳定坏文件仍保留文件级诊断，结构化且可能来自坏容器的 I/O 错误继续按文件复查。手工重试新建任务并沿用优先级。SIGTERM 标记排空。待领事务在取得锁后和提交前均检查排空标记。已提交的尝试清理探测树后将仍需执行的工作交回延迟队列。已接受的取消在同一结算事务中优先。取消落库前已确认的单书事务继续可见。因租期或数据库故障未能结算的任务由正常 worker 在租期到期并取得进程回收证据后接管。

此版 worker 使用同一 Linux 主机、同一服务账户、同一受控的本地派生媒体目录。保护 `tracks/.probe-slots` 及其固定槽文件，不移动、替换或给其他应用写权限。数据库记录其存储标识。副本文件系统需支持 `flock`、硬链接、原子重命名和 `fsync`。FFprobe 包装器须受部署方控制。独立监督进程在控制套接字关闭、租期到期、取消或探测超时时停止进程树，先发 SIGTERM，默认宽限 200 ms，之后用 SIGKILL。监督进程等待内核回收所有子进程和被接管后代，清除槽内活动标记后释放锁。旧 worker 恢复时，数据库按任务、代次、租期和当前状态校验写入。回收依据槽锁和清理标记，数据库结束时间本身没有进程证据。

worker 每次探测和扫描中的心跳都会核对 `tracks/.probe-slots/id`。扫描与转码在领取任务时记录数据库绑定的卷标识，转码还会在续租、发布和清理时核对卷标识。标识缺失或不一致时，worker 会取消就绪状态并停止领取任务。中断的任务仍需等待原槽的租期和接管检查。恢复与数据库匹配的原卷后，检查 `/readyz`、`scan_volume_changed`、`derived_volume_changed`、任务租期和接管记录。请勿通过覆盖标识文件将另一块卷伪装成原卷。

进程管理器需保留 supervisor 自行清理的时间，并在服务控制组设置适合机器的 CPU、内存、任务和 I/O 上限。独立 supervisor 被强杀或内核有不可中断 I/O 时，槽会保持占用。先排空 worker，在相同机器和控制组核查进程树、打开文件和目标槽，再恢复卷或手工清除相应槽文件的单字节活动标记为 `0`。重新启动 worker 后检查尝试与就绪状态。恢复到替代卷时，先确认旧服务全部排空，再由维护角色清空 `scan_limits.storage_id` 以绑定新卷。

封面和可选的旧版音轨存储分开记增量账，均可指定字节和对象配额。单目录写入锁最多允许一个临时副本，临时位置携带任务与代次。副本完整校验、同步落盘后才安装到不可覆盖的内容地址。安装或复用尚无媒体引用的对象前，worker 在同一卷锁下登记执行代次。回收以 PostgreSQL 的历史媒体引用与全部同摘要未结算尝试为依据。仅在两者均缺席时删除完整对象并释放配额。对象和配额账本落盘后才删除归属记录。工作节点回收时也在锁内清理孤儿临时文件。逻辑配额报告 `TRACK_SPACE_EXHAUSTED` 或 `COVER_SPACE_EXHAUSTED`。写入或同步返回 ENOSPC 时报告 `TRACK_WRITE_ENOSPC` 或 `COVER_WRITE_ENOSPC`。扩容后等待本任务退避重试，或在终态后手工重试。

处于就绪循环的 worker 至少间隔两秒再次尝试回收。前一台 worker 在已结算、未清理时退出，存活 worker 可在下一次巡检释放孤儿额度。安装遇到逻辑额度不足时，在当前卷锁及复制截止时间内为该目录再核对一次并重新计算配额。可回收空间足够时，本次尝试继续安装。重试额度仍用于真正的容量不足和 I/O 故障。

API、worker 同时保留各自的有界 SQLx 池。每实例 worker 仅扫描一项，数据库登录角色的连接总上限覆盖所有实例的池。worker 的回环 `/metrics` 暴露队列深度、最老年龄、就绪等待、执行时间、续租、失租、重试、工作量和在途探测监督进程。每次抓取对队列做一次实时数据库快照，单个 worker 同时允许一次查询，取池与查询共用 250 ms 上限。池忙或快照不可用时返回 503。API 的受授权 `/metrics` 继续提供请求及池等待指标。状态变化日志包含 `job_id` 和 `generation`。Linux 控制组、主机或文件系统指标由部署监控采集。

## 转码、预生成与派生存储

按[升级步骤](#升级到-0075)更新服务。在启动前创建派生存储目录，使 worker 能写入且 Nginx 能读取已发布对象。API 读取公开对象的文件属性。保留现有卷的存储标识。默认从原始书库读取输入，旧版对象从 `tracks` 读取。清理派生缓存只处理 `derived`。从 0012 或更早的版本升级时，迁移保留既有作业、收据和 MP4 表示，同时停用未经过解码验证的旧 HLS 快照。旧快照 URL 返回 410，播放客户端可重新选位来生成经过验证的表示。退休文件由正常缓存回收处理。

```bash
install -d -o audiobook-worker -g audiobook-worker -m 0755 "$AB_MEDIA_DIR/derived"
install -d -o audiobook-worker -g audiobook-worker -m 0755 "$AB_MEDIA_DIR/derived/objects"
install -d -o audiobook-worker -g audiobook-worker -m 0700 "$AB_MEDIA_DIR/derived/staging"
```

FFmpeg 使用受控的绝对路径。确认该版本支持 AAC-LC 编解码、MP4 和 fMP4 HLS。API 与所有 worker 必须使用相同的 FFmpeg 可执行文件和 `AB_TRANSCODE_TOOLCHAIN_REVISION`。升级影响编码字节的动态库或改变包装器行为时递增该修订。改动会产生新缓存键。v11 已入库的非直放音轨应从原书库再执行一次扫描，以核对原文件并建立绑定。ADTS 跳过有效 ID3 标签后按音频帧及采样率计时。已由 v13 扫描的旧 ADTS 也需重扫。有时长差异的现行版本会更新为使用实测时长的新版本，新建的同字节书目也使用实测时长。旧会话、进度及书签仍保留原版本坐标。无法可靠映射的续听要为新版本指定位置。

书库管理者可提交 `prebuild`，`aac-mp4` 生成完整逐轨 MP4，输入为 AAC 时复制流，其余转为 64 kb/s、48 kHz、单声道 AAC-LC。`aac-hls` 准备第一轨第一个 HLS 窗口。即时任务由播放选择提交。运维用户可提交 `cleanup`，通过 `orphan_attempts` 回收已结算暂存，通过 `derived_cache` 同时回收超过保留期且无有效引用的产物。任务查询、取消和新建重试通过现有作业接口。

每个 worker 实例各可同时处理一个扫描、一个即时生成和一个批量作业。同一卷的协调槽分别在数据库限制与环境变量中配置。槽位预算大于单实例能力时启动多个 worker，并同步调整数据库角色的连接预算。即时和批量队列的全站容量分别由 `AB_TRANSCODE_REALTIME_QUEUE` 和 `AB_TRANSCODE_BATCH_QUEUE` 设置。每个账号的转码限额合并计算按需转码、预生成与清理任务。复用已有任务不会重复占额。个人超额时返回 429，全站队列满时返回 503，两种响应的 `details.reason` 均为 `transcode_queue`。默认使用 30 秒窗口、约 2 秒分片，保留 7 天。支持 HLS 时，非直放音频可按窗口生成，已有可用的完整 MP4 仍可复用。`AB_TRANSCODE_TIMEOUT_MS=0` 让 MP4 编码及校验进程按单轨时长确定超时，基础 120 秒加该轨时长的四分之一。HLS 保持 120 秒。正数表示指定超时毫秒数，最少为 100 毫秒。

`AB_TRANSCODE_ATTEMPT_MIB`、`AB_TRANSCODE_CACHE_MIB`、`AB_TRANSCODE_CACHE_FILES` 默认均为 0，表示不设单次、总量或文件数的业务配额。正数仍执行配置值。任务按分轨封装或编码方式估算字节，发布暂存文件的硬链接只占一份容量。worker 检查可用空间、剩余文件节点与并行预留，预留卷容量的 1% 供其他写入使用，最多保留 1 GiB。容量不足时会尝试回收无活动引用的缓存，无法腾出足够空间时报告 `DERIVED_SPACE`。保留期、并发、校验和租约独立生效。见 [环境变量样例](service.env.example)。可按实际负载调整。使用控制组约束 CPU、内存、进程和 I/O。

实时槽空闲时优先领取仍被有效读者选中的按需作业。同组保留原优先级及就绪顺序。已经领取的尝试沿用租约和取消规则，等待中的零引用作业可在当前需求后填充缓存。

完整产物校验解码、封装、时长和章节并同步落盘后提交。HLS 用独立窗口和不可变分片。清单只列出已关闭、通过结构校验且能解码出预期样本数的资源。每个正在生成的 HLS 窗口最多并发一个单线程校验进程，编解码进程都由代次租约和独立进程槽监督。坏片会使任务失败，已发布的健康前缀继续对原有授权引用可读。浏览器按选位描述续接窗口，通过原生 HLS 或 Media Source Extensions 播放。每次媒体请求都核验当前设备、书库权及所选派生目标。回收先撤销可见性并延迟至少 30 秒再断开文件名，使已经授权的 Nginx 发送可持有文件描述符。清单过时快照也使用同样的交接期。会话、预生成和源对象使用独立生命周期。

API 每次读取派生文件都检查文件属性，内容校验结果按文件 ID、文件属性和预期摘要复用。每个 API 进程为普通播放按需保留 16,384 个结果，下载清单还可按最近校验的最大整书文件数扩展。校验结果 5 分钟后过期。缓存命中不会延长有效期。最多同时校验两个文件。文件过大或全量恢复后首次请求可能暂时返回 503，可按 `Retry-After` 重试。

派生卷恢复时需配对数据库、`derived/objects` 与仍有尝试记录的 `derived/staging`。若只恢复数据库和源对象，先排空 worker，再在维护窗口退休所有派生输出，由新会话生成新表示。缺失旧文件返回 410。配额压力或 ENOSPC 后可扩容，等待有界退避或重试终止任务。[扫描任务部署和恢复](#扫描任务部署和恢复)中的进程监督和异常槽位恢复步骤也适用于 FFmpeg。派生作业的数据库槽位为 33–96，配对的解码槽位编号加 64。恢复 HLS 作业前需取得这两个槽位的进程清理证据。回环 `/metrics` 提供 `ab_derived_jobs`、`ab_derived_cache`，任务日志包含生成进程、快照覆盖、缓存复用、拒绝及回收。
