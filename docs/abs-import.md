# ABS 2.38.0 有声书迁移

使用[导出脚本](../deploy/ops/abs-export.py)读取 Audiobookshelf 2.38.0 的有声书数据，再用 `audiobook-api abs-import` 合并到 Audnext。可同时导入已显式绑定账号的进度、书签和收听历史。其他 ABS 版本的导出格式未经验证。

以下命令假定原生发行包安装在 `/opt/audiobook`。从源码执行时，导出脚本位于 `deploy/ops/`，发布版程序位于 `target/release/`。请选择独立的私有目录存放导出包、映射和计划。

## 来源与映射

1. 在 ABS 停止扫描及个人记录更新后，选择要导出的有声书库。为这一个 ABS 实例生成一次 UUID，此后重跑和重新导出都沿用它。使用权限允许读取用户记录的短期管理员凭据文件。导出包含个人书签和收听记录，应使用私有目录。
2. 在平台创建目标书库并完成用户邀请或既有账号恢复。为导入用户分配本地阅读及播放权限。映射的键和值均使用产品 UUID，用户名仅供人核对。来源账号须为活跃普通用户，目标须为活跃普通用户且已有相应书库授予。
3. 按档案中的源文件夹 UUID，提供宿主机可读取的绝对媒体根。使用独立只读源根和已经由平台 worker 初始化的目标媒体存储。为移位、删失或文件字节变化先在 ABS 完成扫描，再生成新的导出。整个批次使用同一份导出及同一份根映射。

```bash
umask 077
python3 /opt/audiobook/deploy/ops/abs-export.py \
  --origin http://127.0.0.1:13378 --instance "$SOURCE_INSTANCE" \
  --library "$ABS_LIBRARY" --token-file "$ABS_TOKEN_FILE" --output bundle.json
```

将 `mapping.json` 示例中的 UUID 和媒体路径替换为实际值。

```json
{
  "sourceInstance": "00000000-0000-4000-8000-000000000001",
  "libraries": {"00000000-0000-4000-8000-000000000002": "00000000-0000-4000-8000-000000000003"},
  "roots": {"00000000-0000-4000-8000-000000000004": "/mnt/source-audiobooks"},
  "users": {"00000000-0000-4000-8000-000000000005": "00000000-0000-4000-8000-000000000006"}
}
```

使用本地迁移角色的 `AB_MIGRATE_DATABASE_URL_FILE`、目标 `AB_MEDIA_DIR` 和当前发布使用的 `AB_FFPROBE`。首次运行须完成[当前版本的迁移及角色授权](../deploy/README.md#升级到-0064)，并确认正常服务就绪。

```bash
/opt/audiobook/bin/audiobook-api abs-import preview bundle.json mapping.json plan.json
/opt/audiobook/bin/audiobook-api abs-import apply bundle.json mapping.json plan.json "$(cat /proc/sys/kernel/random/uuid)"
```

导出包、映射和计划均须为常规文件。读取时同步计算整份文件的 SHA-256，预览按书写入目标目录下的临时文件，完成后才以指定名称发布，不覆盖已有计划。输入数据结构和当前书目的报告仍需内存，请给迁移进程和计划文件预留空间。新计划文件仅供属主读写，请妥善保管。执行时每本书都会重新核对账号绑定和当前书库授权。预览后的撤权会阻止该账号的个人记录写入。

预览以逐书只读事务读取目标映射及个人记录，并读取、核对源文件大小和 SHA-256。它把预计新增、复用、更新、冲突、跳过和失败写进新建的计划文件。提交绑定文件摘要、书库映射、媒体存储 UUID、原条目映射、媒体内容、有序轨道路径及目标中的来源元数据版本。每本书在正式写入前做受限 FFprobe 和快照校验，可能新增预览无法判断的探测失败。执行用 JSON 行输出每个对象的处理和每批结果。检查 `abs_import_batch.state` 和退出码，两者分别为 `complete`/0 或 `partial`/1。初始化错误同样退出 1。中断后，PostgreSQL 可能暂存 `running`，下次获得导入作业锁的执行将其登记为 `interrupted`。

失败修复后，重用同一准确的计划和输入可继续同一对象集合。若重新导出、更换映射、变更源文件、从备份恢复到不同媒体存储或需重新批准失败项，先生成新计划。传入新批次 UUID，并可在其后传前一次失败或中断批次 UUID 建立重试关联。可从 `abs_import_batches`、`abs_import_results` 和完整标准输出核对批次。对象事务同时提交目标条目、沿革、个人记录和收据。复制阶段使用平台有界内容寻址对象库；中断后，下次导入让无引用的暂存项进入 worker 回收范围。导入期间备份/恢复和其他导入进程共用互斥。ABS 原件由平台只读打开。

## 已有导入记录的兼容性

从 0028 升级时，按[部署指南](../deploy/README.md#升级到-0064)完成迁移和授权。0029 会按已有记录补齐轨道路径。若 ABS 音轨已改名但旧记录中缺少新名称，请先在 ABS 重新扫描，再导出并重新预览。旧计划也需要重新生成。

### 已发布媒体时间轴

v28 与 v29 对半毫秒的换算可能生成不同的章界，也可能因源轨长、起点或全书时长不同而生成不同的来源指纹。预览和提交都从当前输入重算两代指纹，再按来源实例、书目及媒体 ID 核对已有绑定。早期 v29 可能已经为不同章界发布两个目标版本。两条映射都必须符合各自重算的有序轨道摘要。若目标版本各异，导入器还会分别验证两版签名和实际章节与对应世代的投影完全一致，并验证二者实际音轨顺序、内容、流号、时长和偏移相同。提交时再次与媒体探测结果核对。

验证通过后，沿用当前发布版本和原有两版记录，已有进度、书签、收据和播放引用保持原归属。相同的已接受包可以直接重放，普通重扫只推进扫描时间。双版本复用会记录 `VERIFIED_V28_V29_PUBLISHED_TIMELINES`，报告中的 `target_version` 和 `other_verified_target_version` 分别标识当前和另一个已核实的版本。单版本场景可见 `VERIFIED_V28_SOURCE_TIMELINE` 或 `VERIFIED_V28_CHAPTER_TIMELINE`。其中 `source_fingerprint` 是实际保留的绑定，`observed_source_fingerprint` 是输入的 v29 指纹。

输入可解释该书从首版到当前版的全部已记录来源时，新记录用十进制规则投影到已核实的当前时间轴。存在额外未证实的指纹时，即使它指向同一目标版本，也保留已有记录，并报告 `SOURCE_RECORD_MEDIA_VERSION_UNPROVEN`。已绑定版本的实际时间轴或来源映射不符时，报告 `SAME_SOURCE_VERSION_DIFFERENT_TARGET_TIMELINE`。旧于已确认扫描时间的来源包仍被拒绝。曾在旧候选上标记冲突的计划需重新预览。

### 旧书签毫秒核对

用新的预览和同一来源重新导入时，`LEGACY_BOOKMARK_ROUNDING_REPAIR_PLANNED` 标出可校正的旧书签。导入器核对旧取整确实产生了已入账毫秒、原媒体版本可确认、书签仍为原导入修订、位置及文字匹配、目标新位置空闲。修复原地更新同一书签，递增修订，并在 `abs_import_listening.corrected_from_ms` 保存原毫秒。收据与书签在同一对象事务内更新。

书签已绑定到经核实仍可播放的另一个舍入版本时，结果为 `LEGACY_BOOKMARK_ORIGINAL_VERSION_PRESERVED`，位置和收据保持原样。发生本地修改、删除或原导入曾保留本地记录时，结果为 `LEGACY_BOOKMARK_LOCAL_STATE_PRESERVED`。目的位置已有其他书签、同一旧书签被多份收据引用或版本无法核实时，会报告对应冲突。审核这些记录时，用计划中的来源用户、书签 UUID、原/新毫秒和媒体版本定位目标，在个人书签 API 或界面核对后选择保留或正常编辑。导入器保持其他目标记录和原生收听历史。

## 字段与沿革

导出包的 `fieldsExcluded` 逐对象类型和字段名列出来源上下文、凭据/私有状态或超出目标投影的原因。该列表只记录字段名和处理理由。

| 来源对象 | 支持的投影 | 范围边界 |
| --- | --- | --- |
| 书库及文件夹 | `library.id`、`folder.id`、`library.lastScan`、显式库和盘根映射 | `name`、`fullPath`、`lastScanVersion`、`addedAt` 用于审阅输入。目标库名称、权限及配置由平台维护。 |
| 书目与媒体 | `id`、`media.id`、`libraryId`、`folderId`、`relPath`、`isFile`、`isMissing`、`isInvalid`、有序轨道、内容 SHA-256 与大小、章节 | `oldLibraryItemId` 仅留源证据。封面、排除轨、电子书、播客及 ABS 内部 inode 或标签缓存不属于该格式。已有目标快照在源失联时继续可用。 |
| 书目元数据 | `title`、`description`、作者/演播者/系列名称及 `tags`。目标人工覆盖和隐藏策略优先。 | 来源作者/系列 UUID、系列 `sequence`、`subtitle` 和 `explicit` 仅保留作来源记录。导出工具会排除出版字段的值。 |
| 轨道和章节 | `index`、`startOffset`、`duration`、`metadata.relPath`、`metadata.size`，章节 `start`、`end`、`title` | 章节 `id` 和轨道标识在新平台重新生成。来源轨道 `title` 留作上下文，流号和轨道标签取目标 FFprobe 结果。格式识别失败、原始 ADTS AAC 或时长不一致进入对象失败结果。 |
| 用户 | `id`、`type`、`isActive`、显式本地用户 UUID | `username` 用于查对，无自动绑定。凭据、会话、设备、邮箱、管理员身份及来源权限不进入目标账号。摘除账号时删除已导入私有收据并保留绑定墓碑。 |
| 进度 | 进度 ID、复合来源键、`currentTime`、`isFinished`、`lastUpdate`，以 `duration` 核对采样时间轴 | `progress` 为 ABS 比例，`startedAt`、`finishedAt` 为来源时间，`hideFromContinueListening`、`ebookLocation`、`ebookProgress`、`episodeId` 属于不同规则或媒体类型。目标接收时刻与来源更新时间分别保存。 |
| 书签 | `libraryItemId`、`time`、`title`、`createdAt` | 此版本无书签 UUID。幂等键为来源实例、用户、条目及规范化原始小数秒。折叠到同一毫秒的多个源书签报告冲突。本地更新、删除及同位置本地书签保留。 |
| 收听历史 | 已保存 ABS 播放会话 UUID、`userId`、`libraryId`、`libraryItemId`、`bookId`、`mediaType`、`timeListening`、`updatedAt` | 源有记录时按实际时长作为具备来源的历史收据存入 `abs_import_listening`，供 SQL 对账及备份。平台实时统计和原生播放事件契约仍使用本地产生的播放事件。源无可用时长时按缺失处理。历史的具体媒体版本在 ABS 记录中无法证明。 |

进度和书签读取输入 JSON 数字的十进制值，转为整数毫秒，恰好半毫秒时向上取整。预览、落库和碰撞判断使用同一换算。日期戳直接使用来源 epoch 毫秒。用原轨偏移识别所在轨并把轨内毫秒转到对应目标轨，结束位置取整书末尾。每轨允许 FFprobe 与 ABS 的时长相差至多 100 ms，超出界限需重新识别时间轴。该容差用于容器报告差异，例如锁定版 ABS 样本把 15 秒、23 秒 MP3 按整数秒呈现，Debian FFprobe 保留 MP3 帧填充。续播点与完成状态分别写入，收听时长只采用独立历史字段。

媒体身份按源实例、书目 UUID、媒体 UUID 与有序内容/时间轴指纹确认。文件夹移动和同一书内的轨道改名均追加有序路径沿革。内容与时间轴相同时复用原版本，同名不同来源 ID 各自独立。ABS 元数据编辑可以保持扫描时间不变。事务核对预览时记录的来源元数据版本，发现新提交时保留新值并返回 `SOURCE_METADATA_CHANGED_SINCE_PREVIEW`。换版保留旧快照和旧位置；正常播放仅在唯一的轨道字节、流号、长度和时长均相符时提交映射后的起点，否则提示重新选位置。换版时保留已写入的原位置。在已有导入版本发生变化以后，ABS 新位置记录的写入时版本无法证明，这类新进度和书签需人工处理。预览和执行报告对应的处置原因。导出按来源返回的总数逐页读取，遇到重复条目、总数改变或提前空页会提示重新导出。每包书目、书库和账号数量默认不设业务上限。每本的轨数默认不设上限，可通过 `AB_SCAN_MAX_TRACKS` 指定正数。每个数据库对象独立提交，个人记录超过 512 条会在同一事务中继续分批处理，已有本地记录与权限校验仍然生效。

现场导入前用受控副本预览并确认用户映射。来源版本存疑的精确位置需要人工核对。
