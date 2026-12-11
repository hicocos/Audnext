# 第三方插件包 v1

第三方插件可把读者有权查看的已发布书目整理成 JSON，例如为个人书库工具提供不同的字段名、固定标签匹配或时长排序。管理员上传并检查包信息后即可安装。首次安装和每次更新都会停用包，管理员明确开启后才会提供读取端点。

[下载书库 JSON 导出示例](./catalog-export.abplugin.json)。示例提供 `books` 和 `science-fiction` 两个端点，分别按标题列出书目和按时长列出匹配「科幻」的书目。

内置插件的连接方式见 [Audiobookshelf 兼容说明](./audiobookshelf.md)。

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
| `name` | 1–48 个字符，格式与插件 ID 相同 |
| `limit` | 1–100 的整数，决定默认条数和调用上限 |
| `sort` | `title_asc`、`title_desc`、`duration_asc`、`duration_desc`。同值按书目 ID 升序，时长缺失排在末尾 |
| `match` | 可省略。可声明最多 8 个 `{ "field": "…", "operator": "…", "value": "…" }`，各条件均须满足 |
| `fields` | 至少声明一个 `{ "name": "…", "source": "…" }`。每个名称和来源只使用一次。名称以字母开头，最多 48 个 ASCII 字母、数字或下划线。`constructor` 和 `prototype` 保留 |

`match.field` 可取 `title` 或 `catalog`。`catalog` 检索标题、作者、演播者、系列、标签及别名中的独立值。`match.operator` 可取 `equals` 或 `contains`。每个 `value` 含 1–128 字符。匹配采用 Unicode 规范化和大小写折叠，标点和通配符按字面值比较。

| `fields.source` | JSON 值 |
| --- | --- |
| `item_id`、`library_id` | UUID 字符串 |
| `title` | 标题字符串 |
| `description` | 简介字符串或 `null` |
| `authors`、`narrators`、`series`、`tags`、`aliases` | 字符串数组，缺失时为空数组 |
| `duration_ms` | 整数或 `null` |
| `availability` | `available`、`processing` 或 `unavailable` |

使用现有 B Bearer 访问令牌调用。以下示例把返回的 JSON 保存为文件。

```sh
curl --fail --silent --show-error \
  -H "Authorization: Bearer ${ACCESS_TOKEN}" \
  "${ORIGIN}/extensions/catalog-export/books?limit=20" \
  -o books.json
```

可选参数 `limit` 只能下调条数，`library_id` 按书库 UUID 缩小范围，`q` 增加一个在 `catalog` 检索的 `contains` 条件。其他参数和重复参数会被拒绝。响应包含 `items` 和 `has_more`。`items` 中的每个对象只包含端点配置映射的字段。条数或 1 MiB 的书目 JSON 上限截断结果时，`has_more` 为 `true`。v1 返回一个有界结果集。

停用、卸载或不存在的端点返回 `404`。已开启端点的请求必须携带 Bearer 凭据，即使同时登录了网页版。单次查询始终按调用者的读权限限制结果。

## 管理 API

站点管理员可调用以下端点。POST、PUT 和 DELETE 要求同站 `Origin`。JSON 请求使用 `Content-Type: application/json`。

| 请求 | 请求体或请求头 | 成功结果 |
| --- | --- | --- |
| `GET /api/v1/admin/plugin-packages` | | `{ "items": [已安装包] }`，最多 64 个 |
| `POST /api/v1/admin/plugin-packages/inspect` | `{ "package": "文件的原始 JSON 文本" }` | `{ "package": 包信息, "installed": 已安装包或 null, "action": 操作 }` |
| `POST /api/v1/admin/plugin-packages` | `{ "package": "原始 JSON 文本", "digest": "检查所得摘要", "expected_revision": null 或 "已安装修订" }` | 已安装包，`enabled` 为 `false` |
| `PUT /api/v1/admin/plugin-packages/{id}` | `{ "enabled": true 或 false, "expected_revision": "已安装修订" }` | 已安装包 |
| `DELETE /api/v1/admin/plugin-packages/{id}` | `If-Match: "已安装修订"`，须含双引号 | `204` |

包信息包含包中声明的字段及 `digest`。摘要是请求中 `package` 字符串 UTF-8 字节的 SHA-256 小写十六进制值，包含原有空白。已安装包还包含 `enabled`、`revision`、`installed_at` 和 `updated_at`。检查返回的 `action` 为 `install`、`update`、`unchanged`（摘要相同）或 `version_conflict`（版本优先级相同或更低）。安装前用检查返回的修订值，首次安装使用 `null`。摘要、修订或版本冲突返回 `409`，需要重新检查当前状态。安装、更新、启用、停用和卸载成功变更均写入现有管理员审计记录。
