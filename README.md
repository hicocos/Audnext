# Audnext

Audnext 是基于 Rust 与 PostgreSQL 构建的开源有声书服务器，面向个人、家庭及多人共享的自托管场景。管理员可以自动扫描多个书库、整理元数据并邀请读者加入。读者可以在桌面或手机网页上搜索中文书目、收藏和管理书单，通过网页或受信客户端播放并跨设备同步进度。

## 功能

- **书库管理**：扫描本地音频，管理封面、章节、作者、演播者和系列，按书库分配访问权限。
- **邀请与会员**：生成邀请链接，分别设置邀请码有效期、使用次数和注册后的会员期限，支持积分续期。
- **邮件通知**：管理员配置 SMTP，可直接使用中文默认模板，也可自定义验证、欢迎、续期和到期提醒等邮件。
- **播放与下载**：网页播放器默认可用。登录后，读者可在有播放权限的书目详情中点「网页播放」，支持续播、章节跳转、倍速和睡眠定时。原生 App 使用独立的 mTLS 入口。读者获得相应书库的下载组授权后才能下载。
- **插件中心**：按需启用 Audiobookshelf 兼容接口，也可安装第三方声明式插件，按读者已有权限提供书目查询。[插件格式与示例](docs/plugins/README.md) · [Audiobookshelf 兼容范围](docs/plugins/audiobookshelf.md)

## Docker 部署

在装有 Docker Engine 和 Compose 插件的 Linux 主机上运行：

```bash
git clone https://github.com/hicocos/Audnext.git
cd Audnext
mkdir -p library
bash deploy/docker/pull-image.sh && docker compose up -d
```

GitHub Actions 为 Linux amd64 和 arm64 提前构建镜像。安装时只下载当前提交对应的镜像。启动后打开 [https://localhost:8443](https://localhost:8443)。创建首位管理员、挂载有声书目录及使用自己的域名，请见 [Docker 部署指南](deploy/docker/README.md)。

## 在主机上从源码构建

在 Linux 上准备 C 编译和链接工具、Rust 1.96.0、Node.js 24.23.0、Python 3 和 curl。仓库固定了 Rust 依赖及 TypeScript 编译器版本，首次构建需要下载依赖。

```bash
cargo build --release --locked --workspace
bash web/build.sh "$PWD/web/dist"
```

构建生成 `target/release/audiobook-api`、`target/release/audiobook-worker` 和 `web/dist/`。前两者沿用既有二进制名称。部署还需 PostgreSQL 17、Nginx、FFmpeg 和 FFprobe。数据库角色、首次管理员初始化、HTTPS 与媒体目录设置见[单机部署指南](deploy/README.md)。

## 文档

| 我想做什么 | 入口 |
| --- | --- |
| 邀请读者、开通会员和配置通知 | [账号与通知](docs/accounts.md) |
| 为客户端对接接口 | [API 接入指南](api/README.md) · [原生 OpenAPI](api/openapi.json) · [Audiobookshelf 兼容 API](api/audiobookshelf.openapi.json) |
| 配置 Web 或更新中文字体 | [Web 构建说明](web/README.md) |
| 打包发行、备份和恢复 | [发行与运维](deploy/stage8/README.md) |

## 许可证

[GNU Affero General Public License v3.0](LICENSE)
