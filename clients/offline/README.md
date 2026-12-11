# Linux 离线协议参考客户端

使用 Python 3.11+ 和 FFmpeg。默认通过 ffplay 输出声音，`--pcm` 可将 48 kHz 单声道有符号 16 位小端 PCM 写到文件或标准输出。测试使用 FFmpeg 7.1.5 和原始 PCM。每条命令退出后，下条命令会从本地记录恢复。

```bash
ref() { python3 clients/offline/reference.py --profile "$profile" "$@"; }
profile="$HOME/.local/share/audiobook-reference/device-a"
ref login "$origin" "$username" --device-name 'Linux A'
ref download "$item_id" "$media_version_id"
ref prepare "$item_id" "$media_version_id"
ref seek "$branch_id" 45000
ref listen "$branch_id" 10000
ref status
ref sync
ref conflicts
ref resolve "$conflict_id" branch
ref sync
```

用书目详情的 `media_version_id` 下载，用 `prepare` 返回的 `branch_id` 离线听书。自签名测试环境应在子命令前传 `--ca ca.pem`。设备 B 使用单独的私有目录和设备身份。交互登录从终端读取密码。需要重新登录时可恢复同一设备的凭据与队列。已撤销的设备需要新身份和新目录，原草稿保留供查阅。

正式服务通过独立 App mTLS 端口播放。运维为设备签发证书后，每次联网命令传入 `--app-origin https://audiobook.example:8444 --app-cert /path/device.pem --app-key /path/device.key`。私钥文件仅设备用户可读。登录命令中的站点地址仍使用公开 origin，现有 profile 可沿用相同目录、设备与队列。下载前由管理员将账号加入对应书库的下载组。[App 入口与运维](../../deploy/stage8/README.md#app-播放入口与下载组)

`listen` 接受 1–30,000 毫秒的 1× 播放区间，可跨相邻音轨。解码正常结束后自动跨过轨尾的编码填充，续播位置使用清单时间轴，听时按实际输出的 PCM 计。Ctrl+C 结束收听并保存已输出的区间。意外进程终止会丢失本次尚未落盘的区间，之前保存的区间和批次仍可恢复。未完成的下载可用同一 `download` 命令续传。`status` 显示部分文件的字节数、验证器和 SHA-256。每个 profile 同时运行一个命令，默认缓存最多 2 GiB、512 个文件，下载缓冲最多 64 KiB，未确认队列最多 3,500 个事件。已验证版本保留至本地删除。空间需要释放时，退出客户端后可按 `status` 显示的版本和资源 ID 删除 `audio/` 下对应媒体或部分文件。保留 `state.json` 以继续同步。

客户端按固定版本和资源分别存储字节，校验完整时间轴，核对 206 的区间、长度、强 ETag，以及文件的完整 SHA-256。200 全量从空临时文件开始。下载完成才原子发布，可播放前还会核对完整文件。服务器以已校验源文件提供直放格式，其他格式需要工作者生成 `aac-mp4` 完整逐轨档案。查询未生成的档案返回 `DOWNLOAD_NOT_READY`。

同步批次在发送前保存原 ID、正文和事件序列。未收到确认时，重新运行 `sync` 会先查询原回执，包括超过同步截止时间后。服务端确认分支已到期后，`status` 将该分支的 `sync_error` 显示为 `SYNC_WINDOW_EXPIRED`，本地保留事件和批次。默认同步继续处理其他分支，结果的 `expired_branches` 列出仍留有待发事件的到期分支。冲突待选时暂停补传该分支，保留其余事件。`resolve` 支持 `branch`、`current` 或 `position --position-ms 90000`。再次运行 `sync` 会读取已持久化选择并从旧坐标继续补传。选择 current 或 position 后，用 `prepare` 从现行位置建立新分支。HTTP 或存储失败会显示错误，生产客户端可以按服务端重试提示实现后台退避。

书库读权被撤销时，`sync` 的 `blocked_branches` 返回本次遇到的分支 ID、书目 ID、HTTP 状态和错误码。对应分支的待发事件、原批次和候选 ID 留在本地，其他有权分支继续同步。恢复读权后，再次运行 `sync` 可查询原回执并补传待发事件。复核确认仅撤下载权时，客户端停用对应离线副本，仍可使用读权同步。设备凭据失效时，同步会报错并保留队列。

离线许可通常从确认清单起最多 30 天。正常播放和手动同步时联网复核，网络断开时可使用尚有效的本地许可。客户端可显式使用 `--offline`。设备重新联网发出请求后获知撤销，已下载的明文字节由本机目录权限保护。许可过期须联网复核。同步窗口独立计算，窗口结束后仍有许可时可继续本地播放，本次区间会标记为无法同步，历史待发记录留存。离线时间依赖客户端时钟。Linux 命令行参考范围包括下载、恢复、查冲突、选择、解码和进度同步。Android/iOS 的锁屏、后台播放或下载、音频焦点与系统回收均未取得真机验收。


## 归档收据

原设备仍有播放权限时，服务端对仍有标记的归档收据返回 `410 SYNC_RECEIPT_EXPIRED`。参考客户端把原分支列在 `archived_branches`，保留原批次 ID 和未确认事件，可用 `status` 查看。继续同步其他分支时不会再次提交该归档批次。
