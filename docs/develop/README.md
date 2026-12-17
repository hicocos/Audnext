# 开发与接入

| 页面 | 用途 |
| --- | --- |
| [原生 API 入门](api.md) | 用 [Python 示例](../../api/examples/app.py)验证登录、凭据刷新和书目列表，按指南读取封面 |
| [播放会话与进度同步](playback.md) | 接入设备证书、音轨、进度批次、离线队列和冲突处理 |
| [连接 Audiobookshelf 客户端](audiobookshelf.md) | 兼容入口、登录、分页、播放和整书时间 |
| [安装和编写书目插件](plugins.md) | 安装示例、声明字段、管理版本及排查媒体策略 |
| [接口速查](reference.md) | 按任务找接口、处理错误、导入两份 OpenAPI |

## 生成可搜索的离线文档

在项目根目录使用 Python 3.11 或更高版本运行。构建只读本地文件，输出到独立目录。安装依赖只需一次。

```bash
python3 -m venv .venv
.venv/bin/python -m pip install -r docs/develop/requirements.txt
.venv/bin/python docs/develop/build.py .artifacts/develop
```

打开 `.artifacts/develop/index.html` 即可离线阅读。移动整个目录时保留相对路径。五页位于 `docs/develop/{api,playback,audiobookshelf,plugins,reference}/`，接口深链接形如 `reference/#op-createPlaybackSession`。下载文件放在 `specs/` 和 `examples/`。正文中的补充资料链接指向项目仓库，需联网访问。

速查从 [原生契约](../../api/openapi.json) 和 [ABS 契约](../../api/audiobookshelf.openapi.json) 生成，在浏览器内筛选，不接收账号或向业务服务发请求。修改接口时同步更新契约和示例，再重新构建。正文中单独用反引号标出的 HTTP 方法和路径会自动检查并链接到对应操作。路径占位符须与契约一致。

## 修改后检查

```bash
.venv/bin/python -m pip install -r docs/develop/requirements-check.txt
.venv/bin/python docs/develop/check.py
```

检查包括 OpenAPI 结构、JSON 示例、指南中的请求与契约是否一致、首批事件对应的设备和时间轴、回执摘要、联调脚本在断网后的撤销与回执核对、内部链接和下载文件。检查使用临时输出目录，不会连接业务服务。另见[后端隔离测试](../backend.md#本地检查)。
