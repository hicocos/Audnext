# 用 Docker Compose 运行 Audnext

在 Linux 主机上准备 Docker Engine、当前版 Compose 插件、Git、Bash、curl 和 Python 3。书库扫描需要宿主内核支持 `openat2`（Linux 5.6 起提供）。GitHub Actions 在 Linux amd64 和 arm64 上分别构建并启动验证 Web、API 和 worker。安装脚本按 Docker 服务端架构获取当前提交对应的镜像，数据库使用 PostgreSQL 17。[Docker Compose 安装说明](https://docs.docker.com/compose/install/) · [内核接口说明](https://man7.org/linux/man-pages/man2/openat2.2.html)

## 启动

```bash
git clone https://github.com/hicocos/Audnext.git
cd Audnext
mkdir -p library
bash deploy/docker/pull-image.sh && docker compose up -d
docker compose ps -a
```

在安装 Docker 的机器上打开 [https://localhost:8443](https://localhost:8443)。默认监听本机回环地址，首次安装使用为该实例生成的自签名证书，浏览器会提示核对证书。若 Docker 跑在远程 Linux 主机，可从自己电脑用 SSH 转发 8443 端口后访问 localhost，或按下文配置域名。

安装脚本优先使用与当前 Git 提交对应的 GHCR 镜像，注册表不可用时从公开的 GitHub Release 下载并校验 SHA-256。重复执行会复用已校验提交和架构的本地镜像。已有源码版实例可在原项目目录按下方「从 GitHub 更新」操作。[镜像构建记录](https://github.com/hicocos/Audnext/actions/workflows/docker.yml)

## 创建首位管理员

在仓库目录的 Bash 终端运行以下命令。输入的密码会隐藏，需至少 12 个字符。下文以 `admin` 为账号名。

```bash
read -r -s -p '设置管理员密码：' admin_password
printf '\n'
printf '%s\n' "$admin_password" | docker compose run --rm -T admin bootstrap-user admin --operator
unset admin_password
docker compose run --rm -T admin admin-enrollment admin
```

最后一条命令会在当前终端显示一次性绑定码。在登录页选择「绑定或恢复管理员验证器」，输入账号、密码和绑定码，按页面提示添加验证器并保存恢复码，再登录。管理员可在运营工作台签发邀请码和分配权限。[账号与邀请说明](../../docs/accounts.md)

## 放入第一本书

默认的宿主机目录是 `./library`。已有有声书目录时，在仓库根目录的 `.env` 写入 `AB_LIBRARY_DIR=/绝对路径/有声书`，然后运行 `docker compose up -d` 应用挂载。容器内统一从 `/srv/audiobook/library` 只读访问。确保 worker（UID 18002）可遍历目录、读取音频文件。

1. 按书创建子目录，例如 `library/第一本书/01.mp3`。在宿主机书库根目录创建一次身份标记。若根目录已存在标记，请保留它。

   ```bash
   library_root=./library   # 如已设置 AB_LIBRARY_DIR，改为相同的绝对路径
   if [ ! -e "$library_root/.audiobook-root" ]; then
     (set -o noclobber; cat /proc/sys/kernel/random/uuid > "$library_root/.audiobook-root")
     chmod 0444 "$library_root/.audiobook-root"
   fi
   ```

2. 用一条命令创建书库、登记目录，并给指定管理员授予浏览、播放与管理权限。成功后会输出书库 UUID。同一目录和书库名可以重复执行。

   ```bash
   docker compose run --rm -T admin add-library admin '我的有声书'
   ```

3. 登录运营工作台，选择该书库并提交完整扫描。扫描完成后，有播放权限的读者可在书目详情中点「网页播放」。需要下载时单独授予该书库的下载组权限。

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

## 使用原生 App

网页播放使用上面的 HTTPS 入口。原生 App 播放需要独立的 mTLS 端口。先为设备签发客户端证书，将公开的设备 CA 证书链 `ca.pem` 和有效吊销列表 `crl.pem` 放入独立目录。在仓库根目录的 `.env` 中增加：

```dotenv
COMPOSE_FILE=compose.yaml:deploy/docker/compose.app.yaml
AB_APP_TRUST_DIR=/srv/audnext/app-trust
AB_APP_PORT=8444
```

运行 `docker compose up -d` 后，App 使用同一主机名和新端口，提交设备证书与登录令牌。App 端口沿用 `AB_HTTPS_BIND`。通过反向代理对外提供 App 服务时，应将此端口按 TCP 透传。更新吊销列表后运行 `docker compose restart edge`。[设备证书与吊销说明](../stage8/README.md#app-播放入口与下载组)

## 日常维护

| 操作 | 命令 |
| --- | --- |
| 查看服务及初始化任务 | `docker compose ps -a` |
| 查看启动故障 | `docker compose logs --tail=80` |
| 停止，再使用原有数据启动 | `docker compose down`，随后 `docker compose up -d` |
| 从 GitHub 更新 | 完成备份后在原项目目录执行 `git pull --ff-only && bash deploy/docker/pull-image.sh && docker compose up -d` |

请在同一项目目录、使用同一 Compose 项目名管理实例。数据库、扫描入库的音轨与封面、转码产物和安装密钥保存在 Docker 命名卷中。`docker compose down -v` 会删除该项目的命名卷。做停机备份时，保留该项目的命名卷，尤其是 `pg-data`、`media` 和各密钥卷（包括 MFA 和 SMTP），同时保存原始书库、`.env` 与自有证书。[源码部署的停机备份与恢复步骤](backup.md)


## 开发时从本地源码构建镜像

如需测试自己的改动，先执行 `docker build -t audnext-local:dev .`，然后在当前项目的 `.env` 中设置 `AUDNEXT_IMAGE=audnext-local:dev`，再运行 `docker compose up -d`。使用自己的镜像仓库时，也可通过 `AUDNEXT_IMAGE` 指定完整标签或镜像摘要。
