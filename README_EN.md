<div align="center">

<img src="web/public/logo.png" alt="Audnext Logo" width="132" />

# Audnext

**A self-hosted audiobook server with a web player and listening progress that follows you across devices**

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
  <a href="https://docs.audnext.com/">Docs (中文)</a> ·
  <a href="#-quick-start">Quick start</a> ·
  <a href="#-library-layout">Library layout</a> ·
  <a href="#-clients">Clients</a> ·
  <a href="CHANGELOG.md">Changelog (中文)</a> ·
  <a href="https://github.com/hicocos/Audnext/releases">Releases</a>
</p>

</div>

## ✨ Features

| Feature | What you can do |
| :--- | :--- |
| **📚&nbsp;Libraries** | Mount your audio folders read-only. Audnext indexes files in place and picks up chapters, cover art and series order. Each book can be scanned as soon as its upload finishes. |
| **🔎&nbsp;Discovery** | Search by title, alias, author, narrator or series. Open an author or narrator to see their other books in your library. |
| **🎧&nbsp;Web player** | Stream the original audio or use HLS transcoding. Jump to a chapter, bookmark a passage, adjust the speed or stop after a few episodes. |
| **🔖&nbsp;Continue listening** | Pick up on your phone where you left off on your computer. Put a series in a playlist to listen in order. |
| **📱&nbsp;Audiobookshelf** | Connect a compatible client to manage bookmarks and playlists, sync offline listening and download books when allowed. |
| **👥&nbsp;Access** | Set library access, download rights, device limits and concurrent streams by group. Manage invitations, email verification, points and memberships. |
| **🤖&nbsp;Telegram** | Readers can link accounts, search books, resume listening, request titles and renew memberships. Operators can reply to requests and send opt-in announcements. |

**New in v0.2.3** — Manage [invitation and renewal codes](docs/accounts.md#邀请码与续期码) together, search for books and handle book requests through the [Telegram bot](docs/telegram.md), and check for updates in the admin dashboard. Before upgrading, read the [release notes](CHANGELOG.md#v023) and [database upgrade guide](deploy/README.md#升级到-0071) in Chinese.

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

| Client | How to connect | Guide |
| :--- | :--- | :--- |
| **Web** | Open the installation URL or your own domain on a phone or computer. | [Player controls](https://docs.audnext.com/docs/reader/player/) |
| **Android** | On Android 8.0 or later, enter your site's HTTPS URL or scan a sign-in QR code. Use the same account to sync progress and favorites. | [Audnext-App](https://github.com/hicocos/Audnext-App) · [Download APK](https://github.com/hicocos/Audnext-App/releases/latest) |
| **Audiobookshelf** | Enable the compatibility plugin in the admin panel. Visit `/abs` on your site, copy the full URL into your client and sign in with a reader account. | [Supported features and devices](docs/plugins/audiobookshelf.md) |
| **Custom app** | Sign in and browse with the native API. Playback uses a separate endpoint with a client certificate. | [API example](docs/develop/api.md) · [Playback and sync](docs/develop/playback.md) |
| **Linux offline client** | Download an authorized book, listen offline and sync when reconnected. | [Reference client](clients/offline/README.md) |

## 🔌 Extensions

- **[Avatar search](docs/plugins/avatar-search.md)** lets admins look up authors and narrators, check their works and crop a portrait. Uploads and HTTPS image links are also supported.
- **[Telegram bot](docs/telegram.md)** supports voluntary linking, one-time password reset links, audiobook requests and notifications. Operators can require channel or group membership and set a grace period.
- **[Plugins](docs/develop/plugins.md)** can be installed from a file or an HTTPS URL. Start with the [catalog export example](docs/plugins/catalog-export.abplugin.json) or configure playback and download policies by client.

## 📚 Documentation

The detailed guides are in Simplified Chinese.

| Guide | Topics |
| :--- | :--- |
| **[Online docs](https://docs.audnext.com/docs/)** · [Reader quick reference](https://docs.audnext.com/audnext-reader.pdf) | Search, playback, downloads and sync |
| **[Docker](deploy/docker/README.md)** · [Native deployment](deploy/README.md) | Installation, storage, domains, certificates and database upgrades |
| **[Accounts](docs/accounts.md)** | Invitations, renewal codes, groups, rewards, verification and email |
| **[Integration guides](docs/develop/README.md)** · [API directory](docs/develop/reference.md) | [Native OpenAPI](api/openapi.json), [Audiobookshelf OpenAPI](api/audiobookshelf.openapi.json) and offline docs |
| **[Rust backend](docs/backend.md)** · [Web frontend](web/README.md) | Building from source, development and troubleshooting |
| **[Operations](deploy/ops/README.md)** | [Docker builds](https://github.com/hicocos/Audnext/actions/workflows/docker.yml), [releases](https://github.com/hicocos/Audnext/actions/workflows/release.yml), monitoring and recovery |

## 📄 License

[GNU AGPL v3.0](LICENSE) · [hicocos/Audnext](https://github.com/hicocos/Audnext) · [L站](https://linux.do/)
