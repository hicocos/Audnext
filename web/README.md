# Audnext Web

React 19、TypeScript、React Router、Base UI、Vite 和 Tailwind CSS 4 构成读者与管理界面。播放器和进度同步队列跨页面保留。账号和书库权限由[服务端](../api/README.md)校验。

## 本地开发

使用 [Node.js 版本文件](.node-version)指定的版本、npm 和 Python 3。从仓库根目录执行以下命令。

```bash
cd web
npm ci
npm run dev
```

打开 `http://localhost:5173/`。Vite 把 `/api`、`/abs` 和 `/extensions` 代理到 `https://localhost:8443`，可配合[本地 Docker 实例](../deploy/docker/README.md)使用。使用其他测试后端时设置 `AUDNEXT_API_TARGET`。若站点使用私有 CA，把签发证书加入 Node 的信任链。

```bash
AUDNEXT_API_TARGET=https://localhost:8443 NODE_EXTRA_CA_CERTS=/path/to/local-ca.pem npm run dev
```

## 验证

在 `web/` 内运行 `npm run check`，依次执行单元测试、构建和四组浏览器测试。浏览器测试使用回环 HTTP 服务、模拟接口及合成音频，不需要生产账号。单独运行浏览器测试前先执行 `npm run build`。

| 命令 | 覆盖范围 |
| --- | --- |
| `npm test` | 查询和游标、媒体定位、分享、下载、搜索记录隔离、权限和设置 |
| `npm run typecheck` | 严格类型检查与未使用代码检查 |
| `npm run test:ui` | 静态资源、登录、书架、通知、管理操作、布局和 axe 规则 |
| `npm run test:geetest` | 注册、验证码、签到、头像上传和失败恢复 |
| `npm run test:player` | 浏览器解码、跨轨播放、进度收据和会话关闭 |
| `npm run test:resilience` | 断网重试、缓存、后台轮询、跨标签页退出和进度补传 |

默认依次查找 `CHROMIUM` 指定的浏览器、`/usr/bin/chromium` 和 Playwright 管理的 Chromium。按需安装浏览器。Linux 下测试媒体播放还需对应的解码器和音频输出。

```bash
./node_modules/.bin/playwright-core install chromium
npm run check

# 可选的跨浏览器验证
./node_modules/.bin/playwright-core install firefox webkit
AUDNEXT_TEST_BROWSER=firefox npm run test:ui
AUDNEXT_TEST_BROWSER=webkit npm run test:player
```

联调时使用隔离服务和测试账号，后端环境见[后端验证指南](../docs/backend.md)。

- 在手机、横屏、桌面及放大字号下用触屏和键盘检查登录、中文输入、导航、对话框焦点和播放器。用真机复核读屏与软键盘。
- 用两个设备测试跨轨播放、断网续听和进度冲突。恢复连接后，按原批次核对回执。撤销书库权限后复查播放和下载。
- 更换账号后确认搜索记录、通知和下载状态相互隔离。用旧版本提交设置或清理记录，确认并发更新得到保留。删除范围见[记录管理](../docs/accounts.md#手动移除记录)。

## 构建和发布

在仓库根目录运行以下命令。缺少工具时，脚本按 `package-lock.json` 安装依赖。

```bash
bash web/build.sh "$PWD/web/dist"
```

`build.sh` 运行类型检查和 Vite 构建。`package-web.py` 生成 `web-build.json`、入口和带 SHA-256 摘要的 `shell.json`。管理端下载的[插件示例](../docs/plugins/catalog-export.abplugin.json)与文档共用源文件。

- `/` 与 `/app/` 使用同一入口。入口和 `/sw.js` 每次重新校验，`/assets/<版本>/` 下的文件可长期缓存。根目录的服务工作线程负责注销旧注册并清理旧离线媒体。
- 在新目录构建后再切换静态目录。为已打开的网页保留上个版本的资源，避免动态加载失败。检查两个入口、静态文件摘要、缓存头以及媒体 Range 请求。详见[发布与回退](../deploy/ops/README.md#切换与回退)。

## 字体与图片

中文优先使用系统字体，缺字时按需加载同源 Noto Sans SC 分片。[字体许可](public/fonts/OFL-NotoSansSC.txt)随分片分发。收听历史空白页的山水插画由 AI 生成，`public/images/` 提供两种尺寸及 AVIF、WebP 版本。缺少书封的条目按书名生成文字封面。

普通构建使用仓库中的现成资源。需要更新字体时，准备 Noto Sans SC 可变字体和 Python 的 `fonttools`、`brotli`。修改折射边缘后可重新生成三张位移图。以下命令在仓库根目录运行。

```bash
python3 web/make-chinese-fonts.py /path/to/NotoSansSC.ttf
node web/make-lenses.mjs
```
