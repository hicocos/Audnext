# 用 Docker 运行 Audnext

## 一键安装与管理

适用于 Linux AMD64 / ARM64。准备 Bash、curl、常用 Linux 命令和支持 `openat2` 的内核（通常为 Linux 5.6 或更高版本）。安装器使用正式版镜像，服务器无需 Git、Python、Rust 或 Node.js。

```bash
curl -fsSL https://raw.githubusercontent.com/hicocos/Audnext/main/install.sh -o install-audnext.sh && sudo bash install-audnext.sh install --install-docker
```

1. 选择 **1 安装 Audnext**。缺少 Docker 时，`--install-docker` 允许脚本通过 Docker 官方安装程序安装 Docker。已有 Docker 的主机请确认已安装新版 Compose 插件。
2. **HTTP 端口**默认 `8080`，直接回车即可。若端口被占用，请输入其他端口。
3. **书库目录**填写宿主机绝对路径，例如 `/mnt/有声书`，可包含空格。回车使用 `/opt/audnext/library`。脚本创建缺少的目录和 `.audiobook-root` 身份标记，保留已有标记。使用 NAS 或移动硬盘时，请先挂载磁盘并核对路径。
4. 等待安装完成，核对屏幕上的访问地址、安装目录和书库路径。打开 `http://服务器IP:端口/`，输入站点名称、管理员账号和两次密码，点击「创建并登录」。密码至少 12 个字符。已有管理员的实例直接显示登录页。
5. 将音频放进书库目录，例如 `/mnt/有声书/文学/呐喊/01 狂人日记.mp3`。在「管理后台 → 扫描入库」新建书库，绑定「文学」并扫描。文件留在原处，容器按相同的绝对路径只读访问。

**默认监听所有 IPv4 地址。** 首次初始化无需验证码，能访问网页的人都可以创建首位管理员。请在可信网络完成初始化，公网访问请自行配置 HTTPS 反向代理。脚本不会申请证书、修改反向代理或打开防火墙端口。

运行 `sudo audnext` 或 `sudo audnext-manager` 打开菜单。默认安装到 `/opt/audnext`。安装器只管理自己创建的项目，不会覆盖非空的源码目录、现有容器或数据卷。手动安装的旧实例请继续用[原有更新步骤](#日常维护)。

| 命令 | 作用 |
| --- | --- |
| `sudo audnext status` / `sudo audnext logs` | 显示访问地址、目录和容器状态，或查看最近日志 |
| `sudo audnext library` | 菜单第 **9** 项，查看或更改书库目录 |
| `sudo audnext start` / `stop` / `restart` | 启动、停止或重启整套服务 |
| `sudo audnext password --user admin` | 忘记密码时签发 30 分钟有效的一次性恢复码，在登录页使用 |
| `sudo audnext configure` | 修改端口、监听地址和站点地址 |
| `sudo audnext backup` / `restore` | [停机备份或恢复](backup.md#一键安装的备份与恢复)，原始音频单独备份 |
| `sudo audnext update` | 先检查正式版。需要升级时，先下载并停机备份，再执行数据库迁移和就绪检查 |
| `sudo audnext schedule` | 按需设置或关闭定时更新，默认关闭。请留出备份空间 |
| `sudo audnext script-update` | 仅更新管理脚本 |
| `sudo audnext uninstall` | 默认保留配置和数据。彻底卸载需要确认项目名，始终保留原始书库和备份 |

### 查看或更换书库目录

在菜单选择 **9**，核对宿主机路径与容器内路径。选 **1** 输入新目录，确认后应用。也可以执行以下命令。

```bash
sudo audnext library --library '/mnt/我的有声书'
```

更换目录只调整挂载，原始文件不会移动或删除。旧书目仍指向原绑定的目录，挂载切换后可能无法播放。需要继续访问旧书目时请切回原目录。新目录在「扫描入库」绑定后再扫描。路径相同但底层磁盘或 inode 改变时，请先核对[扫描根身份](../README.md)。

API（UID 18001）和 worker（UID 18002）都需要遍历目录和读取音频。脚本会检查根目录和标记的可读性，不会递归修改已有文件的权限。

### 一键安装的反向代理

将自己的反向代理指向安装时选择的 HTTP 端口。保留原始 Host（含非默认端口）和协议。以下示例放入已有的 Nginx HTTPS 站点。证书由你管理。

```nginx
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_set_header Host $http_host;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_read_timeout 60s;
}
```

同机代理可把监听地址改为 `127.0.0.1`。如果希望固定站点地址，或让 Telegram 中的链接使用正式域名，可运行 `sudo audnext configure` 填写 `https://books.example.org`。此后请使用该地址登录。清空站点地址时输入 `-`。网页、官方客户端和 Audiobookshelf 兼容层共用该入口。自建客户端使用设备 Bearer 播放时，请参考[手动部署](#使用原生-app)。

### 自定义安装

使用 `--non-interactive` 跳过终端菜单，首次管理员仍在网页创建。多个实例需使用不同的目录、项目名、端口和书库。自定义项目通过安装目录中的脚本管理。

```bash
sudo bash install-audnext.sh install --non-interactive --install-docker \
  --dir /opt/audnext-family --name audnext-family --port 8088 --library /mnt/books
sudo bash /opt/audnext-family/audnext.sh status --dir /opt/audnext-family
```

用 `--version` 固定支持安装器的正式版，或用 `--image` 指定自行构建的镜像。脚本从应用镜像读取配套的 Compose 和 PostgreSQL 配置。正式版镜像从 GHCR 拉取失败时，转用 GitHub Release 的相应架构镜像并校验 SHA-256。另需 PostgreSQL 17 镜像。更多选项见 `bash install-audnext.sh --help`。

**版本要求**　一键安装从 [v0.2.1](https://github.com/hicocos/Audnext/releases/tag/v0.2.1) 开始支持。v0.2.0 和更早的镜像请按下文的手动 Compose 步骤升级。脚本安装的预览版可直接运行 `sudo audnext update`。

### 从本地镜像包安装

把对应架构的镜像文件和同名 `.sha256` 文件放在一起。以下示例使用 Linux AMD64 发布包。

```bash
sudo bash install-audnext.sh install --install-docker --archive ./audnext-linux-amd64.tar.gz
```

ARM64 主机将文件名中的 `amd64` 改为 `arm64`。脚本会在导入前校验 SHA-256。已安装实例可执行 `sudo audnext update --archive /绝对路径/镜像文件.tar.gz`。如果本机还没有 Docker 和 `postgres:17`，仍需联网安装或提前准备。

## 手动 Docker Compose 部署

以下步骤用于源码检出目录，默认使用本机 HTTPS。通过脚本安装的实例优先使用上面的管理命令。

在 Linux 主机上准备 Docker Engine、当前版 Compose 插件、Git、Bash、curl 和 Python 3。书库扫描需要宿主内核支持 `openat2`（Linux 5.6 起提供）。GitHub Actions 在 Linux amd64 和 arm64 上分别构建并启动验证 Web、API 和 worker。安装脚本按 Docker 服务端架构获取当前提交对应的镜像，数据库使用 PostgreSQL 17。[Docker Compose 安装说明](https://docs.docker.com/compose/install/) · [内核接口说明](https://man7.org/linux/man-pages/man2/openat2.2.html)

## 启动

```bash
git clone --branch v0.2.4 https://github.com/hicocos/Audnext.git
cd Audnext
mkdir -p library
bash deploy/docker/pull-image.sh && docker compose up -d
docker compose ps -a
```

如果主机使用 `umask 077`，启动前请检查两个挂载点。PostgreSQL 需要读取仓库里的[公开配置](../postgresql.conf)，可执行 `chmod 0644 deploy/postgresql.conf`。书库目录请按下文的服务账号单独授权，保留实例密钥和 `.env` 的私有权限。

在安装 Docker 的机器上打开 [https://localhost:8443](https://localhost:8443)。默认监听本机回环地址，首次安装使用为该实例生成的自签名证书，浏览器会提示核对证书。若 Docker 跑在远程 Linux 主机，可从自己电脑用 SSH 转发 8443 端口后访问 localhost，或按下文配置域名。

安装脚本优先使用与当前 Git 提交对应的 GHCR 镜像。使用[正式版标签](https://github.com/hicocos/Audnext/releases)时，若无法从 GHCR 拉取镜像，脚本会从该版本的 GitHub Release 下载镜像并校验 SHA-256。重复执行会复用已校验提交和架构的本地镜像。

如需跟踪开发版，首次克隆时去掉 `--branch v0.2.4`。`main` 分支的每次构建都会向 GHCR 发布镜像，未打正式版标签的提交没有独立的 Release 下载包。[镜像构建记录](https://github.com/hicocos/Audnext/actions/workflows/docker.yml)

## 创建首位管理员

新版 Compose 可以直接在网页创建管理员。如果使用旧版镜像，或已在部署前通过 `AB_WEB_SETUP=0` 关闭网页初始化，可在仓库目录的 Bash 终端运行以下命令。输入的密码会隐藏，需至少 12 个字符。下文以 `admin` 为账号名。

```bash
read -r -s -p '设置管理员密码：' admin_password
printf '\n'
printf '%s\n' "$admin_password" | docker compose run --rm -T admin bootstrap-user admin --operator
unset admin_password
```

使用创建时设置的账号和密码登录。管理员可在「成员管理 → [邀请码与续期码](../../docs/accounts.md#邀请码与续期码)」按角色组生成邀请码、为已有读者发放续期码、设定每码次数和兑换截止时间，并在「邮件与模板」中开启注册邮箱验证。`api-secrets` 卷会保留邀请码和续期码的复制密钥，也用于派生[极验人机验证](../../docs/accounts.md#极验人机验证)的加密密钥，请与数据库配套备份。忘记管理员密码时，运行 `docker compose run --rm -T admin account-reset admin` 签发一次性密码恢复码，再在登录页选择「使用恢复码重设密码」，输入至少 9 个字符的新密码。[账号与邀请说明](../../docs/accounts.md)

## Telegram 注册与绑定

在「管理后台 → 站点管理 → Telegram 机器人」验证专用机器人令牌。默认关闭，可先启动自愿绑定。确认强制范围后才会限制相应未绑定读者。Compose 使用持久的 API 密钥卷派生独立加密密钥，长轮询无需映射新端口。详见[注册、绑定和恢复](../../docs/telegram.md)。

## 放入第一本书

默认的宿主机目录是 `./library`。已有有声书目录时，在手动部署的仓库根目录的 `.env` 写入 `AB_LIBRARY_DIR=/绝对路径/有声书`，然后运行 `docker compose up -d` 应用挂载。容器内统一从 `/srv/audiobook/library` 只读访问。API（UID 18001）和 worker（UID 18002）需要能列出、遍历目录并读取身份标记和音频文件。worker 还需要读取封面及配套元数据。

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

此节用于手动 Compose 的 HTTPS 入口。一键安装请使用[反向代理配置](#一键安装的反向代理)。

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

[官方客户端](../../README.md#-连接客户端)与网页共用站点 HTTPS 地址和播放策略，无需增加端口。

以下配置适用于使用设备 Bearer 播放的自建客户端，需要独立的 mTLS 端口。先为设备签发客户端证书，将公开的设备 CA 证书链 `ca.pem` 和有效吊销列表 `crl.pem` 放入独立目录。在仓库根目录的 `.env` 中增加：

```dotenv
COMPOSE_FILE=compose.yaml:deploy/docker/compose.app.yaml
AB_APP_TRUST_DIR=/srv/audnext/app-trust
AB_APP_PORT=8444
```

运行 `docker compose up -d` 后，App 使用同一主机名和新端口，提交设备证书与登录令牌。App 端口沿用 `AB_HTTPS_BIND`。通过反向代理对外提供 App 服务时，应将此端口按 TCP 透传。更新吊销列表后运行 `docker compose restart edge`。[设备证书与吊销说明](../ops/README.md#app-播放入口与下载组)

## 日常维护

以下命令用于手动 Compose 部署。升级时请选择目标版本的标签，先完成停机备份。

| 操作 | 命令 |
| --- | --- |
| 查看服务及初始化任务 | `docker compose ps -a` |
| 查看启动故障 | `docker compose logs --tail=80` |
| 停止，再使用原有数据启动 | `docker compose down`，随后 `docker compose up -d` |
| 升级到 v0.2.4 正式版 | 完成停机备份后，在原项目目录执行 `git fetch --tags origin && git switch --detach v0.2.4 && bash deploy/docker/pull-image.sh && docker compose up -d` |
| 更新 main 分支 | 完成停机备份后，在原项目目录执行 `git pull --ff-only && bash deploy/docker/pull-image.sh && docker compose up -d` |

如果 `.env` 显式固定了 `AUDNEXT_IMAGE`，请同步更新镜像版本，例如 `ghcr.io/hicocos/audnext:v0.2.4`。升级后执行 `docker compose ps -a`，核对迁移任务已成功退出，API、worker 和入口服务均已就绪。

从 `v0.2.3` 升级到 `v0.2.4` 时，Compose 自动将数据库从 `0071` 升至 [0075](../README.md#升级到-0075) 并更新授权。保留 `api-secrets` 卷，使用同一镜像更新所有服务。启用了 Telegram 的站点请核对[通知默认值与退订方式](../../docs/telegram.md#提醒公告与投递)。如需回退，请一起恢复升级前的数据、密钥和对应镜像。

从 `v0.2.2` 升级到 `v0.2.3` 时，Compose 自动执行 [0070](../README.md#升级到-0070) 和 [0071](../README.md#升级到-0071) 迁移并更新授权。请保留 `api-secrets` 卷，使用同一镜像更新所有服务。旧邀请码和 Telegram 续期码继续有效，原有绑定和提醒设置保留。

从 `v0.2.1` 或更早版本升级时，请同时查看[此前的迁移说明](../README.md#升级到-0069)。需要回退时，请一起还原升级前的[备份](backup.md)和对应镜像。

请在同一项目目录、使用同一 Compose 项目名管理实例。原音频保留在书库挂载中。数据库、封面、转码产物、旧版音轨对象和安装密钥保存在 Docker 命名卷中。`docker compose down -v` 会删除该项目的命名卷。做停机备份时，保留该项目的命名卷，尤其是 `pg-data`、`media` 和各密钥卷，同时保存原始书库、`.env` 与自有证书。[源码部署的停机备份与恢复步骤](backup.md)

## 开发时从本地源码构建镜像

如需测试自己的改动，先执行 `docker build -t audnext-local:dev .`，然后在当前项目的 `.env` 中设置 `AUDNEXT_IMAGE=audnext-local:dev`，再运行 `docker compose up -d`。使用自己的镜像仓库时，也可通过 `AUDNEXT_IMAGE` 指定完整标签或镜像摘要。

## 发布正式版

维护者先更新 Rust、Web、锁文件和两份 OpenAPI 中的版本号，在[更新日志](../../CHANGELOG.md)记录新增功能和修复。等待目标提交的 `Publish Docker images` 成功，再为该提交创建带注释的 `v主版本.次版本.修订号` 标签。将该版本的更新日志写入标签注释，使用 `git tag --cleanup=verbatim -F` 保留 Markdown 标题，单独推送该标签。[发布流程](https://github.com/hicocos/Audnext/actions/workflows/release.yml)会校验版本，从同一份镜像索引按摘要拉取两个架构的镜像并核对提交号和架构，然后为该索引添加版本标签，将镜像压缩包和 SHA-256 文件附在 GitHub Release 中。
