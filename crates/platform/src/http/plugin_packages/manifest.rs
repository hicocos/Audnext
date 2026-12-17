use std::collections::BTreeSet;

use axum::http::StatusCode;
use semver::Version;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Policy, Problem};

pub(super) const MAX_PACKAGE_BYTES: usize = 16 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    schema_version: u8,
    pub id: String,
    name: String,
    pub version: Version,
    description: String,
    author: String,
    permissions: [Permission; 1],
    pub endpoints: Vec<Endpoint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<Policy>,
}

#[derive(Deserialize, Serialize)]
enum Permission {
    #[serde(rename = "catalog.read")]
    CatalogRead,
    #[serde(rename = "media.restrict")]
    MediaRestrict,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Endpoint {
    pub name: String,
    pub limit: u16,
    pub sort: Sort,
    #[serde(rename = "match", default)]
    pub filters: Vec<Match>,
    pub fields: Vec<Field>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Sort {
    TitleAsc,
    TitleDesc,
    DurationAsc,
    DurationDesc,
}

impl Sort {
    pub fn order_by(self) -> &'static str {
        match self {
            Self::TitleAsc => "s.title_key COLLATE \"C\", s.item_id",
            Self::TitleDesc => "s.title_key COLLATE \"C\" DESC, s.item_id",
            Self::DurationAsc => "s.duration_ms NULLS LAST, s.item_id",
            Self::DurationDesc => "s.duration_ms DESC NULLS LAST, s.item_id",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Match {
    pub field: MatchField,
    pub operator: MatchOperator,
    pub value: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum MatchField {
    Title,
    Catalog,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum MatchOperator {
    Equals,
    Contains,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Field {
    pub name: String,
    pub source: Source,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Source {
    ItemId,
    LibraryId,
    Title,
    Description,
    Authors,
    Narrators,
    Series,
    Tags,
    Aliases,
    DurationMs,
    Availability,
}

impl Manifest {
    pub fn parse(raw: &str) -> Result<Self, Problem> {
        if raw.len() > MAX_PACKAGE_BYTES {
            return Err(Problem::TooLarge);
        }
        // Some editors prepend a UTF-8 BOM. Ignore it only when parsing:
        // hashes and the bytes returned for confirmation must still match.
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let structure_error = invalid("插件包结构无效，请检查必填字段、字段类型、权限和语义版本。");
        // The typed parser rejects repeated keys, but also accepts positional arrays for structs.
        let manifest: Self = serde_json::from_str(raw).map_err(|_| structure_error)?;
        let value: Value = serde_json::from_str(raw).map_err(|_| structure_error)?;
        if !valid_object_shape(&value) {
            return Err(structure_error);
        }
        if !plugin_id(&manifest.id) {
            return Err(invalid(
                "插件 ID 须为 3–64 字符的小写标识，audiobookshelf 已保留。",
            ));
        }
        if !text(&manifest.name, 100)
            || !text(&manifest.description, 500)
            || !text(&manifest.author, 100)
            || manifest.version.to_string().len() > 128
        {
            return Err(invalid("请检查插件名称、描述、作者和版本长度。"));
        }
        match (
            manifest.schema_version,
            &manifest.permissions,
            &manifest.media,
        ) {
            (1, [Permission::CatalogRead], None) if value.get("media").is_none() => {}
            (2, [Permission::MediaRestrict], Some(policy))
                if value["media"].is_object()
                    && manifest.endpoints.is_empty()
                    && policy.valid() =>
            {
                return Ok(manifest);
            }
            _ => {
                return Err(invalid(
                    "请检查插件包格式版本、权限和媒体规则，媒体策略不能同时声明书目端点。",
                ));
            }
        }
        if !(1..=8).contains(&manifest.endpoints.len()) {
            return Err(invalid("插件须声明 1–8 个端点。"));
        }
        let mut names = BTreeSet::new();
        for endpoint in &manifest.endpoints {
            if !endpoint_name(&endpoint.name) || !names.insert(&endpoint.name) {
                return Err(invalid("端点名称须为互不重复的小写标识，最多 48 字符。"));
            }
            endpoint.validate()?;
        }
        Ok(manifest)
    }
}

fn valid_object_shape(manifest: &Value) -> bool {
    let object_array = |value: &Value| {
        value
            .as_array()
            .is_some_and(|entries| entries.iter().all(Value::is_object))
    };
    manifest.is_object()
        && manifest["endpoints"].as_array().is_some_and(|endpoints| {
            endpoints.iter().all(|endpoint| {
                endpoint.is_object()
                    && object_array(&endpoint["fields"])
                    && endpoint.get("match").is_none_or(object_array)
            })
        })
}

impl Endpoint {
    fn validate(&self) -> Result<(), Problem> {
        if !(1..=100).contains(&self.limit) {
            return Err(invalid("端点的 limit 须为 1–100 的整数。"));
        }
        if self.filters.len() > 8 || self.filters.iter().any(|rule| !text(&rule.value, 128)) {
            return Err(invalid(
                "端点最多接受 8 个匹配条件，每个匹配值须为 1–128 字符。",
            ));
        }
        let mut names = BTreeSet::new();
        let mut sources = BTreeSet::new();
        if self.fields.is_empty()
            || self.fields.iter().any(|field| {
                !field_name(&field.name)
                    || !names.insert(&field.name)
                    || !sources.insert(field.source)
            })
        {
            return Err(invalid("端点须映射至少一个字段，字段名与来源均须唯一。"));
        }
        Ok(())
    }
}

pub(super) fn plugin_id(id: &str) -> bool {
    id.len() >= 3 && slug(id, 64) && id != "audiobookshelf"
}

pub(super) fn endpoint_name(name: &str) -> bool {
    slug(name, 48)
}

pub(super) fn text(value: &str, max_chars: usize) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.chars().count() <= max_chars
        && !value.chars().any(super::unsafe_character)
}

fn slug(value: &str, max_bytes: usize) -> bool {
    value.len() <= max_bytes
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.split('-').all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

fn field_name(name: &str) -> bool {
    name.len() <= 48
        && name.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(name, "constructor" | "prototype")
}

pub(super) fn invalid(message: &'static str) -> Problem {
    Problem::Domain(
        StatusCode::UNPROCESSABLE_ENTITY,
        "INVALID_PLUGIN_PACKAGE",
        message,
    )
}
