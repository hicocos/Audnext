# 安装和编写书目插件

书目插件可以给工具提供自定义字段、固定筛选和排序，只返回当前读者有权浏览的已发布书目。需要分页搜索、播放或同步进度时，请使用[原生 API](api.md)。

## 先试用示例包

1. 下载[书库 JSON 导出示例](../plugins/catalog-export.abplugin.json)。站点管理员进入「管理后台 → 插件中心」，选「上传插件包」并打开文件。也可以用「直链加载」检查公开的 HTTPS 文件。
2. 核对插件 ID、发布者、版本、摘要、权限 `catalog.read` 和端点列表。确认安装后单独启用。**v1 书目包每次更新后都要重新启用。**
3. 使用普通读者的**原生访问令牌**读取书目。请求地址从站点根路径开始，无需 App 证书。网页 Cookie、刷新令牌和 ABS 凭据均不能代替它。

按[用 curl 取得临时访问令牌](api.md#用-curl-取得临时访问令牌)登录，在同一个 Bash 终端运行下面的命令，沿用 `ORIGIN` 和 `ACCESS_TOKEN`。测试结束后再退出。令牌通过标准输入传给 curl，避免出现在命令参数中。

```bash
printf 'Authorization: Bearer %s\n' "$ACCESS_TOKEN" |
  curl --fail --silent --show-error --header @- --get \
    --data-urlencode 'limit=10' --data-urlencode 'q=科幻' \
    "$ORIGIN/extensions/catalog-export/books"
```

| 示例路径 | 返回内容 |
| --- | --- |
| `/extensions/catalog-export/books` | 按标题升序，最多 50 本。字段为 `id`、`library`、`book_title`、`author_names` 和 `labels` |
| `/extensions/catalog-export/science-fiction` | 固定匹配「科幻」，按时长降序，最多 25 本。含 `length_ms`、`availability` 等字段 |

返回的 `items` 可以为空。`has_more=true` 表示达到条数或 1 MiB 的书目数据上限。v1 没有下一页游标，可加 `library_id` 或 `q` 缩小范围。需要遍历全库时使用 `GET /api/v1/items` 和 `next_cursor`。

## 写一个按时长排序的端点

将下面的内容保存为 UTF-8 的 `short-list.abplugin.json`。启用后，`GET /extensions/short-list/books` 按时长从短到长返回最多 20 本书。`id` 对应原生 `item_id`，方便从列表跳到书目详情。

```json
{
  "schema_version": 1,
  "id": "short-list",
  "name": "短篇书目",
  "version": "1.0.0",
  "description": "按音频时长升序列出书目",
  "author": "我的书房",
  "permissions": ["catalog.read"],
  "endpoints": [{
    "name": "books",
    "limit": 20,
    "sort": "duration_asc",
    "fields": [
      {"name":"id","source":"item_id"},
      {"name":"title","source":"title"},
      {"name":"authors","source":"authors"},
      {"name":"duration_ms","source":"duration_ms"}
    ]
  }]
}
```

一个包最多 16 KiB，声明 1–8 个端点，各自的 `limit` 为 1–100。每个 `fields` 内输出名和来源都要唯一。`match` 最多 8 条，所有条件与查询参数同时生效。字段可为空时保留类型，例如缺失时长为 `null`，缺失作者为 `[]`。完整规则见[包格式和字段对照](../plugins/README.md)。

## 用管理 API 安装或更新

这些写请求要求站点管理员身份、与站点完全匹配的 `Origin`，有 JSON 正文时带 `Content-Type: application/json`。普通 App 仅调用启用后的读取端点。

| 顺序 | 请求 | 关键字段 |
| --- | --- | --- |
| 1. 检查本地文件 | `POST /api/v1/admin/plugin-packages/inspect` | `package` 是原始 JSON **字符串**，保留换行和空白。先核对 `action`、`package.digest`、`installed` |
| 1. 或检查直链 | `POST /api/v1/admin/plugin-packages/inspect/link` | 传 `url`，使用公网 HTTPS 443 直链，不跟随跳转。可附 `#sha256=<64 位十六进制摘要>`。保留响应的 `raw`，`verified_digest` 表示是否匹配链接提供的摘要 |
| 2. 确认安装 | `POST /api/v1/admin/plugin-packages` | 仅在 `install` 或 `update` 时提交。传原始文本 `package`、检查所得 `digest`、`expected_revision`。首次传 `null`，更新传 `installed.revision` |
| 3. 启用 | `PUT /api/v1/admin/plugin-packages/{id}` | 传 `enabled: true` 和安装响应的 `revision` 作为 `expected_revision`。再用读者账号验收 |
| 4. 后续维护 | `GET /api/v1/admin/plugin-packages` | 重新获取已安装包和修订。卸载用 `DELETE /api/v1/admin/plugin-packages/{id}`，带值为双引号包裹修订号的 `If-Match` |

直链只在检查时读取一次。确认安装用返回的 `raw`，不要重新序列化解析后的对象。摘要相同时 `action=unchanged`，更新要提高语义版本。同一插件 ID 不能更改权限类型。遇到修订或摘要冲突，请重新检查并确认。

## 媒体策略与书目插件的区别

`schema_version: 2` 使用独立的 `media.restrict` 权限，`endpoints` 必须为空。它能收紧现有权限，不能给读者增加播放或下载权。站点同时最多启用一个媒体策略。已启用的策略更新后立即生效，卸载前需要先停用。

管理员通过 `PUT /api/v1/admin/plugin-packages/{id}/settings` 提交 `expected_revision` 和完整的 `settings`，配置提示文字、打开 App 的 HTTPS 链接和下载页。打开链接最多含一个 `{item_id}`。App 侧见[入口与网页跳转](api.md#从网页打开-app)。

排查读取失败时，先用 `404` 检查包、端点和启用状态，用 `401` 检查凭据类型，遇到 `400` 检查是否重复传参或超过端点上限。媒体返回 `403 MEDIA_CHANNEL_RESTRICTED` 时，再核对站点允许的客户端类型。详见[接口速查](reference.md)。
