# 用 Docker Compose 运行 Audnext

在 Linux 主机上准备 Docker Engine、当前版 Compose 插件、Git、Bash、curl 和 Python 3。书库扫描需要宿主内核支持 `openat2`（Linux 5.6 起提供）。GitHub Actions 在 Linux amd64 和 arm64 上分别构建并启动验证 Web、API 和 worker。安装脚本按 Docker 服务端架构获取当前提交对应的镜像，数据库使用 PostgreSQL 17。[Docker Compose 安装说明](https://docs.docker.com/compose/install/) · [内核接口说明](https://man7.org/linux/man-pages/man2/openat2.2.html)

## 启动

```bash
git clone --branch v0.2.0 https://github.com/hicocos/Audnext.git
cd Audnext
mkdir -p library
bash deploy/docker/pull-image.sh && docker compose up -d
docker compose ps -a
```

如果主机使用 `umask 077`，启动前请检查两个挂载点。PostgreSQL 需要读取仓库里的[公开配置](../postgresql.conf)，可执行 `chmod 0644 deploy/postgresql.conf`。书库目录请按下文的服务账号单独授权，保留实例密钥和 `.env` 的私有权限。

在安装 Docker 的机器上打开 [https://localhost:8443](https://localhost:8443)。默认监听本机回环地址，首次安装使用为该实例生成的自签名证书，浏览器会提示核对证书。若 Docker 跑在远程 Linux 主机，可从自己电脑用 SSH 转发 8443 端口后访问 localhost，或按下文配置域名。

安装脚本优先使用与当前 Git 提交对应的 GHCR 镜像。使用[正式版标签](https://github.com/hicocos/Audnext/releases)时，若无法从 GHCR 拉取镜像，脚本会从该版本的 GitHub Release 下载镜像并校验 SHA-256。重复执行会复用已校验提交和架构的本地镜像。

如需跟踪开发版，首次克隆时去掉 `--branch v0.2.0`。`main` 分支的每次构建都会向 GHCR 发布镜像，未打正式版标签的提交没有独立的 Release 下载包。[镜像构建记录](https://github.com/hicocos/Audnext/actions/workflows/docker.yml)

## 创建首位管理员

在仓库目录的 Bash 终端运行以下命令。输入的密码会隐藏，需至少 12 个字符。下文以 `admin` 为账号名。

```bash
read -r -s -p '设置管理员密码：' admin_password
printf '\n'
printf '%s\n' "$admin_password" | docker compose run --rm -T admin bootstrap-user admin --operator
unset admin_password
```

使用创建时设置的账号和密码登录。管理员可在运营工作台按角色组生成邀请码、设定使用限额，并在「邮件与模板」中开启注册邮箱验证。`api-secrets` 卷会保留未用邀请码的复制密钥，也用于派生[极验人机验证](../../docs/accounts.md#极验人机验证)的加密密钥，请与数据库配套备份。忘记管理员密码时，运行 `docker compose run --rm -T admin account-reset admin` 签发一次性密码恢复码，再在登录页选择「使用恢复码重设密码」，输入至少 9 个字符的新密码。[账号与邀请说明](../../docs/accounts.md)

## Telegram 注册与绑定

在「管理后台 → 站点管理 → Telegram 绑定」验证专用机器人令牌。默认关闭，确认开启后才会冻结未绑定读者。Compose 使用持久的 API 密钥卷派生独立加密密钥，长轮询无需映射新端口。详见[注册、绑定和恢复](../../docs/telegram.md)。

## 放入第一本书

默认的宿主机目录是 `./library`。已有有声书目录时，在仓库根目录的 `.env` 写入 `AB_LIBRARY_DIR=/绝对路径/有声书`，然后运行 `docker compose up -d` 应用挂载。容器内统一从 `/srv/audiobook/library` 只读访问。API（UID 18001）和 worker（UID 18002）需要能列出、遍历目录并读取身份标记和音频文件。worker 还需要读取封面及配套元数据。

1. 如果准备了多座书库，为每座书库建一个子目录，每本书再单独放入文件夹，例如 `library/文学/第一本书/01.mp3`。在宿主机书库根目录创建一次身份标记。若根目录已存在标记，请保留它。

   ```bash
   library_root=./library   # 如已设置 AB_LIBRARY_DIR，改为相同的绝对路径
   if [ ! -e "$library_root/.audiobook-root" ]; then
     (set -o noclobber; cat /proc/sys/kernel/random/uuid > "$library_root/.audiobook-root")
     chmod 0444 "$library_root/.audiobook-root"
   fi
   ```

2. 进入「管理后台 → 扫描入库」，新建书库并绑定目录，选择「文学」并核对路径。已有书库时直接选择「绑定目录」。只需为共同的根目录准备一次标记。
3. 选择「开始扫描」。在任务详情查看进度，完成后打开书目核对封面、时长与章节。读者可以点「开始收听」。下载需要通过个人或用户组另行授权。

例如 `有声书/刘慈欣/三体{张三}/0001 科学边界.mp3`。将同一本的音频、`cover.jpg` 和 `desc.txt` 放在同一书名目录中，绑定「有声书」这一层。默认直接索引原音频，不复制音频到媒体卷，也不限制书库目录项数量、每书音轨数、章节数和音频文件大小。旧安装如显式配置过配额，可将 `AB_SCAN_MAX_ENTRIES`、`AB_SCAN_MAX_TRACKS`、`AB_SCAN_MAX_CHAPTERS` 和 `AB_SCAN_FILE_MIB` 都设为 0。修改后运行 `docker compose up -d` 并重扫。详见[有声书识别与整理](../../docs/audiobook-scanning.md)。

批量上传时，管理员可在「扫描入库 → 自动扫描设置」修改全站稳定等待时间和周期核对间隔。默认每本书稳定 60 秒后优先局部扫描。若手动配置了 `AB_SCAN_RECONCILE_SECONDS=0`，须先恢复正数并重建 worker，详见[自动扫描与批量上传](../../docs/audiobook-scanning.md#自动扫描与批量上传)。

若想将整个挂载登记给同一座书库，也可用以下命令代替第 2 步，此时目录结构可以是 `library/第一本书/01.mp3`。整座挂载登记后，其下的子目录已在扫描范围内。

```bash
docker compose run --rm -T admin add-library admin '我的有声书'
```

## 封面缩略图缓存

**默认开启，单块 HDD 或 SSD 即可。** 使用现有的 `media` 卷，无需额外挂载或设置环境变量。worker 在后台生成缩略图，重启后可以继续使用。每个 API 进程按需缓存最近访问的图片，默认上限为 128 MiB、1024 个条目。

新书入库后，worker 从 `covers` 目录的封面副本生成 120、240、360、480 像素四档缩略图。已有书库升级后会自动补图，无需重扫音频。多本书共用一张封面时只保存一份缓存。首次补图会使用 CPU 和磁盘空间。尚未生成、达到配额或缓存损坏时，API 仍可按需缩放。

可在项目的 `.env` 中调整以下选项，运行 `docker compose up -d` 应用。升级时保留用户显式指定的值。

| 选项 | 默认值 | 作用 |
|---|---:|---|
| `AB_THUMBNAIL_PREBUILD` | 1 | 控制后台预生成和磁盘缓存。设为 0 时回到按需生成，停止读写已有缩略图文件并保留它们。 |
| `AB_THUMBNAIL_MEMORY_MIB` | 128 | 每个 API 进程的缩略图正文内存上限，范围为 0 至 1024 MiB。设为 0 关闭内存缓存。设为 16 MiB 或更小时最多缓存 64 个条目。 |
| `AB_THUMBNAIL_CACHE_MIB` | 8192 | 缩略图磁盘缓存上限，单位为 MiB。默认 8 GiB，按需占用空间。0 表示取消额外配额，仍保留文件系统余量。 |

默认缓存目录为 `/srv/audiobook/media/thumbnails`。以下命令可查看所在磁盘和生成进度。

```bash
docker compose exec -T api df -hT /srv/audiobook/library /srv/audiobook/media/thumbnails
docker compose logs worker | grep thumbnail_cache_reconciled
```

如希望单独指定缓存盘，可参考[独立目录示例](compose.thumbnails.example.yaml)，将挂载合并到仓库根目录的本机 `compose.override.yaml`。预先在目标盘创建专用空目录，并在本机 `.env` 中将 `AB_THUMBNAIL_DIR` 设为它的绝对路径。只有此示例需要该变量。初始化服务会调整目录权限，worker 会清理无引用的缓存文件。请勿指向书库、原封面目录或已有其他数据的目录。

`.env` 和 `compose.override.yaml` 默认由 Git 忽略。缩略图可重建，原封面和数据库仍需[配套备份](backup.md)。

## 换端口或使用域名

在仓库根目录创建 `.env`。以下示例把 HTTPS 发布到主机的 9443 端口，请将域名替换为自己的 DNS 名称。

```dotenv
AB_HTTPS_BIND=0.0.0.0
AB_HTTPS_PORT=9443
AB_PUBLIC_ORIGIN=https://books.example.org:9443
AB_TLS_DIR=/srv/audnext/tls
AB_LIBRARY_DIR=/srv/audnext/books
```

将与域名匹配的完整证书链放在 `AB_TLS_DIR/cert.pem`，对应的未加密 PEM 私钥放在 `AB_TLS_DIR/key.pem`。设置目录、续签或更换证书后，运行 `docker compose up -d && docker compose restart edge`，让正在运行的 HTTPS 入口加载新证书。使用外部反向代理时，`AB_PUBLIC_ORIGIN` 填读者浏览器实际访问的 HTTPS 地址，包含非默认端口，末尾省略斜杠。若代理在本机，保留回环绑定，并为代理到容器的 HTTPS 连接配置证书信任。

## 连接 Audiobookshelf 客户端

在「管理后台 → 插件中心」启用 Audiobookshelf 协议兼容层。用浏览器打开站点下的 `/abs`，复制服务器地址，在客户端用普通读者账号登录。兼容端使用网页的 HTTPS 端口，无需配置原生 App 端口或设备证书。若启用了媒体策略，请分别核对播放和下载权限。详见[兼容范围与设备名额](../../docs/plugins/audiobookshelf.md)。

## 使用原生 App

网页播放使用上面的 HTTPS 入口。原生 App 播放需要独立的 mTLS 端口。先为设备签发客户端证书，将公开的设备 CA 证书链 `ca.pem` 和有效吊销列表 `crl.pem` 放入独立目录。在仓库根目录的 `.env` 中增加：

```dotenv
COMPOSE_FILE=compose.yaml:deploy/docker/compose.app.yaml
AB_APP_TRUST_DIR=/srv/audnext/app-trust
AB_APP_PORT=8444
```

运行 `docker compose up -d` 后，App 使用同一主机名和新端口，提交设备证书与登录令牌。App 端口沿用 `AB_HTTPS_BIND`。通过反向代理对外提供 App 服务时，应将此端口按 TCP 透传。更新吊销列表后运行 `docker compose restart edge`。[设备证书与吊销说明](../ops/README.md#app-播放入口与下载组)

## 日常维护

| 操作 | 命令 |
| --- | --- |
| 查看服务及初始化任务 | `docker compose ps -a` |
| 查看启动故障 | `docker compose logs --tail=80` |
| 停止，再使用原有数据启动 | `docker compose down`，随后 `docker compose up -d` |
| 升级到 v0.2.0 正式版 | 完成停机备份后，在原项目目录执行 `git fetch --tags origin && git switch --detach v0.2.0 && bash deploy/docker/pull-image.sh && docker compose up -d` |
| 更新 main 分支 | 完成停机备份后，在原项目目录执行 `git pull --ff-only && bash deploy/docker/pull-image.sh && docker compose up -d` |

如果 `.env` 显式固定了 `AUDNEXT_IMAGE`，请同步更新镜像版本，例如 `ghcr.io/hicocos/audnext:v0.2.0`。升级后执行 `docker compose ps -a`，核对迁移任务已成功退出，API、worker 和入口服务均已就绪。

请在同一项目目录、使用同一 Compose 项目名管理实例。原音频保留在书库挂载中。数据库、封面、转码产物、旧版音轨对象和安装密钥保存在 Docker 命名卷中。`docker compose down -v` 会删除该项目的命名卷。做停机备份时，保留该项目的命名卷，尤其是 `pg-data`、`media` 和各密钥卷，同时保存原始书库、`.env` 与自有证书。[源码部署的停机备份与恢复步骤](backup.md)

## 开发时从本地源码构建镜像

如需测试自己的改动，先执行 `docker build -t audnext-local:dev .`，然后在当前项目的 `.env` 中设置 `AUDNEXT_IMAGE=audnext-local:dev`，再运行 `docker compose up -d`。使用自己的镜像仓库时，也可通过 `AUDNEXT_IMAGE` 指定完整标签或镜像摘要。

## 发布正式版

维护者先更新 Rust、Web、锁文件和两份 OpenAPI 中的版本号，在[更新日志](../../CHANGELOG.md)记录新增功能和修复。等待目标提交的 `Publish Docker images` 成功，再为该提交创建带注释的 `v主版本.次版本.修订号` 标签。将该版本的更新日志写入标签注释，使用 `git tag --cleanup=verbatim -F` 保留 Markdown 标题，单独推送该标签。[发布流程](https://github.com/hicocos/Audnext/actions/workflows/release.yml)会校验版本，从同一份镜像索引按摘要拉取两个架构的镜像并核对提交号和架构，然后为该索引添加版本标签，将镜像压缩包和 SHA-256 文件附在 GitHub Release 中。
