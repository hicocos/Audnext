# 在不支持硬链接的卷上恢复原件

适用于绑定发布清单的格式 2 逻辑备份。先把原包恢复到支持硬链接的隔离卷，在停写副本中只替换已复核的别名路径。用该恢复点绑定的发布工具导出派生包，再将其导入目标空库和无硬链接的新目录。源备份及其硬链接账本全程保留，派生备份有新 UUID 和独立清单。

运行拓扑分为两部分。无链接的目标保留恢复后的原件根，逐路径保留相同字节、模式、书目引用和数据库授权。可写媒体根另放在支持硬链接的本地卷，供槽初始化、轨道/封面快照以及派生对象发布。原件根可以只读挂载给服务。原件卷是否允许管理员写入由站点流程决定。媒体服务仍使用现有硬链接保护发布操作。[备份与恢复 CLI](backup.py) · [媒体卷与 UID](README.md)

## 运维步骤

以下 shell 变量均指向本次恢复的绝对路径。三个连接分别指向原备份形成时的既有源、隔离暂存 PG17、独立目标 PG17；下面的命令只连接暂存库和目标库。预先将 `PGSERVICEFILE` 和目标连接凭据留在受控文件，清除会覆盖服务配置的其他 `PG*` 连接参数。两个恢复库先配置迁移属主、API 及 worker 角色，保持库空、各进程关闭。准备同本机隔离的输出，目标须提供稳定 inode、模式、原子重命名、目录与文件 fsync 以及完整的文件名能力。另给 PG 数据、索引、临时表空间和 WAL 预留空间。

`ORIGIN_RELEASE` 指向原包绑定的已验发布候选根，`COPY_TOOL` 指向任一已验安装的 `deploy/ops/backup_copy_restore.py`。原包和当前安装属于同一发布时可用同一候选。保管旧发行包时使用原清单和随包 `backup.py`，可从后继安装单独调用复制助手。选择 `BACKUP_LAYOUT=native` 或 `compose`，与原布局一致并核对证书和密钥。另将 `TARGET_LAYOUT` 设为最终服务实际使用的 `native` 或 `compose`。暂存库保留宿主路径以供重新导出。先将原备份解密到权限隔离且支持硬链接的目录，通过只读挂载或等效的独立受控访问保护原始输入。保存原包和加密封套的摘要；把后续日志和计划保存在独立的 `AUDIT`。选择 `SQL_CAP` 与 `MARGIN` 的字节数，写入恢复工单。选定卷后分别在权限隔离的临时目录实测 `ln`、`stat` 及原子同目录重命名，记录 `findmnt -T`、`df -B1`、`df -i` 输出。暂存和可写运行卷须能创建并重新读取硬链接。

```bash
set -euo pipefail
umask 077
export AB_PG_BIN=/usr/lib/postgresql/17/bin
MANIFEST="$ORIGIN_RELEASE/release-manifest.json"
TOOLS="$ORIGIN_RELEASE/release/deploy/ops"
if [ ! -d "$TOOLS" ]; then TOOLS="$ORIGIN_RELEASE/release/deploy/stage8"; fi
BACKUP="$TOOLS/backup.py"
sha256sum "$MANIFEST"
python3 -B "$TOOLS/release-manifest.py" verify "$ORIGIN_RELEASE"
python3 -B "$BACKUP" verify "$ORIGINAL" > "$AUDIT/original-verify.json"
sha256sum "$ORIGINAL/manifest.json" > "$AUDIT/original-manifest.sha256"

python3 -B "$COPY_TOOL" space "$ORIGINAL" "$(dirname "$STAGE")" \
  --role staging --max-sql-bytes "$SQL_CAP" --margin-bytes "$MARGIN" > "$AUDIT/space-staging.json"
PGSERVICE="$STAGE_PG" python3 -B "$BACKUP" restore "$ORIGINAL" "$STAGE" \
  --release-manifest "$MANIFEST" --max-sql-bytes "$SQL_CAP" > "$AUDIT/staging-restore.json"
python3 -B "$COPY_TOOL" plan "$ORIGINAL" "$STAGE" > "$AUDIT/proposed-aliases.json"
```

在隔离暂存库核对 `library_roots` 的 `root_id`、`library_id`、`absolute_path`、`marker`、`device`、`inode`、`generation`、`trust_local_moves`。用 `stat -c '%d %i %a' "$STAGE/roots/$ROOT_ID"` 和 `.audiobook-root` 校验实际路径与身份。原件已链接的成员须在暂存卷仍共享 inode，且与原备份 inode 相异。对应原点核对 `scan_locations` 中的原始路径、版本、书目，`media_tracks`／`media_covers`／派生对象引用，以及 `library_grants`。由值班人复核计划中每个 `keep`、`copy`、字节和模式，经批准将准确的 JSON 保存为 `approved-aliases.json`。对配置、密钥或跨卷关联的组也须逐项确认路径语义。暂存库保持无其他客户端，应用、监控、外部扫描和文件编辑持续停写。

```bash
python3 -B "$COPY_TOOL" apply "$ORIGINAL" "$STAGE" --quiesced \
  --approved-plan "$AUDIT/approved-aliases.json" --reserve-bytes "$MARGIN" > "$AUDIT/materialized.json"
python3 -B "$COPY_TOOL" space "$ORIGINAL" "$(dirname "$DERIVED")" \
  --role derived --max-sql-bytes 0 --margin-bytes "$MARGIN" > "$AUDIT/space-derived.json"
PGSERVICE="$STAGE_PG" python3 -B "$BACKUP" backup --quiesced \
  --media "$STAGE/media" --config "$STAGE/config" --secrets "$STAGE/secrets" \
  --output "$DERIVED" --release-manifest "$MANIFEST" --layout "$BACKUP_LAYOUT" > "$AUDIT/derived-export.json"
python3 -B "$BACKUP" verify "$DERIVED" > "$AUDIT/derived-verify.json"
sha256sum -c "$AUDIT/original-manifest.sha256"
python3 -B "$BACKUP" verify "$ORIGINAL" > "$AUDIT/original-verify-after.json"
jq -se '.[0] as $orig | .[1] as $out
  | ($orig.hardlinks|length)>0 and ($out.hardlinks|length)==0
    and $orig.bundle_id!=$out.bundle_id and $orig.release==$out.release
    and $orig.ledger==$out.ledger and $orig.references==$out.references
    and ($orig.entries|del(."database.dump"))==($out.entries|del(."database.dump"))' \
   "$ORIGINAL/manifest.json" "$DERIVED/manifest.json"
```

`apply` 逐个复制到同目录新临时文件，检查模式、所有者、mtime、扩展属性、长度和 SHA-256，再落盘、替换别名与同步父目录。核对路径集合、每个文件和独立 inode，留在暂存环境中的旧文件路径名继续有效。以后对其中一路的原地修改只影响一路；要同步修改多个逻辑书库时，逐路径更新并分别复扫。从暂存库重新导出恢复包，PG dump、冻结点时钟和 WAL 坐标属于新独立暂存库。交接记录同时保存原始快照与派生快照的 UUID、摘要和原始业务恢复点。暂存环境只用于恢复身份重绑定和文件拆链。运行卷挂载后，在运维用户控制的父目录内为本次复制选择一个新的子目录名作为 `RUN_MEDIA`。下列 `mkdir` 以独占方式取得该名字。若名字已被使用，命令会在复制前退出。

```bash
python3 -B "$COPY_TOOL" space "$DERIVED" "$(dirname "$DEST")" \
  --role target --max-sql-bytes "$SQL_CAP" --margin-bytes "$MARGIN" > "$AUDIT/space-target.json"
case "${TARGET_LAYOUT:?TARGET_LAYOUT must be native or compose}" in
  native) target_paths=() ;;
  compose) target_paths=(--runtime-root /srv/audiobook/library) ;;
  *) echo "Unsupported TARGET_LAYOUT: $TARGET_LAYOUT" >&2; exit 1 ;;
esac
PGSERVICE="$TARGET_PG" python3 -B "$BACKUP" restore "$DERIVED" "$DEST" \
  --release-manifest "$MANIFEST" --max-sql-bytes "$SQL_CAP" "${target_paths[@]}" > "$AUDIT/target-restore.json"

python3 -B "$COPY_TOOL" space "$DERIVED" "$(dirname "$RUN_MEDIA")" \
  --role media --max-sql-bytes 0 --margin-bytes "$MARGIN" > "$AUDIT/space-runtime-media.json"
mkdir -m 0700 -- "$RUN_MEDIA" || exit 1
cp -aT --reflink=never --sparse=never -- "$DEST/media" "$RUN_MEDIA"
python3 -B "$COPY_TOOL" verify-media "$DERIVED" "$RUN_MEDIA" > "$AUDIT/runtime-media-verify.json"
```

Compose 目标库已按容器内的 `/srv/audiobook/library` 记录原件根。将 `$DEST/roots` 挂至宿主机 `$AB_DATA_ROOT/library`，将 `$RUN_MEDIA` 单独挂至 `$AB_DATA_ROOT/media`。原生部署将 API 和 worker 的 `AB_MEDIA_DIR` 与 Nginx 的媒体路径设为 `$RUN_MEDIA`。原件根保持 `$DEST/roots/<root_id>` 对应的实际设备和 inode。用与备份绑定的 grants 授权，为目标生成角色 DSN，设置运行用户访问与 Worker 目录所有者，保护 TLS 私钥及备份所需的其他密钥。备份校验记录文件模式，执行部署时按用户、组与 ACL 配置重验读取和遍历权限。

`verify-media` 在挂接前核对整个运行媒体树的路径、模式、字节和 SHA-256 并同步落盘。运营签收应核对目标 PG 根及其代次、当前和历史版本引用、两库各自可访问与交叉拒绝、热点和历史媒体 206 Range、首尾字节和 `Content-Range`。确认 worker 与 API 200 后，在一条授权书库登记测试原件，复扫并读取对应的新轨道对象。核对该对象在可写媒体卷内，目标 PG 存储槽标识与该卷一致，最后才切流。

### 容量与失败保护

- `space` 输出指定卷的可用字节、块大小、估算 inode 和本阶段预留。路径逻辑字节是各文件名的大小之和，唯一字节按设备/inode 计数，实分配用 `st_blocks × 512`。每拆一条别名，路径逻辑总量不变，唯一字节增加该文件的长度，非稀疏复制预留按目标块向上取整。较大文件、ACL、额外元数据、不同配额或文件系统实际分配应按实盘校准。
- 支持硬链接的暂存卷为原样 payload、目录和 `max(展开 SQL 上限, 拆链新增分配)` 留空间，导入工具在拆链前释放 SQL 临时文件。派生备份卷为全部独立文件、重导出的 PG dump、新清单及隐藏发布暂存留空间。派生包的计算用原始 dump 与清单大小估算，差异由预留覆盖。
- 无链接目标为所有独立 payload 和 SQL 预算同时留空间。可写媒体卷还要保存第二份完整 `media/`，留未来媒体增长、槽和发布暂存空间。多个阶段共用设备、配额或 thin pool 时，加总并存的原包、暂存、派生包、目标和运行卷开销，把临时 SQL 及 PG 数据/WAL 峰值另计。依次检查不能抵消仍在占用的旧副本。
- 任一空间预算或 inode 短缺即停止。恢复工具在复制前拒绝不足，展开 SQL 或导入前失败会清理本次目标目录。确认事务回滚可清理重试。遇到失联或提交结果不明确，保持目标、停止服务并核对 PG 账本、根、路径和两侧日志；用新的空目标重试。拆链中断时保留日志并重新创建隔离暂存副本，以原备份和同一审核步骤重新开始。运行卷复制中断时保留原始恢复结果，用全新的运行媒体路径重新复制并核对。所有失败沿用现行运行站点和既有恢复点，直到完整签收。
