<div align="center">

<img src="https://raw.githubusercontent.com/hicocos/Audnext/main/web/public/apple-touch-icon.png" alt="Audnext Logo" width="132" />

# Audnext

**自托管有声书服务器，支持本地书库管理、网页播放和跨设备续听**

<p>
  <a href="https://github.com/hicocos/Audnext/releases/latest"><img src="https://img.shields.io/badge/release-v0.2.0-326fe8?style=flat-square" alt="Release v0.2.0" /></a>
  <a href="https://docs.audnext.com/"><img src="https://img.shields.io/badge/docs-docs.audnext.com-27a979?style=flat-square" alt="Documentation" /></a>
  <a href="https://github.com/hicocos/Audnext/actions/workflows/docker.yml"><img src="https://img.shields.io/badge/docker-amd64%20%7C%20arm64-2496ed?style=flat-square&logo=docker&logoColor=white" alt="Docker amd64 / arm64" /></a>
  <a href="docs/plugins/audiobookshelf.md"><img src="https://img.shields.io/badge/Audiobookshelf-API-6e56cf?style=flat-square" alt="Audiobookshelf API" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-475569?style=flat-square" alt="AGPL-3.0" /></a>
</p>

<p>
  <strong>简体中文</strong> · <a href="README_EN.md">English</a>
</p>

<p>
  <a href="https://docs.audnext.com/">在线文档</a> ·
  <a href="#-快速部署">快速部署</a> ·
  <a href="#-整理书库">整理书库</a> ·
  <a href="#-连接客户端">连接客户端</a> ·
  <a href="CHANGELOG.md">更新日志</a> ·
  <a href="https://github.com/hicocos/Audnext/releases">Releases</a>
</p>

</div>

## ✨ 核心特性

| 功能模块 | 核心能力 |
| :--- | :--- |
| **📚&nbsp;书库管理** | 挂载本地目录，自动识别书名、卷序、章节和封面。直接读取原音频，多本书一起上传时，先传完的先入库。 |
| **🔎&nbsp;找书** | 按书名、别名、作者、演播者或系列检索。点开作者或演播者姓名，查看书库里还有哪些作品。 |
| **🎧&nbsp;网页播放** | 支持原音频直放和 HLS 转码，可按章节跳转、添加书签、微调倍速，或设为听完几集再停。 |
| **🔖&nbsp;跨端续听** | 手机和电脑同步收听进度。把多卷作品加入同一书单，按顺序连续播放。 |
| **📱&nbsp;客户端接入** | 兼容 Audiobookshelf 客户端，支持书签、播放列表、离线记录同步和按权限下载。 |
| **👥&nbsp;账号与权限** | 按角色组分配书库、播放和下载权限，设置设备与并发上限。支持邀请注册、邮箱验证、积分和会员续期。 |
| **🤖&nbsp;Telegram** | 可选的机器人注册与账号绑定。读者能在私聊中签到、查积分、看听书周报、订阅到期提醒。 |

## 🚀 快速部署

在 Linux 主机上安装 Docker Engine、Compose 插件、Git、Bash、curl 和 Python 3。首次安装可直接使用正式版镜像。

```bash
git clone --branch v0.2.0 https://github.com/hicocos/Audnext.git
cd Audnext
mkdir -p library
bash deploy/docker/pull-image.sh && docker compose up -d
docker compose ps -a
```

1. 按[创建首位管理员](deploy/docker/README.md#创建首位管理员)设置账号和密码。
2. 在部署主机上打开 [https://localhost:8443](https://localhost:8443)。默认只允许本机访问，首次启动使用自签名证书。远程访问见 [HTTPS 与域名配置](deploy/docker/README.md#换端口或使用域名)。
3. 把音频放进 `library/`，按[放入第一本书](deploy/docker/README.md#放入第一本书)创建目录标记，在「管理后台 → 扫描入库」绑定目录并开始扫描。

已有实例请先阅读[停机备份与恢复](deploy/docker/backup.md)，再按[版本升级说明](deploy/docker/README.md#日常维护)更新。

## 📂 整理书库

每本书用一个目录。分集音频按播放顺序编号，封面和简介可以跟音频放在一起。

```text
library/
└── 文学/
    └── 鲁迅/
        └── 呐喊/
            ├── cover.jpg
            ├── desc.txt
            ├── 01 狂人日记.mp3
            └── 02 孔乙己.mp3
```

已有书库可在 `.env` 中设置 `AB_LIBRARY_DIR` 指向原目录，再重新运行 `docker compose up -d`。默认只读挂载，扫描时无需复制整套音频。详见[目录命名与识别规则](docs/audiobook-scanning.md)和[从 Audiobookshelf 迁移](docs/abs-import.md)。

## 📱 连接客户端

| 客户端 | 连接方式 | 使用说明 |
| :--- | :--- | :--- |
| **网页** | 在手机或电脑浏览器打开站点 HTTPS 地址 | [播放器与定时](https://docs.audnext.com/docs/reader/player/) |
| **Audiobookshelf** | 管理员在插件中心启用兼容层。读者打开站点下的 `/abs`，复制完整地址到客户端，用普通读者账号登录 | [兼容范围与设备名额](docs/plugins/audiobookshelf.md) |
| **自建 App** | 用原生 API 登录和浏览书库，播放时使用独立的设备证书入口 | [接入示例](docs/develop/api.md) · [播放与同步](docs/develop/playback.md) |
| **Linux 离线客户端** | 下载获准的书目，离线收听，联网后提交记录 | [参考客户端](clients/offline/README.md) |

## 🔌 扩展能力

- **[人物头像搜索](docs/plugins/avatar-search.md)**　按作者或演播者的名字查找候选图片，对照作品选人，裁剪后保存。也可以上传图片或填写 HTTPS 直链。
- **[Telegram 机器人](docs/telegram.md)**　设置私聊菜单、签到与听书任务。需要限制社群成员访问时，可要求加入指定频道或群组。
- **[插件中心](docs/develop/plugins.md)**　上传插件包或从 HTTPS 直链安装。用[书目导出示例](docs/plugins/catalog-export.abplugin.json)创建 JSON 接口，或为网页与客户端分别设置播放和下载策略。

## 📚 文档导航

| 文档 | 内容 |
| :--- | :--- |
| **[在线文档](https://docs.audnext.com/docs/)** · [听书速查表](https://docs.audnext.com/audnext-reader.pdf) | 找书、播放、下载和跨设备续听 |
| **[Docker 部署](deploy/docker/README.md)** · [单机部署](deploy/README.md) | 安装、目录挂载、域名与证书、数据库升级 |
| **[账号与权限](docs/accounts.md)** | 邀请码、角色组、积分、验证与邮件通知 |
| **[开发与接入](docs/develop/README.md)** · [接口速查](docs/develop/reference.md) | [原生 API](api/openapi.json)、[Audiobookshelf API](api/audiobookshelf.openapi.json) 和离线文档 |
| **[Rust 后端](docs/backend.md)** · [Web 前端](web/README.md) | 源码构建、本地开发和排障 |
| **[发布与运维](deploy/ops/README.md)** | [镜像构建](https://github.com/hicocos/Audnext/actions/workflows/docker.yml)、[版本发布](https://github.com/hicocos/Audnext/actions/workflows/release.yml)、监控和恢复 |

## 📄 开源协议

本项目基于 [GNU AGPL v3.0](LICENSE) 开源 · [hicocos/Audnext](https://github.com/hicocos/Audnext)
