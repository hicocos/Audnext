# 构建与单机部署

使用 Docker 的安装步骤见 [Docker Compose 部署指南](docker/README.md)。以下步骤适用于直接在 Linux 主机上运行各项服务。

同一台 Linux 主机运行 Nginx、PostgreSQL、API 和 worker。外部客户端只连接 Nginx 的 HTTPS 监听地址。API 和 worker 的探针绑定回环地址。基础设施接口见下表，完整契约保存在 [OpenAPI](../api/openapi.json)。

| 功能 | 入口 |
| --- | --- |
| 登录、轮换、退出 | `POST /api/v1/auth/login`、`POST /api/v1/auth/refresh`、`POST /api/v1/auth/logout` |
| 设备 | `GET /api/v1/devices`、`POST /api/v1/devices/{device_id}/revoke` |
| 授权书库 | `GET /api/v1/libraries`、`GET /api/v1/libraries/{library_id}` |
| 运维 | `GET /api/v1/ops/maintenance`、`GET /metrics` |
| API 与 worker 的进程探针 | `GET /healthz`、`GET /readyz`。Nginx 转发 API 探针给本机，worker 探针从本机独立访问。 |

## 构建环境

部署目标为 Debian 13（amd64）、PostgreSQL 17 和 Nginx。从源码部署时，使用 Rust 1.96.0 和 Node.js 24.23.0，在仓库根目录运行 `cargo build --release --locked --workspace` 及 `bash web/build.sh "$PWD/web/dist"`。服务端依赖固定在 [Cargo.lock](../Cargo.lock)，版本、来源及许可见[依赖表](dependencies.tsv)。构建后用同一提交的 API、worker、Web 静态文件和数据库迁移部署。

在仓库根目录执行 `export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"`，让下列命令使用同一编译产物目录。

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

用部署的密码或等效认证填充只读 DSN 秘密文件。所有 DSN 指向同一数据库，API 只持有 API DSN，worker 只持有 worker DSN，迁移凭据只供维护命令使用。样例和资源限额见 [stage2.env.example](stage2.env.example)。部署进程需按实际实例数更新 PostgreSQL 的角色连接限制和样例中的实例预算。迁移命令使用专用直连，不进入 API/worker 业务池。

```bash
export AB_MIGRATE_DATABASE_URL_FILE=/run/audiobook-secrets/migration-dsn
"$CARGO_TARGET_DIR/release/audiobook-api" migrate

# 通过 PostgreSQL 密码提示或受限 PGPASSFILE 提供迁移角色密码。
psql -h 127.0.0.1 -U ab_owner -d audiobook -v ON_ERROR_STOP=1 \
  -v api_role=ab_api -v worker_role=ab_worker -f deploy/grants.sql
```

从空库迁移和从已有版本升级均使用上述入口。SQLx 在 PostgreSQL 上取得同库 advisory lock，逐版事务应用并检查账本的校验和。持久迁移 [0001](../migrations/0001_identity_and_libraries.sql) 建立用户、设备、书库和授权，[0002](../migrations/0002_credentials_and_availability.sql) 增加凭据和书库状态，[0003](../migrations/0003_catalog_order.sql) 建立分页所需的 ICU 排序规则和复合索引，[0004](../migrations/0004_scanning_and_catalog.sql) 建立扫描任务、根、媒体版本、书目与书架，[0005](../migrations/0005_scan_location_claims.sql) 保留腾空位置的历史与当前路径归属。迁移和授权脚本可分别重跑。API 的 `/readyz` 校验迁移账本及当前角色所需的查询、插入和列更新权限，缺少权限时返回 503，应用授权后自动恢复。worker 校验迁移账本及独立工作角色的扫描授权，缺少权限时停止领取。升级后确认 API 和 worker 均已就绪。回退前核对目标二进制与迁移账本是否兼容。

引导用户通过终端读密码，或使用秘密管理器将一行密码送到程序标准输入。无参启动只运行服务。重复引导同名用户将失败并保留原账号和权限。为运营账号增加 `--operator`，书库授权独立分配。

```bash
read -r -s -p 'Initial password: ' initial_password; printf '\n'
printf '%s\n' "$initial_password" | "$CARGO_TARGET_DIR/release/audiobook-api" bootstrap-user reader
unset initial_password
# 运维账号使用同一输入方式，将命令末尾改为 bootstrap-user monitor --operator。
```

首次管理员初始化使用 `bootstrap-user USERNAME --operator`。先为所有 API 实例配置持久的 `AB_MFA_KEY_FILE`，文件内容是 32 字节随机密钥的无填充 Base64URL 编码，仅授权服务账号读取。以迁移角色运行 `audiobook-api admin-enrollment USERNAME` 获取一次性绑定码，通过私密渠道交给管理员，在登录页「绑定或恢复管理员验证器」完成绑定。

以有权管理书库的数据库维护身份在 `psql` 中创建和授权首个书库。

```sql
INSERT INTO libraries (name, availability) VALUES ('示例书库', 'unknown')
RETURNING library_id AS new_library_id \gset
INSERT INTO library_grants (user_id, library_id, can_read)
SELECT user_id, :'new_library_id'::uuid, true FROM users WHERE username = 'reader';
```

## SMTP 投递

迁移 0032 默认停用 SMTP。启用密码认证前，为这个安装生成一个独立的随机 32 字节密钥，以无填充的 Base64URL 保存在受限的普通文件中。使用 `0600`，或在 API 与 worker 共用受限读组时使用 `0640`。原生服务通过 `AB_SMTP_KEY_FILE` 指向密钥文件。OCI 部署可在发行工具中使用 `compose --smtp` 挂载同一把密钥，详见 [Compose 邮件配置](stage8/README.md#配置邮件通知)。两个服务使用同一个持久密钥，迁移进程无需读取。请单独保留密钥备份，恢复数据库时使用与密文匹配的密钥。更换密钥后，可使用管理员接口重新保存 SMTP 密码。

管理员通过 `/api/v1/admin/smtp` 读取和保存设置。`tls` 从建立连接时启用 TLS，`starttls` 要求服务器完成加密升级。两种模式都校验证书和 SMTP 主机名，使用系统 CA 存储。按服务商要求填写主机与端口。阿里云 DirectMail 支持 465 端口直接 TLS，也支持 80 端口强制 STARTTLS。用户名留空时使用发件地址。保存时省略 `password` 会保留当前密码，非空字符串会替换，显式 `null` 会清除。清除时如使用认证，同一次请求需关闭 `enabled` 或 `auth`。读取只返回 `password_set`。[阿里云 SMTP 文档](https://www.alibabacloud.com/help/en/direct-mail/user-guide/send-emails-using-smtp)

`POST /api/v1/admin/smtp/test` 接收 `{"to":"reader@example.invalid"}`，使用已保存的设置。修改和测试请求都须使用配置的站点 Origin。每个安装每 15 秒接受一次测试投递。SMTP 会话最多等待约 10 秒。测试发信的 API 在普通请求预算之外为 SMTP 预留了这个时段；收件服务器已接收邮件但回执丢失时，请先核对收件箱再考虑重发。

## HTTPS 启停与日常检查

网页播放器默认使用同源 HTTPS 入口。读者登录后可按书库播放权限创建会话并读取音频。原生 App 与读者媒体探针使用独立的 mTLS 端口。按 [App 入口与下载组](stage8/README.md#app-播放入口与下载组) 配置设备证书、私有 socket 和书库下载权限。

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

Nginx 的健康路由只允许回环探针访问。主机名可解析到多个地址时，从本机运行的探针用 `curl --resolve audiobook.example:443:127.0.0.1` 访问。用 Web 页登录 reader，查看授权书库和设备，刷新会话后退出。运维通过 `audiobook-api metrics-token` 签发监控令牌，使用秘密管理器保存，调用 `/metrics` 时将 Authorization header 从受限文件注入。API 的结构化日志保留请求 ID、模板化路由、状态、分级原因和耗时，Nginx 访问日志保留关联 ID 和状态，指标使用固定标签。worker 以独立池和探针验证数据库及迁移，探测失败指数退避，达到配置上限后按该上限重试。API 和 worker SIGTERM 后进入排空，现有工作按同一截止时间完成，探针在监听关闭前报告未就绪。API 进程另保留至多 100 ms 的运行时关闭时间。

Nginx 模板的体积数字需和 `AB_HTTP_BODY_BYTES` 一起设置，代理时限需大于 API 请求时限。模板默认每 IP 登录 8 次/秒并允许有限突发，单来源超限返回 429。Nginx 全站连接、API 全局并发或等待额度、密码校验池等共享资源不足时返回 503。两种状态均带 `Retry-After`。API 指标将 503 记为 `error`，Nginx 记录含 429 在内的入口限流结果并保留请求 ID。

书库使用 NFC 和不区分大小写的根 ICU 排序规则按（规范名称，书库 UUID）排序，保留重音区别及原始展示值。设备按（创建时间，设备 UUID）递增，每页最多 100 条。续页游标携带两个排序键并在每页检查当前授权。升级前取得的旧格式游标需从第一页重新查询。ICU 版本变化时，按 PostgreSQL 的排序规则升级说明检查并重建相关索引。[PostgreSQL 17 排序规则](https://www.postgresql.org/docs/17/collation.html)

登录密码采用 Argon2id，访问与刷新凭据是独立的 256 位随机值，数据库保存 SHA-256 摘要。刷新一次性轮换，同家族旧访问凭据随之失效，家族自登录最长 30 天。日志及验收证据不保存凭据。数据库凭据过期后查询会拒绝，历史行可由维护角色按业务保留期批量删除家族及其关联凭据。

内部媒体前缀由 Nginx 拒绝直访。直接播放及会话见下文。

## 扫描与书库

安装 FFprobe。媒体探测使用 Debian FFmpeg/FFprobe 7.1.5-0+deb13u1 实测。worker 可通过 `AB_FFPROBE` 指定受控路径。使用支持 `openat2` 的 Linux。worker 以独立用户运行，给其原始目录和文件只读权限，并单独给封面目录写权限。API 读取封面文件属性，Nginx 读取封面字节，三者的媒体派生目录配置应一致。

```bash
export AB_MEDIA_DIR=/srv/audiobook/media
install -d -o audiobook-worker -g audiobook-worker -m 0755 "$AB_MEDIA_DIR/covers" "$AB_MEDIA_DIR/tracks"

# root_dir 和 library_id 分别为真实绝对路径与实际书库 UUID。
# 在目标文件系统已挂载时，由运维在受控根创建一次 UUID 标记。
( set -o noclobber; cat /proc/sys/kernel/random/uuid > "$root_dir/.audiobook-root" )
chmod 0444 "$root_dir/.audiobook-root"
"$CARGO_TARGET_DIR/release/audiobook-api" register-root "$library_id" "$root_dir"
```

同一注册命令可重跑。根以设备、目录 inode 和磁盘 UUID 标记共同验证，拒绝重叠根。部署重挂载后如设备号或目录 inode 有变化，先对照挂载和备份确认身份，由维护角色更新该根的身份并递增代次，再重扫。已验证具备可信 inode 和 birth time 的本地文件系统，可在首次注册时显式启用 `--trust-local-moves`。自动关联限同根，要求已完成本轮覆盖，并基于设备号、inode 及其出生时间、相同有序强内容及章节布局确认唯一来源和唯一目的地。旧位置可以被其他已验证的文件占用。旧路径仍指向原文件或同一文件拥有多个候选目的地时，新增路径登记为独立书目。整轮统一裁决连贯移动和路径互换。整根目录覆盖复查在事务外执行，事务内通过扫描代次和涉及的位置、音轨及侧边文件检查保护提交。扫描入口拒绝符号链接和扫描根下的其他挂载。跨根导入产生独立书目。完成本轮根覆盖后，可由唯一可信移动来源接管已确认腾空的路径。目标在同一轮被腾空并复用时也保留旧书目与版本历史。覆盖中断时，候选移动延至后续完整扫描裁决，原书目继续保留。

通过 `library_grants.can_manage` 授予扫描与编辑操作权限。管理员可在 Web 选择书库和模式提交，也可调用 `POST /api/v1/jobs` 发送 `{"type":"scan","library_id":"…","mode":"full"}`，并提交至少 16 字符的 `Idempotency-Key`。轮询返回 ID 的任务接口读取文件进度。全量与增量均检查根覆盖和指纹，并复用稳定探测结果。文件事件提示排队，周期核对覆盖漏报。默认 900 秒，可通过 `AB_SCAN_RECONCILE_SECONDS=0` 暂停自动入队。取消会等媒体进程回收后确认终态。有关作业查询、取消、重试、书架和元数据的路径见 [OpenAPI](../api/openapi.json)。

书库根下独立音频各成一本。在子目录内，共享直接父目录的音频成一本，按 NFC、Unicode case folding、数字自然顺序、原始路径排序。单文件书使用 `<stem>.book.json` 和 `<stem>.jpg/png`，目录书使用 `book.json` 和 `cover.jpg/png`。下面的例子使用整书毫秒，侧边章节完整替换内嵌章节。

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

字段优先级依次为人工、侧边文件、按轨序首个提供该字段的音频标签和目录。外部提供器按原范围后续启用。书目详情的 `metadata_sources` 返回展示字段来源。管理员 PATCH 以 `expected_revision` 校验竞争，幂等重放返回原确认。作者、演播者和系列的手工编辑沿用契约中的现有实体 ID，空数组可清空该项。封面从侧边 JPEG 或 PNG 选取，JPEG 优先，完整解码通过后在派生目录保存不可变字节，由 Nginx 在每次授权成功后发送。封面缓存独立于原媒体，需与数据库恢复点配对保留。

更新扫描服务时，停止旧 API 和 worker，应用迁移及授权后启动新 release。新版按新的探测缓存键写入，用仍匹配的旧版成功结果加速重扫。首次 full 或 incremental 会自动重新探测旧版的负面条目，包括曾被工具故障误判的文件。FFprobe 正常启动并以结构化输入错误报告无效数据或 EOF 时，稳定坏文件进入新版缓存，后续书目继续扫描。无变化重扫可复用该结果。FFprobe 启动、依赖加载或协议异常时，任务可通过 `FFPROBE_UNAVAILABLE` 识别。恢复工具后可重试原任务或提交新扫描，同一份文件会重新探测。若 FFprobe 报告结构化 I/O 错误，扫描会记录 `PROBE_IO_RETRY` 并继续处理其他文件。此类结构化输入错误每轮尝试一次，后续由文件提示、周期核对或手动扫描复查。探测超时按扫描任务退避策略处理。

探测期间若目录成员或源快照变化，事务回滚该书目候选，现行版本保留。根覆盖异常可用 `COVERAGE_INTERRUPTED` 识别。临时失去侧边文件读取权限时，任务及已有位置保留 `SIDECAR_UNREADABLE` 诊断，书目沿用上次已确认的投影。恢复权限后重扫会清除诊断。完整重扫确认侧边文件确实缺席时，正常按字段优先级回退。可使用手动重试或现有文件通知和周期核对复查。

新文件等待写入稳定时，完整覆盖的可信根保持在线。待稳定、可重试和稳定损坏的文件在 [迁移 0006](../migrations/0006_scan_file_diagnostics.sql) 的 `scan_runs.file_diagnostics` 按根内相对路径记录。尚未核实身份的新文件等待后续发布。存在身份未决的输入时，可信根暂缓确认旧位置缺失，已验证书目保持可读。

[迁移 0007](../migrations/0007_scan_source_file_keys.sql) 为可信根的书目位置增加文件身份记录。原成员均留在同一分组时，增轨与轨序变更可独立于根内其他待复查输入发布。硬链接参与原位置核对，每个扫描到的音轨占用一个成员名额。跨位置自动移动仍要求每条音轨只有一个硬链接。首次扫描可用旧轨道路径或唯一已验证字节恢复原键顺序，再核对旧移动指纹。旧版留下的已认领位置即使没有身份记录，根内存在未决来源时也保留原位置和版本，待后续扫描裁决。安全补填首份身份记录时沿用原书目修订、媒体版本和位置历史。

书架按加入时间与条目 ID 递增，任务列表按提交时间与任务 ID 递减。每页重新过滤当前授权。新版书架、任务游标携带时间边界，保留翻页期间退出筛选结果的边界。升级前取得的旧格式游标需从第一页重新查询。

扫描和探测默认每个 worker 一条执行通道，任务队列、每根枚举、每书轨章、单文件、媒体进程时长与输出及封面大小均有上限。配置和范围见 [环境样例](stage2.env.example)。NAS 的移动与挂载身份、生产规模和 SLO 需要在目标环境测量。进程强杀或数据库断开后的接管按[扫描任务恢复流程](#扫描任务部署和恢复)执行。

已领取扫描的数据库操作在同一 worker 连接池中排队，单次取连接最长等待 `AB_DB_ACQUIRE_MS + AB_DB_STATEMENT_MS`，覆盖一个后台 SQL 完成和原取连接时限。API、就绪检查和 worker 注册心跳使用 `AB_DB_ACQUIRE_MS`。取消轮询、续租和领取使用扫描池预算，续租另受到当次租期约束。数据库连接数、语句和锁等待上限沿用现有配置。

## 直接播放、升级与音轨存储

先停止旧 API 和 worker，应用迁移 0008 并重跑 [grants.sql](grants.sql)，创建 `$AB_MEDIA_DIR/tracks`，再启动新 API 和 worker。新版探针检查迁移账本、分角色数据库权限及音轨目录。worker 独占音轨目录写权限，API 查文件属性，Nginx 读取字节。给 Nginx 使用专用系统账号及组，渲染配置时通过 `--worker-user` 指定，生产环境避免和其他服务共享该用户组。渲染器在 `--state` 下建立受限的 `track-proxy` 目录，用 Unix 套接字连接 Nginx 的静态发送位置。Nginx 流连接与控制 API 分开限额，`--media-connections` 默认 64。worker 连接上限覆盖每路控制连接最多两个描述符、每路媒体连接最多三个描述符及保留量。

由书库管理者每库提交一次扫描。每个有效旧探测记录在首次遇到当前文件时补探实际选定流的封装和编解码信息，成功后使用新版缓存。稳定坏文件的 v2 负面结果仍可重用。扫描按现有文件计数、最大文件大小、稳定期及探测时限运行，无需在迁移事务里读取媒体。补齐只登记内容能力及发布副本。它不更改原文件、账本 0001–0007、原书目 ID、已存在版本、轨道或书架。历史版本的源字节如果已在升级前替换，需恢复匹配原摘要的文件并扫描才有可服务的副本。重试扫描时验证已有的内容地址，配额不足或暂时无法访问媒体目录时可在恢复条件后重试。

直放副本的容量约为所有唯一且可直接服务的完整对象长度之和，另预留文件系统实际块和元数据、封面及空闲空间。媒体副本独立于只读扫描根。已验证副本按摘要和长度去重，扫描路径、原地覆盖和重排均与已发布 inode 分离。每次复制使用一份受限临时文件，并将其长度纳入新增对象预算。默认配额为 `AB_TRACK_STORE_MIB=65536` 与 `AB_TRACK_STORE_OBJECTS=100000`。同一目录下所有 worker 须使用相同预算并共享支持 `flock`、原子重命名和 `fsync` 的本地文件系统。锁内增量更新配额账本，初次建立或恢复未完成发布时对账一次。配置容量用尽时已有对象继续按权限发送，新增对象等待扩容和复扫。读取 `track_snapshot_unavailable`、`track_snapshot_timeout` 和 `track_quota_reconciled` 观察 publish 结果。部分轨道缺副本的书返回 `MEDIA_UNAVAILABLE`。

运维恢复或维护派生卷时，停止 worker，用受信任的备份恢复文件，将 `.quota.json` 移出音轨目录，然后启动 worker 并提交一次扫描。下一次发布对账。保留历史字节需要同时备份数据库和音轨卷。仅恢复扫描根无法还原已替换的旧音轨。已知旧对象丢失时媒体请求返回 410，旧 URL 仍指向原表示。API 在请求中核验当前用户、设备、书目及表示。它用资源身份与内容摘要派生强 ETag，经条件判断后发送规范化范围给 Nginx。传输期间无数据库连接借用。已放行的传输可结束或取消，新请求逐次重验。

浏览器通过同源会话、受信 App 通过 mTLS 和设备令牌建立播放会话。服务结合音轨、客户端能力和资源预算选择直接播放、重封装或转码。位置冲突保留双方进度，客户端可在同步期限内继续提交待确认事件。公开 Web 入口只提供书目、进度及获授权的附件下载。

## 扫描任务部署和恢复

升级到 0009 前先停止全部 v8 API 和 worker，确认旧 worker 的 FFprobe 和包装器后代已退出。由迁移角色检查遗留的 `running` 与 `cancel_requested` 行。若仍有在途行，新迁移会拒绝执行。只有取得进程清理证据后，数据库所有者才在隔离维护期间执行 `ALTER DATABASE audiobook SET ab.scan_v8_drained='on'`。用上文迁移入口执行 `audiobook-api migrate`，完成后立即执行 `ALTER DATABASE audiobook RESET ab.scan_v8_drained`，再重跑授权脚本。准备旧版库时，授权脚本按表存在情况跳过 0009 的表和列。应用 0009 后先应用授权，再启动新服务。v8 的排队项保持排队。已验证排空的运行项以原任务 ID 进入待重试，挂起的取消项转为已取消。两者原代次留在尝试表，证据为 `v8_operator_drain`。历史终态、提交收据、书目、媒体版本、续播坐标及其原字节继续保留。历史终态缺少独立的进程证据时，`processes_reaped` 为 false。任务列表按提交时间和 ID 翻页，旧列表游标从第一页重新读取。

升级到 [0010](../migrations/0010_scan_object_claims.sql) 前同样停止全部旧 API 和 worker，确认旧扫描进程和探测子树已退出，再迁移并重跑授权。直接从 v8 升级时按序应用后续迁移。新 worker 首次打开派生卷时，按每批至多 256 个对象核对此前落盘的内容地址，保留所有历史媒体引用和仍有执行归属的字节。目录完成标记仅在完整对账后写入，中途退出时重启续做。此处核对的是派生卷，扫描根保持只读。

应用 [0011](../migrations/0011_split_playback_progress.sql) 前排空并停止旧服务。迁移事务将每个会话原有的分支序号、基础修订、末位置及冲突 ID 复制到 `playback_branch_progress`，然后移除旧列。重跑授权后启动新服务。播放目标、会话 ID、媒体版本、收据和历史仍可按原标识访问。控制与进度使用独立行锁，进度依然在 PostgreSQL 同步提交成功后返回持久收据。

按请求 ID 关联 API 日志 `playback_create_timings`、`progress_commit_timings` 与常规 `request`、边缘访问记录。会话创建日志分别包含连接获取、认证、收据查询、时间轴与轨道检查、书目锁、插入和提交耗时。进度日志单列同步提交耗时，便于区分此前的 API 处理和持久化等待。

同一数据库默认有两个活动槽与 64 个延迟重试名额。库所有者在 worker 全部排空后可修改 `scan_limits.active_slots` 和 `scan_limits.delayed_retries`。每槽最多一个尝试和一个受监督的探测树，每库同时最多一个尝试。手工提交的 `priority` 默认为 50，范围 0–100。周期核对优先级为 10，已就绪的同优先级任务按就绪时间及 ID 排序。手工队列由 `AB_SCAN_QUEUE` 限制，相关 API 和 worker 配置用同一值。队列满返回带 `Retry-After` 和 `details.reason=scan_queue` 的 503。延迟重试用独立名额，满时该次失败停在终态，尝试记录 `retry_capacity`。现有工作清空后恢复接收。

默认每任务最多三个尝试，租期 12 秒，约每三分之一租期续一次。租期用 PostgreSQL 时间核验，探测子树另受本机单调时钟约束。临时数据库、探测工具、超时、离线根和对象存储故障用 500 ms 起步指数退避，单次等待最高 60 秒。稳定坏文件仍保留文件级诊断，结构化且可能来自坏容器的 I/O 错误继续按文件复查。手工重试新建任务并沿用优先级。SIGTERM 标记排空。待领事务在取得锁后和提交前均检查排空标记。已提交的尝试清理探测树后将仍需执行的工作交回延迟队列。已接受的取消在同一结算事务中优先。取消落库前已确认的单书事务继续可见。因租期或数据库故障未能结算的任务由正常 worker 在租期到期并取得进程回收证据后接管。

此版 worker 使用同一 Linux 主机、同一服务账户、同一受控的本地派生媒体目录。保护 `tracks/.probe-slots` 及其固定槽文件，不移动、替换或给其他应用写权限。数据库记录其存储标识。副本文件系统需支持 `flock`、硬链接、原子重命名和 `fsync`。FFprobe 包装器须受部署方控制。独立监督进程在控制套接字关闭、租期到期、取消或探测超时时停止进程树，先发 SIGTERM，默认宽限 200 ms，之后用 SIGKILL。监督进程等待内核回收所有子进程和被接管后代，清除槽内活动标记后释放锁。旧 worker 恢复时，数据库按任务、代次、租期和当前状态校验写入。回收依据槽锁和清理标记，数据库结束时间本身没有进程证据。

进程管理器需保留 supervisor 自行清理的时间，并在服务控制组设置适合机器的 CPU、内存、任务和 I/O 上限。独立 supervisor 被强杀或内核有不可中断 I/O 时，槽会保持占用。先排空 worker，在相同机器和控制组核查进程树、打开文件和目标槽，再恢复卷或手工清除相应槽文件的单字节活动标记为 `0`。重新启动 worker 后检查尝试与就绪状态。恢复到替代卷时，先确认旧服务全部排空，再由维护角色清空 `scan_limits.storage_id` 以绑定新卷。

音轨和封面分开记增量账，分别有字节和对象上限。单目录写入锁最多允许一个临时副本，临时位置携带任务与代次。副本完整校验、同步落盘后才安装到不可覆盖的内容地址。安装或复用尚无媒体引用的对象前，worker 在同一卷锁下登记执行代次。回收以 PostgreSQL 的历史媒体引用与全部同摘要未结算尝试为依据。仅在两者均缺席时删除完整对象并释放配额。对象和配额账本落盘后才删除归属记录。工作节点回收时也在锁内清理孤儿临时文件。逻辑配额报告 `TRACK_SPACE_EXHAUSTED` 或 `COVER_SPACE_EXHAUSTED`。写入或同步返回 ENOSPC 时报告 `TRACK_WRITE_ENOSPC` 或 `COVER_WRITE_ENOSPC`。扩容后等待本任务退避重试，或在终态后手工重试。

处于就绪循环的 worker 至少间隔两秒再次尝试回收。前一台 worker 在已结算、未清理时退出，存活 worker 可在下一次巡检释放孤儿额度。安装遇到逻辑额度不足时，在当前卷锁及复制截止时间内为该目录再核对一次并重新计算配额。可回收空间足够时，本次尝试继续安装。重试额度仍用于真正的容量不足和 I/O 故障。

API、worker 同时保留各自的有界 SQLx 池。每实例 worker 仅扫描一项，数据库登录角色的连接总上限覆盖所有实例的池。worker 的回环 `/metrics` 暴露队列深度、最老年龄、就绪等待、执行时间、续租、失租、重试、工作量和在途探测监督进程。每次抓取对队列做一次实时数据库快照，单个 worker 同时允许一次查询，取池与查询共用 250 ms 上限。池忙或快照不可用时返回 503。API 的受授权 `/metrics` 继续提供请求及池等待指标。状态变化日志包含 `job_id` 和 `generation`。Linux 控制组、主机或文件系统指标由部署监控采集。

## 转码、预生成与派生存储

升级前排空 v11 或 v12 API 和 worker。迁移至 0013 并重跑 [角色授权](grants.sql)，再发布使用同一 checkout 的 API、worker、Web 与 Nginx 配置。创建派生存储目录，使 worker 能写入且 Nginx 能读取已发布对象。API 读取公开对象的文件属性。保留现有卷的存储标识。源对象仍位于 `tracks`，清理派生缓存只处理 `derived`。迁移保留既有作业、收据和 MP4 表示，同时将未经过解码验证的 v12 HLS 快照退出缓存。旧快照 URL 返回 410，播放客户端可重新选位来生成经过验证的表示。退休文件由正常缓存回收处理。

```bash
install -d -o audiobook-worker -g audiobook-worker -m 0755 "$AB_MEDIA_DIR/derived"
install -d -o audiobook-worker -g audiobook-worker -m 0755 "$AB_MEDIA_DIR/derived/objects"
install -d -o audiobook-worker -g audiobook-worker -m 0700 "$AB_MEDIA_DIR/derived/staging"
"$CARGO_TARGET_DIR/release/audiobook-api" migrate
psql -v ON_ERROR_STOP=1 -v api_role=ab_api -v worker_role=ab_worker -f deploy/grants.sql
```

FFmpeg 使用受控的绝对路径。确认该版本支持 AAC-LC 编解码、MP4 和 fMP4 HLS。API 与所有 worker 必须使用相同的 FFmpeg 可执行文件和 `AB_TRANSCODE_TOOLCHAIN_REVISION`。升级影响编码字节的动态库或改变包装器行为时递增该修订。改动会产生新缓存键。v11 已入库的非直放音轨应从原书库再执行一次扫描，以安装内容寻址源副本。ADTS 跳过有效 ID3 标签后按音频帧及采样率计时。已由 v13 扫描的旧 ADTS 也需重扫。有时长差异的现行版本会更新为使用实测时长的新版本，新建的同字节书目也使用实测时长。旧会话、进度及书签仍保留原版本坐标。无法可靠映射的续听要为新版本指定位置。

书库管理者可提交 `prebuild`，`aac-mp4` 生成完整逐轨 MP4，输入为 AAC 时复制流，其余转为 64 kb/s、48 kHz、单声道 AAC-LC。`aac-hls` 准备第一轨第一个 HLS 窗口。即时任务由播放选择提交。运维用户可提交 `cleanup`，通过 `orphan_attempts` 回收已结算暂存，通过 `derived_cache` 同时回收超过保留期且无有效引用的产物。任务查询、取消和新建重试通过现有作业接口。

每个 worker 实例各可同时处理一个扫描、一个即时生成和一个批量作业。同一卷的协调槽分别在数据库限制与环境变量中配置。槽位预算大于单实例能力时启动多个 worker，并同步调整数据库角色的连接预算。即时和批量队列分别设置上限。试运行默认 30 秒窗口、约 2 秒分片、单进程 FFmpeg 截止 120 秒、单次尝试 512 MiB、派生层 4 GiB 和 32,768 个文件、保留 7 天。见 [环境变量样例](stage2.env.example)。以上是可调整的试运行值。使用控制组约束 CPU、内存、进程和 I/O。

实时槽空闲时优先领取仍被有效读者选中的按需作业。同组保留原优先级及就绪顺序。已经领取的尝试沿用租约和取消规则，等待中的零引用作业可在当前需求后填充缓存。

完整产物校验解码、封装、时长和章节并同步落盘后提交。HLS 用独立窗口和不可变分片。清单只列出已关闭、通过结构校验且能解码出预期样本数的资源。每个正在生成的 HLS 窗口最多并发一个单线程校验进程，编解码进程都由代次租约和独立进程槽监督。坏片会使任务失败，已发布的健康前缀继续对原有授权引用可读。浏览器按选位描述续接窗口，通过原生 HLS 或 Media Source Extensions 播放。每次媒体请求都核验当前设备、书库权及所选派生目标。回收先撤销可见性并延迟至少 30 秒再断开文件名，使已经授权的 Nginx 发送可持有文件描述符。清单过时快照也使用同样的交接期。会话、预生成和源对象使用独立生命周期。

派生卷恢复时需配对数据库、`derived/objects` 与仍有尝试记录的 `derived/staging`。若只恢复数据库和源对象，先排空 worker，再在维护窗口退休所有派生输出，由新会话生成新表示。缺失旧文件返回 410。配额压力或 ENOSPC 后可扩容，等待有界退避或重试终止任务。运行手册第 5 节的独立监督进程及脏槽恢复同样适用于 FFmpeg。派生作业的数据库槽位为 33–96，配对的解码槽位编号加 64。恢复 HLS 作业前需取得这两个槽位的进程清理证据。回环 `/metrics` 提供 `ab_derived_jobs`、`ab_derived_cache`，任务日志包含生成进程、快照覆盖、缓存复用、拒绝及回收。
