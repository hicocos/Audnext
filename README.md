<div align="center">

<img src="web/public/logo.png" alt="Audnext Logo" width="132" />

# Audnext

**自托管有声书服务器，支持网页播放、离线收听和跨设备续听**

<p>
  <a href="https://github.com/hicocos/Audnext/releases/latest"><img src="https://img.shields.io/badge/release-v0.2.3-326fe8?style=flat-square" alt="Release v0.2.3" /></a>
  <a href="https://docs.audnext.com/"><img src="https://img.shields.io/badge/docs-docs.audnext.com-27a979?style=flat-square" alt="Documentation" /></a>
  <a href="https://github.com/hicocos/Audnext/actions/workflows/docker.yml"><img src="https://img.shields.io/badge/docker-amd64%20%7C%20arm64-2496ed?style=flat-square&logo=docker&logoColor=white" alt="Docker amd64 / arm64" /></a>
  <a href="docs/plugins/audiobookshelf.md"><img src="https://img.shields.io/badge/Audiobookshelf-API-6e56cf?style=flat-square" alt="Audiobookshelf API" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-475569?style=flat-square" alt="AGPL-3.0" /></a>
</p>

<p>
  <strong>简体中文</strong> · <a href="README_EN.md">English</a>
</p>

<p>
  <a href="https://audnext.com/">官网</a> ·
  <a href="https://docs.audnext.com/">在线文档</a> ·
  <a href="https://docs.audnext.com/docs/reader/clients/">客户端下载</a> ·
  <a href="#-快速部署">快速部署</a> ·
  <a href="#-整理书库">整理书库</a> ·
  <a href="CHANGELOG.md">更新日志</a> ·
  <a href="https://github.com/hicocos/Audnext/releases">Releases</a>
</p>

</div>

## ✨ 核心特性

| 功能模块 | 核心能力 |
| :--- | :--- |
| **📚&nbsp;书库管理** | 挂载本地目录，自动识别书名、卷序、章节和封面。直接读取原音频，多本书一起上传时，先传完的先入库。 |
| **🔎&nbsp;找书** | 按书名、别名、作者或演播者找书。从专辑详情按卷序浏览同系列作品，或点开作者和演播者查看其他作品。 |
| **🎧&nbsp;网页播放** | 支持原音频直放和 HLS 转码，可按章节跳转、添加书签、微调倍速，或设为听完几集再停。 |
| **📱&nbsp;[官方客户端](#-连接客户端)** | 支持安卓、鸿蒙、iOS、Windows 和 macOS。有下载权限的读者可在离线许可有效期内断网收听。 |
| **🔖&nbsp;跨端续听** | 手机和电脑同步收听进度。把多卷作品加入同一书单，按顺序连续播放。 |
| **🔌&nbsp;Audiobookshelf** | 兼容 Audiobookshelf 客户端，支持书签、播放列表、离线记录同步和按权限下载。 |
| **👥&nbsp;账号与权限** | 按角色组分配书库、播放和下载权限，设置设备与并发上限。支持邀请注册、邮箱验证、积分和会员续期。 |
| **🤖&nbsp;Telegram** | 在私聊注册、绑定、搜书、继续收听、求书和积分续期。管理员可以回复工单并向订阅读者发送公告。 |

**正式版 [v0.2.3](CHANGELOG.md#v023)** 支持统一管理[邀请码与续期码](docs/accounts.md#邀请码与续期码)、Telegram 求书工单和版本检查。下方的一键安装默认使用最新正式版。

**从 `main` 部署**前请查看[未发布变更](CHANGELOG.md#未发布)和[数据库升级说明](deploy/README.md#升级到-0075)。站内消息、Telegram 通知偏好和 Audiobookshelf 播放改进尚未包含在 v0.2.3 中。

## 🚀 快速部署

在 Linux AMD64 或 ARM64 主机上执行以下命令。缺少 Docker 时，脚本会使用 Docker 官方安装程序。

```bash
curl -fsSL https://raw.githubusercontent.com/hicocos/Audnext/main/install.sh -o install-audnext.sh && sudo bash install-audnext.sh install --install-docker
```

1. 选择 **1 安装 Audnext**。端口默认 `8080`，按回车即可。
2. 输入已有有声书目录的绝对路径，或回车使用 `/opt/audnext/library`。成功后会显示访问地址、安装目录和书库路径。
3. 打开 `http://服务器IP:端口/`，设置站点名称、管理员账号和密码。登录后到「管理后台 → 扫描入库」绑定目录并扫描。

首次打开网页即可创建管理员，请在对外开放前完成设置。直连使用 HTTP，公网访问请自行配置 [HTTPS 反向代理](deploy/docker/README.md#一键安装的反向代理)。

运行 `sudo audnext` 或 `sudo audnext-manager` 打开管理菜单。选 **9 书库目录** 查看或更换挂载，运行 `sudo audnext update` 备份并更新。已有手动部署请继续按[原方式升级](deploy/docker/README.md#日常维护)。

[安装与管理](deploy/docker/README.md#一键安装与管理) · [手动 Docker Compose 部署](deploy/docker/README.md#启动) · [备份与恢复](deploy/docker/backup.md)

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

一键安装时，容器按宿主机的相同绝对路径只读挂载书库。使用 `sudo audnext library` 查看或更换目录。详见[目录命名与识别规则](docs/audiobook-scanning.md)和[从 Audiobookshelf 迁移](docs/abs-import.md)。

## 📱 连接客户端

[下载客户端](https://docs.audnext.com/docs/reader/clients/)后，填写书库根地址，如 `https://books.example.org`。手机上也可以扫描站点的 HTTPS 二维码。用同一书库账号登录即可同步进度和收藏。

| 官方客户端（源码） | 系统要求 | 下载与安装 |
| :--- | :--- | :--- |
| **[安卓](https://github.com/hicocos/Audnext-App)** | Android 8.0+ | [APK](https://github.com/hicocos/Audnext-App/releases/latest) · [安装与升级](https://docs.audnext.com/docs/reader/android/) |
| **[鸿蒙](https://github.com/hicocos/Audnext-HarmonyOS)** | HarmonyOS NEXT 5.0+ | [未签名 HAP](https://github.com/hicocos/Audnext-HarmonyOS/releases/latest) · [用 DevEco Studio 签名安装](https://docs.audnext.com/docs/reader/harmonyos/) |
| **[iOS](https://github.com/hicocos/AudioBooth-audnext)** | iPhone，iOS 17+ | [未签名 IPA](https://github.com/hicocos/AudioBooth-audnext/releases/latest) · [签名与续签](https://docs.audnext.com/docs/reader/ios/) |
| **[Windows](https://github.com/hicocos/Audnext-Desktop)** | Windows 10 版本 2004 及以上，x64 | [安装版 EXE 和便携版 ZIP](https://github.com/hicocos/Audnext-Desktop/releases/latest) · [安装与升级](https://docs.audnext.com/docs/reader/windows/) |
| **[macOS](https://github.com/hicocos/Audnext-Desktop)** | macOS 13+，Apple Silicon | [macOS ZIP](https://github.com/hicocos/Audnext-Desktop/releases/latest) · [安装与首次打开](https://docs.audnext.com/docs/reader/macos/) |

官方客户端与网页共用播放和下载通道。能登录却无法播放或下载时，请检查[站点设置和书库权限](https://docs.audnext.com/docs/reader/clients/#权限)。

- **网页**　用浏览器打开书库网址即可[开始听书](https://docs.audnext.com/docs/reader/start/)，也可以[调整倍速和定时](https://docs.audnext.com/docs/reader/player/)。
- **Audiobookshelf**　管理员启用[兼容插件](docs/plugins/audiobookshelf.md)后，在书库地址末尾加上 `/abs`，用读者账号登录。
- **自建客户端**　参考[原生 API 示例](docs/develop/api.md)和 [Linux 离线参考客户端](clients/offline/README.md)。使用设备 Bearer 令牌播放时，需配置[独立的设备证书入口](docs/develop/playback.md)。

## 🔌 扩展能力

- **[人物头像搜索](docs/plugins/avatar-search.md)**　按作者或演播者的名字查找候选图片，对照作品选人，裁剪后保存。也可以上传图片或填写 HTTPS 直链。
- **[Telegram 机器人](docs/telegram.md)**　支持自愿绑定、一次性密码重置、工单和通知。可选择强制范围、频道及群组加入规则与退群宽限。
- **[插件中心](docs/develop/plugins.md)**　上传插件包或从 HTTPS 直链安装。用[书目导出示例](docs/plugins/catalog-export.abplugin.json)创建 JSON 接口，或按访问通道设置播放和下载策略。

## 📚 文档导航

| 文档 | 内容 |
| :--- | :--- |
| **[在线文档](https://docs.audnext.com/docs/)** · [听书速查表](https://docs.audnext.com/audnext-reader.pdf) | 找书、播放、下载和跨设备续听 |
| **[Docker 部署](deploy/docker/README.md)** · [单机部署](deploy/README.md) | 安装、目录挂载、域名与证书、数据库升级 |
| **[账号与权限](docs/accounts.md)** · [站内消息](docs/accounts.md#站内消息) | 邀请码与续期码、角色组、积分、消息投递和撤回 |
| **[开发与接入](docs/develop/README.md)** · [接口速查](docs/develop/reference.md) | [原生 API](api/openapi.json)、[Audiobookshelf API](api/audiobookshelf.openapi.json) 和离线文档 |
| **[Rust 后端](docs/backend.md)** · [Web 前端](web/README.md) | 源码构建、本地开发和排障 |
| **[发布与运维](deploy/ops/README.md)** | [镜像构建](https://github.com/hicocos/Audnext/actions/workflows/docker.yml)、[版本发布](https://github.com/hicocos/Audnext/actions/workflows/release.yml)、监控和恢复 |

## 📄 开源协议

本项目基于 [GNU AGPL v3.0](LICENSE) 开源 · [hicocos/Audnext](https://github.com/hicocos/Audnext)
