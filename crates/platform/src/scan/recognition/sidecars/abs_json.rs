use std::collections::BTreeMap;

use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, MapAccess, Visitor},
};
use serde_json::{Value, value::RawValue};

use super::{Chapter, Source, genres, list, nonempty, series, text};
use crate::scan::abs_import::Seconds;

#[derive(Deserialize)]
struct Marker {
    title: String,
    start: Seconds,
    end: Seconds,
}

fn markers(value: &RawValue, limit: usize) -> Option<Vec<Chapter>> {
    // Reuse the importer's decimal half-up conversion, including numbers
    // just below a millisecond boundary that f64 would round up.
    let rows = serde_json::from_str::<Vec<&RawValue>>(value.get()).ok()?;
    if rows.len() > limit {
        return None;
    }
    rows.into_iter()
        .map(|raw| {
            let marker: Marker = serde_json::from_str(raw.get()).ok()?;
            Some(Chapter {
                title: text(&marker.title, 256)?,
                start_ms: marker.start.millis()?,
                end_ms: marker.end.millis()?,
            })
        })
        .collect()
}

// Exporters can embed a full track inventory. Never materialize unrelated
// fields. Keep exact decimal spelling for chapter times and preserve the
// distinction between null, missing and malformed optional fields.
struct Fields(BTreeMap<String, Box<RawValue>>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Known;
        impl<'de> Visitor<'de> for Known {
            type Value = Fields;
            fn expecting(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                out.write_str("ABS metadata object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Fields, A::Error> {
                let mut fields = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "metadata" | "title" | "description" | "authors" | "narrators"
                        | "series" | "genres" | "tags" | "subtitle" | "explicit" | "chapters" => {
                            fields.insert(key, map.next_value()?);
                        }
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(Fields(fields))
            }
        }
        deserializer.deserialize_map(Known)
    }
}

pub(super) fn read(input: impl std::io::Read, limit: usize) -> serde_json::Result<Source> {
    let Fields(mut fields) = serde_json::from_reader(input)?;
    if let Some(raw) = fields.remove("metadata")
        && let Ok(Fields(nested)) = serde_json::from_str(raw.get())
    {
        fields.extend(nested);
    }
    let get = |key| serde_json::from_str::<Value>(fields.get(key)?.get()).ok();
    let string = |key, len| match get(key)? {
        Value::String(s) => text(&s, len),
        Value::Number(n) => text(&n.to_string(), len),
        _ => None,
    };
    let flag = |key| match get(key)? {
        Value::Bool(b) => Some(b),
        Value::String(s) => s.to_ascii_lowercase().parse().ok(),
        _ => None,
    };
    let array = |key, limit| {
        let raw = get(key)?;
        if raw.is_null() {
            return Some(Vec::new());
        }
        Some(list(
            raw.as_array()?.iter().filter_map(Value::as_str),
            limit,
        ))
    };
    let mut layer = Source::default();
    let data = &mut layer.data;
    data.fields.title = string("title", 512);
    data.fields.description = string("description", 8192).map(Some);
    data.fields.authors = array("authors", 256).and_then(nonempty);
    data.fields.narrators = array("narrators", 256);
    if let Some(entries) = array("series", 324) {
        data.fields.series = Some(Vec::new());
        for entry in entries {
            series(data, &entry, None)
        }
    }
    if let Some(values) = array("genres", 128) {
        genres(data, values);
    }
    if let Some(tags) = array("tags", 128).and_then(nonempty) {
        data.fields.tags = Some(tags);
    }
    data.bibliography.subtitle = string("subtitle", 512);
    data.bibliography.explicit = flag("explicit");
    if let Some(raw) = fields.get("chapters").filter(|v| v.get() != "null") {
        match markers(raw, limit) {
            Some(chapters) => layer.chapters = nonempty(chapters),
            None => layer.invalid_chapters = true,
        }
    }
    Ok(layer)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(value: &str, limit: usize) -> Option<Source> {
        read(value.as_bytes(), limit).ok()
    }
    #[test]
    fn legacy_flat_and_nested_metadata_are_merged() {
        let layer = parse(r##"{"title":"无效旧值","authors":["甲"," 甲 ",null,"乙"],
            "metadata":{"title":"边城","publishedYear":1934,"narrators":["张三"],"series":["经典 #2","经典 #3","文集 #1a"]},
            "chapters":[{"id":7,"title":"第一章","start":0.50049999999999999,"end":1.5005}],
            "tags":["读书"],"genres":["小说","小说"],"ignored":{"test":true}}"##, 5).unwrap();
        assert_eq!(layer.data.fields.title.unwrap(), "边城");
        assert_eq!(layer.data.fields.authors.unwrap(), ["甲", "乙"]);
        assert_eq!(layer.data.fields.narrators.unwrap(), ["张三"]);
        assert_eq!(layer.data.fields.tags.unwrap(), ["读书"]);
        assert_eq!(layer.data.bibliography.genres, ["小说"]);
        assert_eq!(
            serde_json::to_value(&layer.data.bibliography).unwrap(),
            serde_json::json!({"genres":["小说"]})
        );
        assert_eq!(layer.data.fields.series.unwrap(), ["经典", "文集"]);
        assert_eq!(layer.data.sequences["经典"], "2");
        assert_eq!(layer.data.sequences["文集"], "1a");
        assert_eq!(
            layer.chapters.unwrap(),
            [Chapter {
                title: "第一章".into(),
                start_ms: 500,
                end_ms: 1501
            }]
        );
    }
    #[test]
    fn bad_chapters_do_not_discard_valid_fields_or_erase_existing_markers() {
        for raw in [
            r#"{"title":"书","chapters":[{}]}"#,
            r#"{"title":"书","chapters":[{"title":"x","start":-1,"end":1}]}"#,
        ] {
            let layer = parse(raw, 1).unwrap();
            assert!(layer.invalid_chapters);
            assert!(layer.chapters.is_none());
            assert_eq!(layer.data.fields.title.unwrap(), "书");
        }
        let empty = parse(
            r#"{"authors":[],"narrators":[],"chapters":[],"series":[],"tags":[]}"#,
            1,
        )
        .unwrap();
        assert!(empty.chapters.is_none() && !empty.invalid_chapters);
        assert!(empty.data.fields.authors.is_none());
        assert_eq!(empty.data.fields.narrators, Some(vec![]));
        assert_eq!(empty.data.fields.series, Some(vec![]));
        assert!(empty.data.fields.tags.is_none());
    }
}
