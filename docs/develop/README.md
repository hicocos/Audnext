# 开发与接入

| 页面 | 用途 |
| --- | --- |
| [原生 API 入门](api.md) | 用 [Python 示例](../../api/examples/app.py)验证登录、凭据刷新和书目列表，接入[站内消息](api.md#站内消息和反馈通知)、[最近入库](api.md#用少量请求搭建首页)、[专辑与音频收藏](api.md#专辑与音频收藏)和[书单选集](api.md#书单选集) |
| [播放会话与进度同步](playback.md) | 接入设备证书、逐轨播放、[片头片尾设置](playback.md#按专辑跳过片头片尾)、进度批次、离线队列和冲突处理 |
| [接入 Audiobookshelf 兼容 API](audiobookshelf.md) | [插件配置](../plugins/audiobookshelf.md)、登录示例、分页、播放会话和整书时间 |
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
