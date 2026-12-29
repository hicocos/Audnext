<div align="center">

<img src="web/public/logo.png" alt="Audnext Logo" width="132" />

# Audnext

**A self-hosted audiobook server with a web player, offline listening and cross-device sync**

<p>
  <a href="https://github.com/hicocos/Audnext/releases/latest"><img src="https://img.shields.io/badge/release-v0.2.3-326fe8?style=flat-square" alt="Release v0.2.3" /></a>
  <a href="https://docs.audnext.com/"><img src="https://img.shields.io/badge/docs-docs.audnext.com-27a979?style=flat-square" alt="Documentation" /></a>
  <a href="https://github.com/hicocos/Audnext/actions/workflows/docker.yml"><img src="https://img.shields.io/badge/docker-amd64%20%7C%20arm64-2496ed?style=flat-square&logo=docker&logoColor=white" alt="Docker amd64 / arm64" /></a>
  <a href="docs/plugins/audiobookshelf.md"><img src="https://img.shields.io/badge/Audiobookshelf-API-6e56cf?style=flat-square" alt="Audiobookshelf API" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-AGPL--3.0-475569?style=flat-square" alt="AGPL-3.0" /></a>
</p>

<p>
  <a href="README.md">简体中文</a> · <strong>English</strong>
</p>

<p>
  <a href="https://audnext.com/en/">Website</a> ·
  <a href="https://docs.audnext.com/">Docs (中文)</a> ·
  <a href="https://docs.audnext.com/docs/reader/clients/">Download apps</a> ·
  <a href="#-quick-start">Quick start</a> ·
  <a href="#-library-layout">Library layout</a> ·
  <a href="CHANGELOG.md">Changelog (中文)</a> ·
  <a href="https://github.com/hicocos/Audnext/releases">Releases</a>
</p>

</div>

## ✨ Features

| Feature | What you can do |
| :--- | :--- |
| **📚&nbsp;Libraries** | Mount your audio folders read-only. Audnext indexes files in place and picks up chapters, cover art and series order. Each book can be scanned as soon as its upload finishes. |
| **🔎&nbsp;Discovery** | Search by title, alias, author or narrator. From a book's details, browse the series in volume order or explore other works by the same author or narrator. |
| **🎧&nbsp;Web player** | Stream the original audio or use HLS transcoding. Jump to a chapter, bookmark a passage, adjust the speed or stop after a few episodes. |
| **📱&nbsp;[Official apps](#-clients)** | Listen on Android, HarmonyOS, iOS, Windows or macOS. Readers with download access can listen offline while their license is valid. |
| **🔖&nbsp;Continue listening** | Pick up on your phone where you left off on your computer. Put a series in a playlist to listen in order. |
| **🔌&nbsp;Audiobookshelf** | Connect a compatible client to manage bookmarks and playlists, sync offline listening and download books when allowed. |
| **👥&nbsp;Access** | Set library access, download rights, device limits and concurrent streams by group. Manage invitations, email verification, points and memberships. |
| **🤖&nbsp;Telegram** | Readers can link accounts, search for books, resume listening, request titles and renew memberships. Operators can reply to requests and send announcements to subscribers. |

**Stable release [v0.2.3](CHANGELOG.md#v023)** adds a shared dashboard for [invitation and renewal codes](docs/accounts.md#邀请码与续期码), Telegram book requests and update checks. The installer below uses the latest stable release by default.

**Deploying from `main`?** Review the [unreleased changes](CHANGELOG.md#未发布) and [database upgrade guide](deploy/README.md#升级到-0075) in Chinese. The new inbox, Telegram notification preferences and Audiobookshelf playback improvements are available on `main` ahead of the next release.

## 🚀 Quick start

On a Linux AMD64 or ARM64 host, run the following command. It allows the installer to use Docker’s official installation script if Docker is missing.

```bash
curl -fsSL https://raw.githubusercontent.com/hicocos/Audnext/main/install.sh -o install-audnext.sh && sudo bash install-audnext.sh install --install-docker
```

1. Choose **1** and press Enter to use HTTP port `8080`, or enter a different port.
2. Enter the absolute path to your audiobooks, or press Enter for `/opt/audnext/library`. The installer prints the URL, installation directory and library path.
3. Open `http://server-ip:port/` to set the site name, administrator account and password. Bind a directory in the admin panel and start a scan.

Anyone who can access a new installation can create the first administrator. Complete setup before opening access. For public use, configure your own [HTTPS reverse proxy](deploy/docker/README.md#一键安装的反向代理).

Run `sudo audnext` or `sudo audnext-manager` to open the menu. Choose **9** to view or change the library mount. Use `sudo audnext update` to back up and update. Existing manual deployments should use the [manual upgrade steps](deploy/docker/README.md#日常维护).

[Installer guide](deploy/docker/README.md#一键安装与管理) · [Manual Docker Compose](deploy/docker/README.md#启动) · [Backup and restore](deploy/docker/backup.md)

## 📂 Library layout

Use one folder per book. Number the audio tracks in playback order. Cover art and a description can go in the same folder.

```text
library/
└── Fiction/
    └── Jane Austen/
        └── Persuasion/
            ├── cover.jpg
            ├── desc.txt
            ├── 01 Chapter One.mp3
            └── 02 Chapter Two.mp3
```

The installer mounts your library read-only at the same absolute path on the host and in the containers. Run `sudo audnext library` to inspect or change it. See [naming and metadata](docs/audiobook-scanning.md) or [importing from Audiobookshelf](docs/abs-import.md).

## 📱 Clients

[Download the app](https://docs.audnext.com/docs/reader/clients/) and enter your library's base URL, such as `https://books.example.org`. On a phone, you can also scan a QR code for the site's HTTPS URL. Sign in with the same library account to sync your progress and favorites.

| Official app (source) | Requirements | Downloads and guides |
| :--- | :--- | :--- |
| **[Android](https://github.com/hicocos/Audnext-App)** | Android 8.0+ | [APK](https://github.com/hicocos/Audnext-App/releases/latest) · [Install or update](https://docs.audnext.com/docs/reader/android/) |
| **[HarmonyOS](https://github.com/hicocos/Audnext-HarmonyOS)** | HarmonyOS NEXT 5.0+ | [Unsigned HAP](https://github.com/hicocos/Audnext-HarmonyOS/releases/latest) · [Sign and install with DevEco Studio](https://docs.audnext.com/docs/reader/harmonyos/) |
| **[iOS](https://github.com/hicocos/AudioBooth-audnext)** | iPhone with iOS 17+ | [Unsigned IPA](https://github.com/hicocos/AudioBooth-audnext/releases/latest) · [Sign or re-sign](https://docs.audnext.com/docs/reader/ios/) |
| **[Windows](https://github.com/hicocos/Audnext-Desktop)** | Windows 10 version 2004 or later, x64 | [EXE installer and portable ZIP](https://github.com/hicocos/Audnext-Desktop/releases/latest) · [Install or update](https://docs.audnext.com/docs/reader/windows/) |
| **[macOS](https://github.com/hicocos/Audnext-Desktop)** | macOS 13+ on Apple Silicon | [macOS ZIP](https://github.com/hicocos/Audnext-Desktop/releases/latest) · [Install and launch](https://docs.audnext.com/docs/reader/macos/) |

The official apps use the same playback and download settings as the web player. If you can sign in but can't play or download books, check [site settings and library permissions](https://docs.audnext.com/docs/reader/clients/#权限).

- **Web** — Open your library URL in a browser to [start listening](https://docs.audnext.com/docs/reader/start/), [adjust playback speed or set a sleep timer](https://docs.audnext.com/docs/reader/player/).
- **Audiobookshelf** — Once an admin enables the [compatibility plugin](docs/plugins/audiobookshelf.md), append `/abs` to the library URL in your client and sign in with a reader account.
- **Custom clients** — See the [native API example](docs/develop/api.md) and [Linux offline reference client](clients/offline/README.md). Playback with a device bearer token requires a [separate endpoint with a client certificate](docs/develop/playback.md).

## 🔌 Extensions

- **[Avatar search](docs/plugins/avatar-search.md)** lets admins look up authors and narrators, check their works and crop a portrait. Uploads and HTTPS image links are also supported.
- **[Telegram bot](docs/telegram.md)** supports voluntary linking, one-time password reset links, audiobook requests and notifications. Operators can require channel or group membership and set a grace period.
- **[Plugins](docs/develop/plugins.md)** can be installed from a file or an HTTPS URL. Start with the [catalog export example](docs/plugins/catalog-export.abplugin.json) or configure playback and download policies by access channel.

## 📚 Documentation

The detailed guides are in Simplified Chinese.

| Guide | Topics |
| :--- | :--- |
| **[Online docs](https://docs.audnext.com/docs/)** · [Reader quick reference](https://docs.audnext.com/audnext-reader.pdf) | Search, playback, downloads and sync |
| **[Docker](deploy/docker/README.md)** · [Native deployment](deploy/README.md) | Installation, storage, domains, certificates and database upgrades |
| **[Accounts](docs/accounts.md)** · [Site messages](docs/accounts.md#站内消息) | Invitations, renewal codes, groups, rewards, sending and recalling messages |
| **[Integration guides](docs/develop/README.md)** · [API directory](docs/develop/reference.md) | [Native OpenAPI](api/openapi.json), [Audiobookshelf OpenAPI](api/audiobookshelf.openapi.json) and offline docs |
| **[Rust backend](docs/backend.md)** · [Web frontend](web/README.md) | Building from source, development and troubleshooting |
| **[Operations](deploy/ops/README.md)** | [Docker builds](https://github.com/hicocos/Audnext/actions/workflows/docker.yml), [releases](https://github.com/hicocos/Audnext/actions/workflows/release.yml), monitoring and recovery |

## 📄 License

[GNU AGPL v3.0](LICENSE) · [hicocos/Audnext](https://github.com/hicocos/Audnext)
