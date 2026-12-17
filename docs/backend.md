# 后端验证指南

## 服务边界

| 入口 | 负责的工作 |
| --- | --- |
| `audiobook-api` | 处理原生与 Audiobookshelf 请求，校验用户、设备、书库权限和媒体范围，验证原文件身份后按需读取音频。迁移与维护命令使用独立连接。 |
| `audiobook-worker` | 在 PostgreSQL 中领取和续租任务，索引只读原件，按需生成 HLS 与 MP4，并执行账号和邮件任务。 |
| [PostgreSQL](../migrations/schema.sql) | 保存授权、书目版本、播放进度、回执和任务状态。两个进程各用自己的数据库角色与连接池。 |
| [Nginx](../deploy/nginx.conf.in) | 对外提供 HTTPS，转发 API 发出的原音频流，通过内部路径发送已授权的旧版对象与派生文件，记录下载完成状态。 |

排查书目差异时先区分当前书目与会话选中的媒体版本。重新扫描可能发布新版本，既有会话仍绑定旧时间轴。回执引用原版本，保存当时的会话字段和可变校验信息。重试仍检查访问权限和媒体可用性。

## 何时添加数据库迁移

只维护 [migrations/schema.sql](../migrations/schema.sql)。普通界面、业务逻辑和查询调整无需迁移。需要持久变更表、索引、视图、函数或已有数据时才追加一节。

- 同一轮开发中，还没发布、也没应用到需要保留的数据库的关联改动，尽量合在一节。必须分阶段上线或分开提交的改动可分节。
- 下一节从独立一行 `-- migration: 0061_short_name` 开始，替换为简短的小写英文名称。编号连续递增，使用 LF 换行，SQL 末尾保留换行。段标记只用于划分版本。
- 已发布或已部署的段保持原样，包括注释、空行和结尾换行。修正时追加新段。个人开发库已执行过仍在编辑的段时，使用新的临时库复测。
- 构建时会检查编号和已发布部分的摘要。发布含新迁移的版本前，核对旧段未改，运行下方测试，再将 `crates/platform/build.rs` 的 `PUBLISHED_THROUGH` 与 `PUBLISHED_SHA256` 更新为新的最后版本和 `sha256sum migrations/schema.sql` 的结果。重新构建并验证后发布。

部署使用 `audiobook-api migrate` 或 Compose 的 `migrate` 服务。详见[部署步骤](../deploy/README.md#升级到-0061)。

### 空库初始化与旧库升级

空库直接使用编译进 API 的 `crates/platform/queries/bootstrap_0049.sql`。它在同一事务内建立最终结构和初始数据，并按原始 SQLx 版本登记校验值。这些记录的 `execution_time` 为 0，代表由快照覆盖。新装成功时输出 `database_initialized`。已有迁移记录的库按原历史升级，指定 `migrate --through 47` 等早期目标时也走历史路径。后续追加的版本在两条路径上使用同一份 SQL。

日常变更只追加到 `migrations/schema.sql`，无需同步编辑 0049 快照。更新快照时，在独立的 PostgreSQL 17 空库先执行 `migrate --through 1`，再迁移到目标版本。应用服务角色授权前用 `pg_dump --schema-only --no-owner --no-security-labels --exclude-table=public._sqlx_migrations` 导出结构，保留列注释和函数的权限撤销语句，去掉 psql 指令、会话设置及环境信息。根据原迁移补齐初始行，现场生成 UUID 和时间，避免复制任何实例数据。更新 `pg.rs` 的 `BASELINE` 和引用路径后，运行下方检查。

## 本地检查

在仓库根目录运行以下命令。测试脚本会构建当前工作区的 API 和 worker，启动临时 PostgreSQL 17 实例，执行迁移和授权，并使用合成的账号、书目和媒体。测试数据库只监听私有 Unix 套接字。API、邮件测试服务和 HTTPS 入口只在本机监听。测试结束后回收进程与临时目录。

```bash
python3 crates/platform/tests/run_backend.py
```

需要 Linux、仓库指定的 Rust 工具链、rustfmt、Clippy、Python 3、带 ICU 和 pg_trgm 的 PostgreSQL 17、FFmpeg、FFprobe、Nginx 与 OpenSSL。让 `pg_config --bindir` 指向对应版本。FFmpeg 工具可以放在 PATH 中，也可以分别设置 `AB_FFMPEG` 和 `AB_FFPROBE`。以 root 运行时，脚本用 `runuser` 切到系统的 `postgres` 用户管理临时数据库。建议用普通用户运行。

缺少 Nginx 或 OpenSSL 时，可加 `--skip-edge` 跳过 HTTPS 集成测试。完整验证应保留该测试，以覆盖真实的分段发送和下载完成日志。

| 检查 | 主要覆盖范围 |
| --- | --- |
| Rust、SQL 与迁移 | 格式、Clippy、数据库用例、空库与历史升级的结构、权限和默认数据对比、并发初始化与失败回滚、带数据的 0048 升级、v0.1.0 兼容校验、重复迁移和授权、共享副本状态 |
| HTTP 与账号 | 请求大小、提前拒收请求体时的 HTTP/1 连接处理、排队和过载、登录轮换、等待锁期间撤销凭据、重复写入、权限、邀请、积分、极验、邮件规则 |
| 书库与播放 | 书目授权、排序、分页、组合筛选、并发编辑、时间轴边界、跨版本映射、幂等重试、原生及 Audiobookshelf 接口 |
| [ABS 兼容](../crates/platform/tests/abs_reader.py) | 0059 及 [0060 升级](../crates/platform/tests/abs_compat.py)、设备和口令、离线听书、历史与统计、系列折叠、作者作品及头像、书签、单库书单、跨端同步、并发与权限恢复。HTTPS 用例验证可读文件名和章节名、HLS 解码及定位、单轨及整书多书下载、续传和名额释放 |
| [ABS 导入](abs-import.md) | 预览与提交、显式绑定、时间取整、书签冲突、重复收据、预览后撤权、恢复权限后重试 |
| [自动扫描](../crates/platform/tests/scan_automation.py) | 双 worker 事件合并、按书等待、扫描期间写入、局部入库、周期核对、重启续扫、权限与冲突、忽略标记、积压回收和历史告警恢复 |
| worker 与媒体 | 双 worker 竞争、租约接管、扫描和转码时的卷标识变化、权限恢复、探测进程退出、并发探测取消与接管、扫描缓存、按原文件读取、配额与修复、HLS 窗口、MP4 归档 |
| [Telegram 加入验证](../crates/platform/tests/telegram_community.py) | 本地 Bot API 与独立数据库。双目标、实时退出、会话撤销、重新加入、失权保护、停用和超期清理。 |
| [Telegram 注册与绑定](../crates/platform/tests/telegram.py) | 本地 Bot API、默认关闭、邀请注册、会话冻结、并发绑定、断网关闭和密文保留。长测试包含 0056 升级和[菜单与读者自助](../crates/platform/tests/telegram_menu.py)的网页联动、签到、扣分、订阅和书库授权检查 |
| [人物头像](../crates/platform/tests/entity_avatars.py) | 读写权限、同名角色、失效编号、并发更新、图像重编码、直链校验与恢复默认图标 |
| [封面缩略图](../crates/platform/tests/thumbnails.py) | 原始书库离线时补图、四档输出与强 ETag、重启后条件请求、共享图片、撤权、源文件丢失、损坏回退、修复与清理 |
| HTTPS 入口 | 站点 Cookie、ETag、Range、下载名额、日志轮转与权限撤销 |

## 复测性能

```bash
python3 crates/platform/tests/run_backend.py --release --long
```

长测使用发布版服务进程，会写入大量临时数据，应预留磁盘空间。书库用例建立 12,000 本书和 72,000 条音轨，逐条测量 21 条读取路径，随后使用 4 条连接混合请求并核对响应。`--mixed` 会把约四分之一的合成音轨副本标为未安装或未知，另加入 150 条故障，再测一次这 21 条路径。

播放用例建立 20,001 轨的版本，核对直放、同步和归档清单的重复校验次数。识别用例另行验证含 4,096 个短音频文件的长书。原文件用例生成 10,001 轨、10,001 章和额外的 200,001 个文件，检查首扫与重扫的计数、耗时、播放顺序和访问失效后的恢复。

规模回归还覆盖 1,025 个绑定根、551 个子目录、6,416 个内嵌及外部章节、大体积配套文件、超过 512 MiB 的合法转封装输入、显式配额与缓存修复，以及包含 4,203 本书的书单。

导入预览用例把 880 本独立书目绑定到同一个短音频文件，生成 64 个账号的 168,960 条进度、书签和收听历史，检查归属及顺序。该样本侧重个人记录处理和计划生成的耗时。现场导入还要对每个音频文件读取、计算摘要，提交时另有媒体探测和复制开销。

可分别运行这些用例扩大样本。下列命令假定已经完成发布版构建。

```bash
export SCAN_TEST_BIN="${CARGO_TARGET_DIR:-$PWD/target}/release"
python3 crates/platform/tests/catalog.py --books 60000 --tracks 4 --runs 9
python3 crates/platform/tests/catalog.py --books 60000 --tracks 4 --runs 5 --mixed
python3 crates/platform/tests/catalog.py --books 12000 --tracks 6 --runs 9 --clients 4 --mixed
python3 crates/platform/tests/playback.py --tracks 4096 --runs 9 --open-runs 12
python3 crates/platform/tests/playback.py --tracks 10000 --runs 19
python3 crates/platform/tests/playback.py --tracks 20001 --runs 9 --open-runs 4
python3 crates/platform/tests/library_limits.py --long
python3 crates/platform/tests/abs_import.py --books 880
SCAN_LONG_TRACKS=4096 python3 crates/platform/tests/scan_recognition.py
SCAN_SOURCE_TRACKS=10001 SCAN_EXTRA_ENTRIES=200001 python3 crates/platform/tests/source_scan.py
```

书库与同步耗时包含本机 HTTP 往返。各条路径的中位数剔除一次预热请求。混合负载使用同一授权账号的独立连接，统计吞吐量、P50 和 P95。长测用 `--open-runs 12` 测量独立会话创建的中位数，每次使用新幂等键并关闭会话，耗时包含接收和解析响应。回执大小取 PostgreSQL 的 `pg_column_size` 最大值。扫描时间来自任务的起止时间。复测时应使用相同参数、数据库版本和文件系统，避免与编译竞争 CPU。默认 SQL 语句时限为 1 秒，普通 HTTP 请求时限为 2.5 秒。

合成数据便于比较查询与调度开销。真实音频长度、不同设备上的并发、防抖等待、慢速挂载、网络及缓存命中率都会影响实际结果。

## 排查运行问题

- 先看 API 和 worker 各自的 `/readyz`。worker 的数据库校验失败时暂停领取任务、账号维护和邮件投递。只有媒体卷未就绪时，依赖数据库的账号与邮件任务仍可执行。
- 目录统计使用[迁移 0050](../migrations/schema.sql) 中的 `media_version_snapshot_states` 视图，单书和分页结果使用按版本查询（`crates/platform/queries/page_snapshot.sql`）。原文件版本直接检查该版的可用状态。旧版共享对象按故障、未安装、未知、已安装的优先级判断。修改状态逻辑时，运行带数据的升级测试并检查原生与 ABS 详情。
- 首页在同一次查询内复用异常版本列表。核对续听系列时，先确认书库播放权、已完成卷序和未完成的收听记录。尚无音轨或媒体未就绪的卷会被跳过。
- 按 `cause` 汇总 `ab_http_unavailable_total`，对照 `ab_http_waiting` 和 `ab_pg_acquire_seconds`。队列等待、连接池超时、锁等待和语句超时需要分别排查。API 与 Nginx 都把 304 计作成功。
- 按 `result` 查看 `ab_cover_requests_total`。通过用户权限和封面文件检查后，`hit` 表示内存命中，`coalesced` 表示等候同一缩略图后命中，`validated` 表示仅读磁盘索引就能返回 304，`disk` 表示从持久缓存取图，`miss` 表示需要现场生成。内存命中也可返回 304。
- 默认开启预生成和磁盘缓存（`AB_THUMBNAIL_PREBUILD=1`）。worker 在就绪后、扫描写入书目后和每 24 小时核对可见书目的当前封面。查找日志事件 `thumbnail_cache_reconciled`，`skipped` 表示超出指定的缓存配额，`failed` 包括封面不可读和解码失败。遇到 `thumbnail_cache_unavailable` 时核对 `cause`、`$AB_MEDIA_DIR/thumbnails` 的权限及可用空间。启动和每日核对会校验各档内容。API 发现损坏时按需回退，保持媒体卷只读。
- 检查 `ab_scan_work_total` 的文件计数、探测次数和缓存命中数。任务的 `scan_counts.walked_entries` 包括非音频文件和子目录，`enumerated` 只统计音频，`books` 分别报告可用、待复查与无效的书目。出现 `SCAN_POOL_TIMEOUT`、`SCAN_LOCK_TIMEOUT` 或 `SCAN_STATEMENT_TIMEOUT` 时，分别排查连接占用、锁冲突和慢查询。重扫核对原文件属性。原文件绑定不变时保留播放校验标识，修复或变更后更新，旧请求的幂等回执保留当时的标识。
- 部署升级和回退按[单机部署指南](../deploy/README.md#升级到-0061)执行。测试脚本不会替换正在运行的服务。
