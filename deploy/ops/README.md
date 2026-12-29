# Audnext 单机发布与恢复

## 制品与布局

常规安装请使用[根目录的 Docker Compose 方案](../docker/README.md)。本指南介绍 Debian 13 amd64 上的原生发行包和独立维护的离线镜像。打包脚本位于源码仓库的 `deploy/release/`，运维工具位于 `deploy/ops/`。

在干净的 Git 提交中执行 `bash deploy/release/build.sh /绝对路径/新目录 native`。输出目录须尚未创建。脚本根据提交内容收集数据库迁移、配置、文档及运维工具。

| 模式 | 产物与输入 |
| --- | --- |
| `native` | 原生程序、Web、迁移与配套文件，生成 `release.tar.gz` 和 `release.sha256`。按[单机部署指南](../README.md)安装。 |
| `image` | 额外从固定 Debian 快照下载并校验运行依赖，使用 `deploy/release/images.env` 指定的基础镜像打包单架构 Docker 镜像。 |
| `v2` | 生成完整的发行清单、原生安装包、应用和 PostgreSQL 镜像。需要脚本中固定摘要的本地镜像、`AB_RELEASE_MEDIA_DEB` 媒体包，以及由 `AB_RELEASE_PREVIOUS` 和 `AB_RELEASE_PREVIOUS_ID` 指定的上一版发行目录和标识。 |

下文的 `release-manifest.py` 和 `ab` 命令使用 `v2` 发行根目录 `RELEASE`、本机配置 `OPS_ENV` 和实例的 Compose 项目名 `PROJECT`。先核对随发行包提供的清单摘要。清单按 SQLx 版本保存 SHA-384 校验和。新版工具按段读取 [schema.sql](../../migrations/schema.sql)，也能验证 v0.1.0 及更早发行包内的独立迁移文件。仍支持旧包的 `deploy/stage8/` 目录，兼容的旧迁移版本为 0027 至 0031、0034 和 0036 至[当前迁移版本](../../migrations/schema.sql)。更新本机脚本路径或 systemd 环境文件时，请使用新版的 `deploy/ops/`。

```bash
release_tool="$RELEASE/release/deploy/ops/release-manifest.py"
python3 -B "$release_tool" verify "$RELEASE"
ab() { python3 -B "$release_tool" compose "$RELEASE" "$1" --env-file "$OPS_ENV" --project "$PROJECT" "${@:2}"; }
ab load
ab config
```

正式入口从清单取得并核对两个镜像的身份，合并主配置和账号挂载。默认 Linux CFS 周期下，各常驻服务的 CPU 额度至少为 0.01，内存至少为 6 MiB。按实际工作负载填写运行预算。[配置样例](ops.env.example)

[原生部署](../README.md) 提供数据库角色、授权、注册扫描根、探针与保留期详细约定。容器部署使用 Linux host network 拓扑，PG、API、worker 绑定回环。Nginx 提供公开 Web HTTPS 入口，可启用独立的 App mTLS 端口。用 [ops.env.example](ops.env.example) 和 [应用环境样例](../service.env.example) 创建部署配置。使用短的绝对路径，Nginx Unix socket 路径有长度限制。以下值由运维填写。

| 参数 | 配置位置与约束 |
| --- | --- |
| 发布 SHA、Docker 项目名、数据、配置、秘密路径 | `ops.env`。确保不同实例端口及目录独立。容器采用 `linux/amd64`。 |
| TLS 主机、监听、证书与私钥 | `EDGE_NAME`、`EDGE_LISTEN` 和 `AB_PUBLIC_ORIGIN` 一致。将服务器证书和密钥写入 `AB_CONFIG_ROOT/tls-cert.pem`、`AB_SECRET_ROOT/tls-key.pem`。 |
| PostgreSQL 持久卷和三类 DSN | `AB_DATA_ROOT/pg`、`AB_PG_PORT`，持久配置 [postgresql.conf](../postgresql.conf)。`pg-admin` 文件只供镜像初次引导，所有者为镜像 `postgres` UID。给 `api-dsn`、`worker-dsn`、`migration-dsn` 分别设置 UID 18001、18002、18003 和 0400。每个进程只挂载所需凭据。 |
| 原始书库与媒体卷 | `AB_DATA_ROOT/library` 只读挂载到 `/srv/audiobook/library`，创建权限 0444 的根 UUID 标记。`AB_DATA_ROOT/media` 挂载到 `/srv/audiobook/media`。`tracks`、`covers`、`derived/objects` 和 `derived/staging` 由 UID 18002/GID 18001 写入。前三个供服务读取和遍历，暂存目录 0700。默认开启缩略图预生成，`thumbnails` 子目录可放在同一块盘，由同一 worker 写入，API 只读。模型要求本地 Linux 文件系统的锁、硬链接、原子重命名和同步落盘。 |
| 库连接、鉴权与 API 资源 | `AB_DB_*`、实例数、角色连接上限、`AB_HTTP_*`、凭据期限、密码任务、健康与排空参数。所有池和预留总和须落在数据库容量内。 |
| 分发资源 | `EDGE_*`、`AB_RETRY_AFTER_SECONDS`。Nginx 请求体必须与 API 一致，上游超时须覆盖 API 截止时间，控制和媒体连接共用实际描述符预算。 |
| 扫描与媒体预算 | `AB_SCAN_*`、`scan_limits`、`AB_TRACK_STORE_*` 和 `AB_COVER_STORE_*`。确认探测工具与安装路径，磁盘留出备份和版本增长余量。 |
| 转码、缓存和进程资源 | `AB_TRANSCODE_*`、`AB_FFMPEG`，编码依赖变化时更新工具链修订。`ops.env` 给各容器的 CPU、内存预算，[Compose](compose.yaml) 限制任务数、描述符和退出时间。按实测调整。 |
| 监控 | 回环 API 和 worker 入口、CA、专用运维访问凭据、独立 PostgreSQL 监控登录、网络接口、磁盘设备名、日志和 PID 文件。监控令牌与 DSN 文件通过秘密管理器更新。 |

私有媒体工具从签名的 Debian FFmpeg 源包构建。镜像层使用固定基础镜像和媒体包摘要，工作进程通过 `/usr/bin/ffmpeg`、`/usr/bin/ffprobe` 调用回补工具。原生部署从同一个包取得工具，将 `AB_FFMPEG` 与 `AB_FFPROBE` 指向解包目录中 `opt/audiobook-ffmpeg/bin` 的绝对路径，并用包 SHA-256 设定 `AB_TRANSCODE_TOOLCHAIN_REVISION`。在源码目录 `deploy/release/` 中，`build-ffmpeg-backport.sh` 构建媒体包，`backport-media-image.py` 将包安装到指定镜像。

Web 构建在 `/` 和 `/app/` 提供同一个应用。部署前核对 `web-build.json`、入口引用的版本化 JS 与 CSS，以及对应的 `shell.json`。Nginx 对入口和 `/sw.js` 使用重新验证缓存，带版本哈希的资源使用长期缓存。只对静态文本启用 gzip，音频保留字节范围请求。升级时为已打开的页面保留上一版的静态资源和原 shell 清单，排除版本目录的 `sw.js`。根目录的 `/sw.js` 负责注销旧注册并清理旧离线媒体。网页构建步骤见源码仓库的 `web/README.md`。

## App 播放入口与下载组

网页和官方客户端通过公开 HTTPS 入口登录并播放书库音频。播放会话与媒体请求校验登录身份和书库权限。使用设备 Bearer 播放时，客户端通过独立端口同时提交设备证书和访问令牌。下载组成员可从公开端口下载其有权读取的书库文件，响应以附件发送。

1. 在运维 PKI 建立只签发 App 设备证书的独立 CA。面向已核准设备签发短期、逐设备且具备客户端认证用途的证书。设备产生并保护自己的私钥，App 通过平台密钥存储使用。发布包只带连接配置和代码。边缘部署只需要客户端 CA 链和证书链上各签发 CA 的有效 CRL（初期可为空名单）。遗失设备时吊销证书并更新 CRL，通过 `nginx -t` 后重载边缘，等待旧连接排空。日常监控 CRL 的到期时间。
2. 选用同一 TLS 主机名的另一端口，例如 `8444`，在 App 端口终结客户端 TLS。若有上游负载均衡，将 App 端口按 TCP 透传至 Nginx。API 回环端口继续服务公开入口，App 代理使用 API 创建的私有 Unix socket。避免把此 socket 用作通用反代上游。
3. Compose 用宿主 root 私有目录保护挂载。下例使用镜像 API UID `18001` 和 Nginx worker GID `33`。生产用系统启动时的目录预配机制重建运行目录。将公开的 `ca.pem` 与 `crl.pem` 写入 `AB_APP_TRUST_DIR_HOST`，由运维专用身份管理，提供给容器只读访问。

~~~bash
install -d -o root -g root -m 0700 /run/audiobook-app-private
install -d -o 18001 -g 33 -m 2750 /run/audiobook-app-private/socket
# 在 OPS_ENV 中设置 EDGE_APP_LISTEN、AB_APP_SOCKET_DIR_HOST 和 AB_APP_TRUST_DIR_HOST。
ab config --app
ab up --app
~~~

原生部署创建 API 用户所有、Nginx worker 专用组可遍历的 `2750` 目录。将该目录设为 API 环境 `AB_APP_SOCKET_DIR`。在标准 `render-nginx.py` 调用追加 ` --app-listen 0.0.0.0:8444 --app-ca /etc/audiobook/app/ca.pem --app-crl /etc/audiobook/app/crl.pem --app-socket-dir /run/audiobook-app`。API 在目录下创建 `0660` 的 `app.sock`。可用 [Linux 参考客户端](../../clients/offline/README.md) 验收账户、证书与下载路径。原生及 Compose 的下载都需要 API 读取 Nginx 完成日志，且能看到 Nginx worker PID。

升级到迁移 0030 前先备份并排空旧 API 与边缘。完成迁移、重跑 `grants.sql` 并检查就绪后，启动同一版本的 API 和边缘。迁移保留账号、设备、读权和播放权，清空旧下载授权来源及续传占额。部署后由管理员按书库重新分配下载组。撤销组资格或书库读权会使后续下载请求失败。已经发送的字节和正在排空的响应无法被追回。若沿用旧 Web origin，需同时发布新版 Service Worker 接管和清理旧离线媒体。断网期间，服务器无法触达之前保存在设备里的副本。

使用随包工具的 `install-native` 将验证后的完整发行安装到独立目录。

## 从空库安装

更新离线镜像时，使用源码仓库中 `deploy/release/package-overlays.py` 的 `--bundle` 提供离线签名软件包，使用 `--application-base` 和 `--postgres-base` 指定本地基础镜像摘要。工具核对 Debian `InRelease`、对应 `Packages.xz`、包摘要与控制字段，只更新已存在的软件包并输出 `candidate-images.env` 及版本差异。复验用该文件中的 `AB_IMAGE` 和 `POSTGRES_IMAGE` 摘要。

准备空 `pg` 目录、`edge` 状态目录和上述挂载点，应用配置 `AB_MEDIA_DIR=/srv/audiobook/media`。把 `postgresql.conf` 复制到 `AB_CONFIG_ROOT`。对三个 DSN 使用不同登录和密码。连接串可使用同机 `sslmode=disable`，数据库跨主机时用受信证书校验。

```bash
ab db
```

按[角色初始化](../README.md#postgresql-初始化授权和升级)在运行的 PG 中创建 `ab_owner`、`ab_api`、`ab_worker`，使用交互式密码注入并撤销公共权限。初始化和升级的维护角色连接设置使用 PG 环境变量及受限 `PGPASSFILE`，SQLx 入口读取独立 `migration-dsn`。

```bash
ab migrate
# 以 ab_owner 连接上述专用库，变量来自运维环境。
psql -v ON_ERROR_STOP=1 -v api_role=ab_api -v worker_role=ab_worker -f "$RELEASE/release/deploy/grants.sql"
read -r -s -p '设置管理员密码（至少 12 个字符）' admin_password
printf '\n'
printf '%s\n' "$admin_password" | ab admin --api-command bootstrap-user admin --operator
unset admin_password
ab up
```

登录后在管理后台新建书库并绑定目录。若已创建书库并分配权限，也可用 `ab admin --api-command register-root "$LIBRARY_ID" /srv/audiobook/library` 登记整个挂载。相同迁移、授权和根注册可重跑。HTTPS API `/healthz`、`/readyz` 和回环 worker `/readyz` 均应通过，随后用读者真实登录、扫描、按 Range 读媒体。升级执行文件必须与 Web 和 Nginx 配置来自同一发布。保留 nginx-access 和服务结构化日志，以 `request_id`、`job_id`、`generation` 和播放会话标识关联。

## 切换与回退

- 同一迁移账本和兼容配置下，可先把新 API 放到另一回环端口，使两版本各自就绪，再切边缘并排空旧 API。合计数据库角色额度要覆盖两 API 池。同卷 worker 使用一致的槽及编码预算。
- 迁移账本变化时安排维护窗口。停止入口新接入，停止 worker 领新任务并验证子进程回收，排空 API，制作带媒体的备份。执行新 `migrate`，再应用授权。待新 API 与 worker 均就绪，再打开入口。
- 同账本应用回退时切回随包配置与 Web，重新查就绪、旧会话、媒体 Range、收据和写入。跨不兼容账本时，把与目标版本绑定的备份恢复到全新 PG 与新卷，验证后切服务指向。原环境保留回退点以后的业务写入，按业务确认处置差异。

## 一致备份、导入和恢复

当前保障范围是**写入停机窗口的逻辑恢复点**。停用入口写入，排空 API 和 worker，停止包括监控在内的额外数据库连接，暂停外部媒体编辑。检查所有 `running` 和 `cancel_requested` 作业并确认证据，封存有残留进程的媒体卷前先完成回收。维护工具检查数据库会话、工作状态、扫描根 UUID/设备/inode、媒体存储绑定和引用对象的长度及 SHA-256。Pg 继续运行以供 `pg_dump`。记录的数据库时钟和 WAL 写入坐标用于识别冻结点，本保障不包含 WAL 连续归档和 PITR。

```bash
export AB_PG_BIN=/usr/lib/postgresql/17/bin
# PGHOST、PGPORT、PGUSER、PGDATABASE、PGPASSFILE 指向已排空的源库。
python3 "$RELEASE/release/deploy/ops/backup.py" backup --quiesced \
  --release-manifest "$RELEASE/release-manifest.json" --layout compose \
  --media "$DATA/media" --config "$CONFIG" --secrets "$SECRETS" --output "$BUNDLE" \
  --root-from /srv/audiobook/library --root-on-host "$DATA/library"
python3 "$RELEASE/release/deploy/ops/backup.py" verify "$BUNDLE"
```

原生部署用 `--layout native`，当原始目录的路径与维护进程看到的一致时，省略 `--root-from` 和 `--root-on-host`。工具面向信用边界内的备份源和本地 POSIX 文件。源根和媒体不得包含符号链接或特殊文件。备份根为 0700，包含数据库及真实密码与密钥，只保存在经过加密、权限隔离的存储中，同时保护完整性清单和恢复解密凭据。源数据也包含旧版本的 `tracks`、`covers` 和已发布 `derived` 字节，不能从当前扫描文件推导旧媒体。逻辑恢复包保留业务表、原始根和整个派生卷，重新生成本地槽身份和轨道/封面配额账本。

新版清单使用格式 2，按源文件的设备和 inode 记录备份范围内的硬链接。恢复时使用独立卷上的新 inode 重建相同组，字节相同的独立文件各自保留。校验同时检查链接成员、文件摘要及长度。范围外的链接路径留在源端，备份和恢复卷只包含已纳入的成员。传输备份时使用保留硬链接的归档或复制方式。格式 1 继续可导入，其链接关系取决于旧包内已保存的独立文件。需要原始链接拓扑时从源卷重新制作格式 2 备份。

原件目标卷无法建立硬链接时，在独立暂存卷保链恢复，停写后按逐路径审核计划生成派生恢复点。将无链接原件卷与支持链接的可写媒体卷分别挂接，按同一套书目、权限和媒体复核签收。[分卷恢复步骤与空间账](no-hardlink-restore.md)

1. 新建独立 PostgreSQL 17、空专用库和三个角色。业务先保持关闭。准备足够空间和新的备份输出路径，避免与原媒体共享存储路径。将维护 PG 连接切至目标空库，以目标数据库所有者运行 `backup.py restore "$BUNDLE" "$DEST" --release-manifest "$RELEASE/release-manifest.json"`。容器场景另传 `--runtime-root /srv/audiobook/library`，将目标的 `$DEST/roots` 挂为 `AB_DATA_ROOT/library`。将 `$DEST/media` 挂为目标媒体卷，保持复制后的根 inode。不同端口的目标环境重新生成 DSN 和 TLS 设置，可从受保护备份恢复原证书和必要密钥。
2. 恢复在复制前检查目标库中的数据库级用户对象和所有用户 schema，随后在持有导入互斥锁的事务中复核同一条件。已有对象的库会被拒绝，其中包括有声书账本、其他业务 schema、public 下的函数及大对象。停止其他客户端和 DDL 写入，保留预先配置的数据库登录角色和连接授权。工具先核对清单内的唯一物理文件字节是否能放入目标文件系统，再把解码的 SQL 写入目标目录中的私有临时文件。`--max-sql-bytes` 限制临时 SQL，默认 8 GiB，按恢复规模和隔离卷容量设置。目标数据卷须为文件系统元数据、清单内容和该临时文件留出空间，PG 数据卷另为数据库写入和 WAL 留出空间。展开完成后才在同一 PG 事务导入、更新根绝对路径、设备和 inode、递增代次并清空旧卷绑定。导入前失败和已确认的事务回滚均清理新复制的文件，连接异常导致提交状态不确定时保留新文件供核账。恢复后按实际 UID 调整挂载权限，并复核根目录权限，保留其 UUID 标记。暂时关闭 `trust_local_moves`，完整复扫后按运维确认重新启用。
3. 用与备份账本相容的发布执行 `migrate` 和 `grants.sql`。逻辑恢复时不导入源库的角色授权，恢复工具先收回受限函数的默认执行权，授权脚本再为 API 和 worker 分别授予所需权限。检查两个服务的 `/readyz`，确保都能访问数据库并通过权限校验。
4. 空卷首次启动重建槽 UUID。恢复旧 URL、下载或直放前核对媒体字节，再实际登录、对照权限、进度及书签、复扫并提交一次新业务写。保留的派生文件可继续按原 URL 授权，旧缓存退役及重新生成按[派生存储流程](../README.md#转码预生成与派生存储)。具备恢复目标后再按实际库规模、密钥交付及冷启动时间测生产 RPO/RTO。

### 0037 及以后版本的原件与目录映射

API 和 worker 使用相同的只读 `/srv/audiobook/library`。API 的 `AB_SCAN_BASE_DIR` 指向该挂载，管理员可选择互不重叠的子目录。使用子目录方案时，在任何根登记之前为挂载准备一次 UUID 标记，跳过上文登记整个挂载的 `register-root` 命令。在网页中预览并确认每个书库的目录。

[备份工具](backup.py) 在 0037 及以后版本仅复制仍在使用的扫描根。独立标记目录按 `roots/<root_id>` 保存，继承标记的子目录按 `roots/<marker>/<root_id>` 保存，恢复时同时重设路径和父标记位置。恢复后的 `roots` 也带有自己的 UUID 标记。只存在于文件系统、未绑定的目录不在这部分备份中，应另行保护。恢复到新卷后确认 API 和 worker 均有读取权限，执行 `grants.sql` 并检查两个服务的就绪状态。

## 监控与故障取证

[observe.py](observe.py) 从受保护的本地 API `/metrics` 和 worker 回环 `/metrics` 抓取可聚合直方图与计数器。应用路由、结果、业务操作和任务类型使用有限集合。采集 JSONL 自带单调时间、UTC、发布 ID、读值与告警变化。部署默认每 5 秒采样。现场启用独立读者探针时，仍由这一个采集器求值并通知接收端。媒体首播可同时使用服务端首次可播放 HLS 快照日志和 Chromium PCM。前者反映产物就绪，后者包括客户端调度、下载和解码。

```json
{
  "api": "http://127.0.0.1:8081", "worker": "http://127.0.0.1:8082",
  "ca": "/etc/audiobook/ca.pem", "token_file": "/run/audiobook-secrets/monitor-token",
  "pg_bin": "/usr/lib/postgresql/17/bin", "derived_queue": true,
  "media": "/srv/audiobook/data/media", "disk": "nvme0n1", "interface": "eth0", "https_port": 443,
  "pids": {"api": "/run/audiobook-api.pid", "worker": "/run/audiobook-worker.pid",
           "postgres": "/srv/audiobook/data/pg/postmaster.pid", "nginx": "/srv/audiobook/data/edge/nginx.pid"},
  "logs": {"api": "/var/log/audiobook-api.jsonl", "worker": "/var/log/audiobook-worker.jsonl",
           "edge": "/srv/audiobook/data/edge/nginx-access.jsonl"}
}
```

上述 PID 文件适用于原生服务的外层进程管理器。容器模式使用 `docker inspect` 的宿主机 `.State.Pid`，随服务重启刷新，日志用宿主机受控的 JSONL 投递路径。给采集账号读取相应目录和 `/proc` 的权限。数据库用一个连接额度低的专用 `ab_monitor` 登录，按需授予 `CONNECT`、`pg_read_all_stats`、`USAGE ON SCHEMA public` 和 `SELECT (kind,state,available_at) ON scan_jobs`。集群统计权限可看到活跃 SQL，采集器只记录聚合量。采集 PG 凭据通过 `PGPASSFILE` 或 `PGSERVICE` 注入。API 指标凭据以数据库维护角色运行 `audiobook-api metrics-token` 生成，到期前以受控方式原子替换。监控连接须计入 `AB_DB_RESERVED`。通过站点 TLS 读取这些本机专用路由时，保证采集器的连接从 edge 允许的回环地址入站。探针使用正常用户域名和正常 TLS 校验。

原生安装用 `install-native` 后的 `deploy/ops`。Compose 部署可直接用宿主已验证的发行载荷 `release/deploy/ops`，采集器连接 host network 的同一回环端口、宿主 PG 和挂载的 edge 日志。用实际 `AB_PG_PORT` 和 worker 探针端口填写配置。Compose 默认日志驱动可沿用已批准的 JSONL 投递，将 `docker compose logs --follow --no-log-prefix api` 的 API JSON 正文按服务落入受控文件；由已有日志管理器运行和轮换。使用 `--journal-logs` 的 Compose 可直接配置 `"logs"` 中的 `"api": {"journal":["CONTAINER_NAME=audiobook-api-1"]}` 并以实际容器名替换，worker 同理。原生 systemd 日志可用 `{"journal":["_SYSTEMD_UNIT=audiobook-api.service"],"namespace":"audiobook"}`，按实际 unit 和命名空间填写。edge 始终使用常规 Nginx 访问日志文件。采集用户只需要所选日志文件或 journal 的读权限，Docker socket 留给宿主部署账号。journal 每来源每轮最多读 1,024 条并记录超额缺测。用运行账号验证该 journal 的读取权限及匹配过滤结果。

```bash
python3 "$RELEASE/release/deploy/ops/observe.py" sample "$MONITOR_CONFIG" --interval 5 >> "$SAMPLES"
python3 "$RELEASE/release/deploy/ops/observe.py" replay "$SAMPLES"
```

| 信号 | 聚合来源及读法 |
| --- | --- |
| API 延迟、成功率、拒绝及池等待 | `ab_http_request_seconds`、`ab_http_requests_total`、`ab_http_waiting` 和 `ab_pg_acquire_seconds`。以计数器变化除窗口。Nginx 任一 `source_limit` 或 `site_limit` 为 `REJECTED` 时才计入 `edge_rejections_per_s`，每条日志最多计一次。其余 429/503 单列在 `non_limit_429_503`，按请求 ID 与 API 记录关联，区分应用准入拒绝、数据库池等待和代理错误。 |
| SQL/锁、PostgreSQL IO | `ab_pg_operation_seconds`、活跃锁等待数量及其查询年龄、`pg_stat_database`。共享缓冲命中、提交、读写累计时间、死锁和临时字节都可按窗口取差。锁等待查询年龄是定点代理，短锁可能错过一秒采样。 |
| 任务、扫描、派生缓存 | worker 的等待年龄、在途和 `ab_scan_work_total`。查看 `ab_scan_backlog{unit="paths"}` 了解待扫路径数，`inventories` 和 `entries` 分别统计待回收清单和这些清单原始的遍历项数。事件溢出可查 `ab_scan_events_total{event="watch_overflow"}`，PG 补齐 worker 停止时的队列年龄。`ab_derived_cache` 提供驻留量，结构化 `derived_*` 提供命中、合并及冷提交与第一次 HLS 快照之间的等待。首次已完成的 MP4 用实际客户端等待测量。 |
| 进程、主机、磁盘、网络 | `/proc` 的进程树、FD、RSS、CPU ticks、磁盘累计完成量及耗时、接口字节、HTTPS ESTABLISHED，以及 `statvfs` 剩余空间。短生命周期子进程可能落在采样间隙，共享 RSS 求和会重复计入共享页。设备名要对应数据卷。 |

[告警配置](alerts.json) 为代表环境的初始阈值与排查动作。就绪和队列连续异常才报警，实际触发最少跨两个采样点。PID 文件为空、卷目录暂时不可用或本地日志不可读时，采样继续，`missing` 标出缺失信号，持续缺失触发 `LocalTelemetryMissing`。卷空间缺失时 `media_free_fraction` 为 null。边缘日志不可读或区间被截断时拒绝速率为 null。未知采样停止计时，已有告警等有效恢复值解除。监控进程自身停机由其管理器观测。磁盘阈值为临时容量保护，速率和超时阈值按该机试验强度校准。日志截断和轮转期间可能丢失事件。原始 JSONL 中不包含监控凭据，归档需维持受控访问。

### 独立读者探针

1. 在正常站点创建专用普通读者及受控书库，只授予该书库的读和播放权限。选择已授权且版本稳定的小书及原轨。禁用该账号的管理、编辑、发布和下载权限。为探针分配单独的 App 证书和私钥，通过 App 端口登录一次，保存返回的 `device.device_id` 供探针复用同一设备，然后结束该客户端会话。账号凭据 JSON 只含 `username` 和 `password`，由秘密管理器写入普通文件，权限 `0400` 或 `0600`，仅探针账号读取。
2. 复制 [探针样例](probe.json.example)。填入 App HTTPS origin、站点 CA 或系统信任链、探针专用的 App 证书和私钥路径、授权书库和书目 ID、当前媒体版本和轨道 ID。书库查询的前 10 项须含指定书。必要时用 `catalog_query` 选择唯一书名。用经授权的原件独立计算 `stat -c %s "$TRACK"` 和 `head -c 4096 "$TRACK" | sha256sum`，填入总长和首段 SHA-256。改书、版本或字节时同步更新配置及期望。探针校验证书主机名及链，运行授权书库查询、目录、详情、版本和轨道核对，再校验 206、`Content-Range`、长度、SHA-256 和 App 媒体的 `Cache-Control: private, no-store`。请求 ID、各步单调时钟、固定错误分类及结果写入日志。Bearer、密码和响应正文留在进程内。
3. 复制 [采集配置](observe.json.example) 与 [环境样例](observe.env.example)。配置 `probe_result_file` 指向探针 `result_file`，缺测时间默认 40 秒。每轮探测默认 15 秒，可配置为 5 到 300 秒。单轮总超时默认 5 秒，最大 10 秒。访问令牌在内存缓存并刷新，默认每小时通过已注册设备重新登录，失败登录至少间隔 30 秒。探针独立执行和原子更新单份小型结果文件。要单独检查探针，可在已授权的部署窗口，以探针账号执行 `python3 -B "$PROGRAM" probe "$PROBE_CONFIG" --count 1`，使用独立且有写权限的结果路径以免和常驻服务争用。
4. 建立非登录系统账号 `audiobook-probe`、`audiobook-observe` 及各自同名组。探针运行目录 `/run/audiobook-probe` 为探针所有，`0750`。结果 `0640`，采集账号通过补充组获得只读权限。密码文件用探针账号的私有读取权限，采集账号的 metrics 凭据、`PGPASSFILE`、接收端凭据由采集账号私有读取。将 PG 连接设置放在 `/etc/audiobook/observe-pg.env`。目录应允许对应服务账号遍历，日志及记录仅开放所需读取权限。原生和 Compose 都可将随包 `systemd/audiobook-{probe,observe}.service` 安装到 `/etc/systemd/system/`，放置配置后执行 `systemctl daemon-reload` 和 `systemctl enable --now audiobook-probe.service audiobook-observe.service`。探针只依赖用户入口和自身目录，单独启动 `audiobook-probe.service` 即可观察。只部署已有采集时省略 `probe_result_file` 并启用采集服务。
5. 通知配置沿用 `alert_receiver` URL。生产使用批准的 HTTPS 接收端，可配置 `alert_receiver_ca` 及只读私有 `alert_receiver_token_file`。本地受控试验可用 HTTP 回环接收端。接受 HTTP 2xx 视为接收，超时、408、429 和 5xx 最多三试，每次总超时两秒，退避 250/500 ms。同一转换每次使用同一个 `Idempotency-Key`，接收端据此去重。队列最多 64 条，满载、最终失败和退出时限均有结构化记录。原始采样继续进行，`sample` 的 stderr 保存送达尝试与终态。进程重启后按新采样重新判定，已发事故需由接收端与工单核对。`replay` 只复算 JSONL 转换。

部署服务使用发行包既有 journald 保留限额。可将 `journald-retention.conf` 配置到 `/etc/systemd/journald@audiobook.conf.d/`，用 `journalctl --namespace=audiobook -u audiobook-probe -u audiobook-observe` 核对运行和送达。需要逐行重放时，将采集 stdout 输出到受限、按大小和期限轮换的 JSONL。journal 可能拆分较大的原始指标行。独立探针、采集进程、检测的服务和本地接收器都可能随宿主一起失联。同机结果的覆盖范围限该 Debian 宿主可运行期间。

### 告警处理

| 告警或现象 | 影响、排查和恢复 |
| --- | --- |
| `PgUnavailable`、API/worker 就绪 | 用 PG 监控连接、数据库日志和探针请求 ID 核对连通、池、迁移账本及授权。恢复前保护持久化提交。两次健康采样解除父事件。若子信号继续越线才升级通知，独立探针子事件须等恢复后新采样。 |
| `SiteRejected`、单账号额度 | 30 秒共享准入窗口内累计至少 3 次、占已完成 edge 请求至少 1%，并用独立探针请求 ID 对应 `site_limit`、`http_capacity` 或 `queue_timeout`。配置独立探针后共享告警由该规则负责，原 `EdgeRejections` 的计数与速率仍留在样本。`source_limit`、账号 429、缺测和无法归因的探针失败见 `site_admission.attribution`、`probe.cause` 和原计数。优先停止非必要流量，观察新探针恢复、队列及其他账号请求。 |
| `ProbeUnavailable`、`UserPathUnavailable` | 检查结果新鲜度、账号授权、样本版本、CA、用户入口和失败阶段。已确认的网络、TLS 或服务故障见 `UserPathUnavailable`。本地覆盖缺失及探针账号或配置问题见 `ProbeUnavailable`。验证登录、授权、目录、详情及有界 Range 后确认恢复。 |
| `MediaUnavailable`、`TranscodeCapacity` | `MEDIA_GONE` 和探针字节校验关联媒体版本和文件。从已验证原件恢复，执行该书的运维重试/定向复扫，再核对 206 和 SHA-256。`transcode_queue` 查实时入队和等待，先暂停批量再确认新入队和产物成功。 |
| `CertificateExpiring`、备份与恢复 | 检查用户入口叶证书和到期时间，续签后复核实际链。按 `backup_run_id` 查备份周期和可恢复点，对过期或失败的恢复检查执行隔离恢复及媒体对账。保留最近有效副本。 |

接收端用 `incident_id` 关联触发和恢复，采集 JSONL 保留抑制与源计数。短暂接收失败时检查各次尝试是否共享 `event_id`。最终失败时从本机保留日志确认转换和接收端状态。单机运行一个通知采集器，备份定时器继续通过现有状态文件供其观察。

## ABS 有声书数据合并

使用 `deploy/ops/abs-export.py` 和 `audiobook-api abs-import` 迁移 ABS 数据。准备显式书库、用户和只读媒体根映射，生成计划，再按批次确认实际写入。平台快照使用本目录的 `backup.py` 在空目标库恢复。[ABS 迁移操作说明](../../docs/abs-import.md)

## 配置邀请码密钥

在 `AB_SECRET_ROOT` 对应的受限宿主机目录内执行一次。已有文件时请保留。使用独立的随机密钥，所有 API 实例需读取同一个文件。

```bash
(umask 077; set -C; python3 -c 'import secrets; print(secrets.token_urlsafe(32))' > invite-key) &&
chown root:18001 invite-key && chmod 0440 invite-key
```

在发行工具 `compose` 命令中使用 `--invite-key`，API 将以只读方式挂载该文件。也可同时给出 `--smtp`。请将 `invite-key` 放入备份的密钥目录。现有读者手里的邀请码不依赖密钥，但未挂载或变更密钥将影响再次复制及未提交的注册验证码。[原生部署说明](../README.md#邀请码密钥)

## 配置邮件通知

为 API 和 worker 提供同一把独立的 SMTP 密钥。它用于保护数据库里的发信授权码。在 Compose 的 `AB_SECRET_ROOT` 目录下以管理员身份执行一次以下命令。已有密钥的站点请沿用原文件。

```bash
(umask 077; set -C; python3 -c 'import secrets; print(secrets.token_urlsafe(32))' > smtp-key) &&
chown root:18001 smtp-key && chmod 0440 smtp-key
```

为发行工具的 `compose` 命令加上 `--smtp`，API 和 worker 将以只读方式挂载这个文件。原生部署可为两个服务分别指定相同的 `AB_SMTP_KEY_FILE`。备份时将密钥放入受限的备份密钥目录，使用文件名 `smtp-key`。恢复服务时将原密钥连同数据库一起恢复。

管理员进入邮件设置，填写发件邮箱、SMTP 服务器与授权码并保存。端口 465 默认直接使用 TLS。用户名通常可以留空。用自己的收件地址发送测试邮件，确认收到后即可使用默认通知模板。
