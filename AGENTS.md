# Audnext 服务端与网页开发参考

## 跨仓库开发与排查

`/opt/audnext-app`（[Android 客户端](https://github.com/hicocos/Audnext-App)）和 `/opt/audnext`（[服务端与网页](https://github.com/hicocos/Audnext)）属于同一个 Audnext 项目，分别使用独立的 Git 仓库。**默认主动查阅另一仓库的相关实现，无需等待用户提醒。** 在独立 Git 工作树中也遵循这条规则，当前任务的代码以所在工作树为准，跨仓库查阅使用上述绝对路径。

- 从 Android 端开始时，先到 `/opt/audnext` 核对 `api/openapi.json`、`docs/develop/`、`crates/platform/src/http/` 和 `web/src/` 中对应的接口、服务端处理和网页调用。
- 从服务端或网页开始时，主动到 `/opt/audnext-app/mobile/src/main/java/com/audnext/reader/` 查看 `data/`、`domain/`、`feature/` 及相关的 `playback/`、`sync/`、`download/`，核对 Android 的请求、响应解析和用户操作。
- 涉及接口、账号、会话、人机验证、头像、权限、播放、进度同步或下载时，必须在确定方案前交叉核对各端的请求参数、返回字段、错误码和权限判断。即使用户只报告一端异常，也要检查其他端是否共用同一流程。修改后验证受影响的端和已有客户端的兼容性。

### 线上问题

本机 `/opt/audnext` 对应 `moyin.cc` 正式站点。排查该站点异常时，先只读核对实际部署版本、服务状态和相关配置，按需对照公开接口（如 `GET /api/v1/site`）、日志和第三方服务的实际返回。区分当前源码与线上运行版本。用户指定其他站点时，以指定站点为准。

跨仓库查阅默认只读。按用户授权范围修改代码、调整线上设置或部署，各仓库分别检查差异、提交和发布。保留已有工作区改动，避免在输出和提交中泄露凭据、密钥或个人数据。
