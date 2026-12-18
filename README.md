# Audnext

[最新正式版](https://github.com/hicocos/Audnext/releases/latest) · [镜像构建](https://github.com/hicocos/Audnext/actions/workflows/docker.yml) · [版本发布](https://github.com/hicocos/Audnext/actions/workflows/release.yml)

Audnext 是面向个人、家庭和共享书库的自托管有声书服务器。把音频放入本地目录后，服务器会扫描书目、封面和章节。读者可以在桌面或手机浏览器中搜索、收听、管理书单，并在多台设备间同步进度。

- 支持中文书名、作者、演播者和系列检索，可调整元数据来源和卷序。
- 支持续播、章节跳转、倍速、睡眠定时和书签。下载按书库单独授权。
- 支持邀请注册、角色组、使用限额、会员积分及邮件通知。
- 提供原生 API、可选的 [Telegram 注册与读者自助](docs/telegram.md)、[人物头像搜索](docs/plugins/avatar-search.md)、[Audiobookshelf 兼容接口](docs/develop/audiobookshelf.md)和声明式目录插件。

## 用 Docker 快速启动

单块 HDD 或 SSD 即可部署。系统默认在媒体卷中[预生成并缓存封面缩略图](deploy/docker/README.md#封面缩略图缓存)，每个 API 进程按需使用最多 128 MiB 缩略图内存，磁盘缓存默认上限为 8 GiB，按需占用空间。

在 Linux 主机上安装 Docker Engine、Compose 插件、Git、Bash、curl 和 Python 3，然后运行以下命令。

```bash
git clone https://github.com/hicocos/Audnext.git
cd Audnext
mkdir -p library
bash deploy/docker/pull-image.sh && docker compose up -d
docker compose ps -a
```

安装脚本按当前 Git 提交和主机架构获取预构建镜像，支持 Linux amd64 和 arm64。服务启动后，在本机打开 [https://localhost:8443](https://localhost:8443)。默认只监听回环地址，初次安装会生成自签名证书。

按 [Docker 部署指南](deploy/docker/README.md)创建首位管理员、挂载书库和配置 HTTPS。更新已有实例前，先阅读[停机备份与恢复](deploy/docker/backup.md)。

## 从源码构建

构建需要 Linux、C 编译器和链接器、Rust 1.96.0、Node.js 24.23.0、npm 和 Python 3。首次构建会按锁文件下载依赖。

```bash
cargo build --release --locked --workspace
bash web/build.sh "$PWD/web/dist"
```

生成的 API 和 worker 位于 `target/release/`，网页位于 `web/dist/`。运行服务还需 PostgreSQL 17、Nginx、FFmpeg 和 FFprobe。数据库角色、迁移、媒体存储与更新步骤见[单机部署指南](deploy/README.md)。

## 开发与接入

使用现有 Audiobookshelf 客户端时，管理员先在插件中心启用兼容层，读者将站点地址加上 `/abs` 后登录。兼容端无需设备证书。详见[设备名额与退出方式](docs/plugins/audiobookshelf.md#设备名额)。

开发原生 App 时先用 [Python 联调示例](api/examples/app.py)登录并列出书目，再通过设备证书入口检查播放。只需标准库，密码在终端输入。详情见[原生 API 入门](docs/develop/api.md)。

```bash
python3 api/examples/app.py https://books.example.org reader
```

[播放会话与进度同步](docs/develop/playback.md) · [连接 Audiobookshelf 客户端](docs/develop/audiobookshelf.md) · [安装和编写书目插件](docs/develop/plugins.md) · [接口速查](docs/develop/reference.md) · [生成离线文档](docs/develop/README.md)

## 文档与工具

| 任务 | 入口 |
| --- | --- |
| 整理书库与迁移数据 | [目录与识别规则](docs/audiobook-scanning.md) · [从 Audiobookshelf 导入](docs/abs-import.md) |
| 管理账号和访问范围 | [账号、邀请与权限](docs/accounts.md) |
| 对接 API | [接入指南](api/README.md) · [原生 OpenAPI](api/openapi.json) · [Audiobookshelf OpenAPI](api/audiobookshelf.openapi.json) |
| 开发客户端与插件 | [Linux 离线参考客户端](clients/offline/README.md) · [插件格式与示例](docs/plugins/README.md) · [Audiobookshelf 兼容范围](docs/plugins/audiobookshelf.md) |
| 开发与验证 | [Rust 服务、数据库迁移与排障](docs/backend.md) · [Web 开发与构建](web/README.md) |
| 打包与运维 | [发行包构建](deploy/release/build.sh) · [安装、监控与恢复](deploy/ops/README.md) |

## 许可证

[GNU Affero General Public License v3.0](LICENSE)
