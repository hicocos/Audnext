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
- 新段从独立一行开始，编号接续文件末段。例如在 0069 之后使用 `-- migration: 0070_short_name`，替换为简短的小写英文名称。编号连续递增，使用 LF 换行，SQL 末尾保留换行。段标记只用于划分版本。
- 已发布或已部署的段保持原样，包括注释、空行和结尾换行。修正时追加新段。个人开发库已执行过仍在编辑的段时，使用新的临时库复测。
- 构建时会检查编号和已发布部分的摘要。发布含新迁移的版本前，核对旧段未改，完成下方检查，再将 `crates/platform/build.rs` 的 `PUBLISHED_THROUGH` 与 `PUBLISHED_SHA256` 更新为新的最后版本和 `sha256sum migrations/schema.sql` 的结果。重新构建并验证后发布。

部署使用 `audiobook-api migrate` 或 Compose 的 `migrate` 服务。详见[部署步骤](../deploy/README.md#升级到-0069)。

### 空库初始化与旧库升级

空库直接使用编译进 API 的 `crates/platform/queries/bootstrap_0049.sql`。它在同一事务内建立 0049 的结构和初始数据，并按原始 SQLx 版本登记前 49 个版本的校验值。这些记录的 `execution_time` 为 0，代表由快照覆盖。日志中的 `database_initialized` 表示快照完成，之后还要执行 0050 起的增量迁移。已有迁移记录的库按原历史升级，指定 `migrate --through 47` 等早期目标时也走历史路径。后续追加的版本在两条路径上使用同一份 SQL。

日常变更只追加到 `migrations/schema.sql`，无需同步编辑 0049 快照。更新快照时，在独立的 PostgreSQL 17 空库先执行 `migrate --through 1`，再迁移到目标版本。应用服务角色授权前用 `pg_dump --schema-only --no-owner --no-security-labels --exclude-table=public._sqlx_migrations` 导出结构，保留列注释和函数的权限撤销语句，去掉 psql 指令、会话设置及环境信息。根据原迁移补齐初始行，现场生成 UUID 和时间，避免复制任何实例数据。更新 `pg.rs` 的 `BASELINE` 和引用路径后，运行下方检查。

## 本地检查

在仓库根目录使用 [Rust 工具链](../rust-toolchain.toml)中的版本和组件。下面的命令不会启动数据库或修改运行中的服务。

```bash
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo build --release --locked --workspace --bins
```

需要 PostgreSQL 的 Rust 用例默认跳过。要运行这些用例，先在独立的 PostgreSQL 17 临时库中按[部署步骤](../deploy/README.md#postgresql-初始化授权和升级)完成迁移和授权。将临时库的迁移角色连接串写入仅自己可读的文件，用 `AUDNEXT_TEST_DATABASE_URL_FILE` 指向该文件，再执行 `cargo test --locked --workspace -- --ignored --test-threads=1`。用例会写入数据，切勿使用业务库。

验证迁移时，分别从空库和上一版本的临时库执行 `audiobook-api migrate`，重跑授权，再确认 API 和 worker 的 `/readyz` 都返回成功。用下列查询核对迁移记录，最新版本号应与 [schema.sql](../migrations/schema.sql) 最后一节一致，成功条数应等于最新版本号。

```sql
SELECT max(version) AS latest, count(*) FILTER (WHERE success) AS applied
FROM public._sqlx_migrations;
```

验证当前版本时，空库初始化和从 `v0.2.1` 升级都应返回 `69`、`69`。在临时库用 `audiobook-api migrate --through 64` 准备旧版本，写入空队列、非空队列和已有「待听」书单的测试数据，再执行完整迁移及授权。确认空队列未生成书单，同名且内容、顺序相同的书单未重复创建，重名但内容不同的书单保留原内容，新副本使用可用编号。重复执行迁移，核对书单数量、顺序和修订号不变。

升级到 0063 后，使用同一读者账号在两个无安装标识的 ABS 客户端登录。确认网页只显示一个共享名额，退出其中一个后另一个仍能播放。在网页撤销共享名额后，两端都应要求重新登录。详见[兼容端设备管理](plugins/audiobookshelf.md#设备名额)。

## 排查运行问题

- 先看 API 和 worker 各自的 `/readyz`。worker 的数据库校验失败时暂停领取任务、账号维护和邮件投递。只有媒体卷未就绪时，依赖数据库的账号与邮件任务仍可执行。
- 目录统计使用[迁移 0050](../migrations/schema.sql) 中的 `media_version_snapshot_states` 视图，单书和分页结果使用按版本查询（`crates/platform/queries/page_snapshot.sql`）。原文件版本直接检查该版的可用状态。旧版共享对象按故障、未安装、未知、已安装的优先级判断。修改状态逻辑时，运行带数据的升级测试并检查原生与 ABS 详情。
- 首页在同一次查询内复用异常版本列表。核对续听系列时，先确认书库播放权、已完成卷序和未完成的收听记录。尚无音轨或媒体未就绪的卷会被跳过。
- 按 `cause` 汇总 `ab_http_unavailable_total`，对照 `ab_http_waiting` 和 `ab_pg_acquire_seconds`。队列等待、连接池超时、锁等待和语句超时需要分别排查。API 与 Nginx 都把 304 计作成功。
- 按 `result` 查看 `ab_cover_requests_total`。通过用户权限和封面文件检查后，`hit` 表示内存命中，`coalesced` 表示等候同一缩略图后命中，`validated` 表示仅读磁盘索引就能返回 304，`disk` 表示从持久缓存取图，`miss` 表示需要现场生成。内存命中也可返回 304。
- 默认开启预生成和磁盘缓存（`AB_THUMBNAIL_PREBUILD=1`）。worker 在就绪后、扫描写入书目后和每 24 小时核对可见书目的当前封面。查找日志事件 `thumbnail_cache_reconciled`，`skipped` 表示超出指定的缓存配额，`failed` 包括封面不可读和解码失败。遇到 `thumbnail_cache_unavailable` 时核对 `cause`、`$AB_MEDIA_DIR/thumbnails` 的权限及可用空间。启动和每日核对会校验各档内容。API 发现损坏时按需回退，保持媒体卷只读。
- 检查 `ab_scan_work_total` 的文件计数、探测次数和缓存命中数。任务的 `scan_counts.walked_entries` 包括非音频文件和子目录，`enumerated` 只统计音频，`books` 分别报告可用、待复查与无效的书目。出现 `SCAN_POOL_TIMEOUT`、`SCAN_LOCK_TIMEOUT` 或 `SCAN_STATEMENT_TIMEOUT` 时，分别排查连接占用、锁冲突和慢查询。重扫核对原文件属性。原文件绑定不变时保留播放校验标识，修复或变更后更新，旧请求的幂等回执保留当时的标识。
- 部署升级和回退按[单机部署指南](../deploy/README.md#升级到-0069)执行。
