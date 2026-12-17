# 第三方书目插件包 v1

新手可从[安装和编写书目插件](../develop/plugins.md)开始。本文描述 `catalog.read` 权限的书目包。使用 `media.restrict` 的 [v2 媒体策略](../develop/plugins.md#媒体策略与书目插件的区别)不提供书目端点。

第三方插件可把读者有权查看的已发布书目整理成 JSON，例如为个人书库工具提供不同的字段名、固定标签匹配或时长排序。管理员上传并检查包信息后即可安装。首次安装和每次更新都会停用包，管理员明确开启后才会提供读取端点。

[下载书库 JSON 导出示例](./catalog-export.abplugin.json)。示例提供 `books` 和 `science-fiction` 两个端点，分别按标题列出书目和按时长列出匹配「科幻」的书目。

内置插件请参阅[人物头像搜索](./avatar-search.md)和[Audiobookshelf 兼容说明](./audiobookshelf.md)。内置插件各自启停，不占用第三方包名额。

## 包格式

单个 `.abplugin.json` 文件应包含一个 UTF-8 JSON 对象，大小上限为 16 KiB。每层对象都会拒绝未知属性和重复键。顶层字段全部必填。

| 字段 | 规则 |
| --- | --- |
| `schema_version` | 整数 `1` |
| `id` | 3–64 个 ASCII 字符，以小写字母开头，后续使用小写字母、数字和单个连字符。`audiobookshelf` 为内置插件保留 |
| `name`、`author` | 1–100 字符 |
| `description` | 1–500 字符 |
| `version` | 最多 128 字符的语义版本，例如 `1.2.0-beta.1`。更新要求版本优先级严格增加，构建元数据不影响优先级 |
| `permissions` | 固定为 `["catalog.read"]`，表示读取当前 Bearer 身份有权查看的已发布书目 |
| `endpoints` | 1–8 个端点，端点名称各不相同 |

名称、作者、描述和匹配值允许 Unicode，首尾不能有空白，也不能包含控制字符。插件包只包含声明数据，运行时不执行代码、外部请求、SQL 或文件操作。每个端点的路径固定为 `/extensions/{id}/{endpoint}`。

## 端点

| 字段 | 规则 |
| --- | --- |
| `name` | 1–48 个 ASCII 字符，以小写字母开头，后续使用小写字母、数字和单个连字符 |
| `limit` | 1–100 的整数，决定默认条数和调用上限 |
| `sort` | `title_asc`、`title_desc`、`duration_asc`、`duration_desc`。同值按书目 ID 升序，时长缺失排在末尾 |
| `match` | 可省略。可声明最多 8 个 `{ "field": "…", "operator": "…", "value": "…" }`，各条件均须满足 |
| `fields` | 至少声明一个 `{ "name": "…", "source": "…" }`。每个名称和来源只使用一次。名称以字母开头，最多 48 个 ASCII 字母、数字或下划线。`constructor` 和 `prototype` 保留 |

`match.field` 可取 `title` 或 `catalog`。`catalog` 检索标题、副标题、作者、演播者、系列、分类、标签及别名中的独立值。`match.operator` 可取 `equals` 或 `contains`。每个 `value` 含 1–128 字符。匹配采用 Unicode 规范化和大小写折叠，标点和通配符按字面值比较。

| `fields.source` | JSON 值 |
| --- | --- |
| `item_id`、`library_id` | UUID 字符串 |
| `title` | 标题字符串 |
| `description` | 简介字符串或 `null` |
| `authors`、`narrators`、`series`、`tags`、`aliases` | 字符串数组，缺失时为空数组 |
| `duration_ms` | 整数或 `null` |
| `availability` | `available`、`processing` 或 `unavailable` |

## 调用读取接口

使用 Audnext 原生访问令牌调用 `GET /extensions/{id}/{endpoint}`。`id` 为已开启的插件包 ID，`endpoint` 为包中声明的端点名称。请求必须带 `Authorization: Bearer <access_token>`，网页会话 Cookie、刷新令牌和 Audiobookshelf 凭据不能用于此接口。

例如，安装并开启示例包后，可以把 `books` 端点的结果保存为文件。

```sh
curl --fail --silent --show-error \
  -H "Authorization: Bearer ${ACCESS_TOKEN}" \
  "${ORIGIN}/extensions/catalog-export/books?limit=20" \
  -o books.json
```

| 可选查询参数 | 规则 |
| --- | --- |
| `limit` | 省略时使用端点的 `limit`，传入值须在 1 到该上限之间 |
| `library_id` | 小写连字符 UUID。按指定书库缩小结果范围，调用者读不到该书库时结果为空 |
| `q` | 1–128 字符，首尾无空白且不含控制字符。追加一个 `catalog` 的 `contains` 条件，与清单中的条件同时生效 |

编码后的查询串上限为 2,048 字节。接口拒绝未知或重复参数。成功返回 `200`，其中 `items` 只包含调用者有权读取的已发布书目，每条书目的键由端点的 `fields` 决定。条数或 1 MiB 的书目 JSON 预算截断结果时，`has_more` 为 `true`。v1 没有游标或后续页。

示例包的 `books` 端点返回形如以下的 JSON。

```json
{
  "items": [
    {
      "id": "10000000-0000-4000-8000-000000000001",
      "library": "10000000-0000-4000-8000-000000000002",
      "book_title": "示例书目",
      "author_names": ["示例作者"],
      "labels": ["科幻"]
    }
  ],
  "has_more": false
}
```

接口在验证凭据前检查路径和启用状态。插件或端点不存在、停用或已卸载时返回 `404 NOT_FOUND`。请求期间插件修订变化也可能返回 `404`。对已启用端点，缺少有效 Bearer 返回 `401 UNAUTHENTICATED`，查询参数无效返回 `400 INVALID_REQUEST`，系统容量或依赖暂不可用返回 `503 TEMPORARY_UNAVAILABLE`。`HEAD` 使用同样的鉴权和查询规则，返回状态和响应头。

完整请求和响应结构见 [Audnext OpenAPI 规范](../../api/openapi.json)中的 `/extensions/{id}/{endpoint}`。

## 管理 API

站点管理员可调用以下端点。POST、PUT 和 DELETE 要求同站 `Origin`。JSON 请求使用 `Content-Type: application/json`。

| 请求 | 请求体或请求头 | 成功结果 |
| --- | --- | --- |
| `GET /api/v1/admin/plugin-packages` | | `{ "items": [已安装包], "app_listener": true 或 false }`，最多 64 个 |
| `POST /api/v1/admin/plugin-packages/inspect` | `{ "package": "文件的原始 JSON 文本" }` | `{ "package": 包信息, "installed": 已安装包或 null, "action": 操作 }` |
| `POST /api/v1/admin/plugin-packages/inspect/link` | `{"url":"公网 HTTPS 直链"}` | 检查结果另含原始文本 `raw` 与 `verified_digest`，详见[直链检查与确认](../develop/plugins.md#用管理-api-安装或更新) |
| `POST /api/v1/admin/plugin-packages` | `{ "package": "原始 JSON 文本", "digest": "检查所得摘要", "expected_revision": null 或 "已安装修订" }` | 已安装包，`enabled` 为 `false` |
| `PUT /api/v1/admin/plugin-packages/{id}` | `{ "enabled": true 或 false, "expected_revision": "已安装修订" }` | 已安装包 |
| `DELETE /api/v1/admin/plugin-packages/{id}` | `If-Match: "已安装修订"`，须含双引号 | `204` |

包信息包含包中声明的字段及 `digest`。摘要是请求中 `package` 字符串 UTF-8 字节的 SHA-256 小写十六进制值，包含原有空白。已安装包还包含 `enabled`、`revision`、`installed_at` 和 `updated_at`。检查返回的 `action` 为 `install`、`update`、`unchanged`（摘要相同）或 `version_conflict`（版本优先级相同或更低）。与已安装包的权限类型不同时返回 `permission_conflict`。安装前用检查返回的修订值，首次安装使用 `null`。摘要、修订或版本冲突返回 `409`，需要重新检查当前状态。安装、更新、启用、停用和卸载成功变更均写入现有管理员审计记录。
