use std::{collections::BTreeMap, sync::LazyLock};

use regex::Regex;
use roxmltree::{Document, Node, ParsingOptions};

use super::{Metadata, genres, list, nonempty, series, text};

static MARKUP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)</?[a-zA-Z][^<>]*>").unwrap());

fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == key)
        .map(|a| a.value().trim())
}

pub(super) fn parse(value: &str) -> Option<Metadata> {
    let doc = Document::parse_with_options(
        value,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 16_384,
            entity_resolver: None,
        },
    )
    .ok()?;
    let package = doc.root_element();
    if package.tag_name().name() != "package" {
        return None;
    }
    let metadata = package
        .children()
        .find(|n| n.tag_name().name() == "metadata")?;
    let children = || metadata.children().filter(Node::is_element);
    let mut roles = BTreeMap::new();
    let mut calibre = Vec::new();
    let mut calibre_narrators = None;
    for node in children().filter(|n| n.tag_name().name() == "meta") {
        if attr(node, "property") == Some("role")
            && let Some(id) = attr(node, "refines").and_then(|s| s.strip_prefix('#'))
            && let Some(role) = node.text()
        {
            roles.insert(id, role.trim());
        }
        let Some(content) = attr(node, "content") else {
            continue;
        };
        match attr(node, "name") {
            Some("calibre:series") => calibre.push((content, None)),
            Some("calibre:series_index") => {
                if let Some((_, seq)) = calibre.last_mut() {
                    *seq = Some(content);
                }
            }
            Some("calibre:user_metadata:#narrators") => {
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(content)
                    && let Some(arr) = value["#value#"].as_array()
                {
                    calibre_narrators = nonempty(list(arr.iter().filter_map(|s| s.as_str()), 256));
                }
            }
            _ => {}
        }
    }

    let mut data = Metadata::default();
    let mut authors = Vec::new();
    let mut narrators = Vec::new();
    let mut subjects = Vec::new();
    let mut tags = Vec::new();
    for node in children() {
        let kind = node.tag_name().name();
        if kind == "description" {
            let raw: String = node
                .descendants()
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect();
            data.fields.description = text(&MARKUP.replace_all(&raw, ""), 8192).map(Some);
            continue;
        }
        let Some(value) = node.text().map(str::trim).filter(|v| !v.is_empty()) else {
            continue;
        };
        match kind {
            "creator" | "contributor" => {
                let role = attr(node, "id")
                    .and_then(|id| roles.get(id).copied())
                    .or_else(|| attr(node, "role"));
                match role {
                    Some("nrt") => narrators.push(value),
                    Some("aut") => authors.push(value),
                    None if kind == "creator" => authors.push(value),
                    _ => {}
                }
            }
            "title" if data.fields.title.is_none() => data.fields.title = text(value, 512),
            "subtitle" => data.bibliography.subtitle = text(value, 512),
            "date" => {
                data.bibliography.published_year = value
                    .split('-')
                    .next()
                    .filter(|s| s.len() == 4 && s.bytes().all(|c| c.is_ascii_digit()))
                    .map(str::to_owned)
            }
            "publisher" => data.bibliography.publisher = text(value, 256),
            "language" => data.bibliography.language = text(value, 64),
            "identifier" => match attr(node, "scheme") {
                Some("ISBN") => data.bibliography.isbn = text(value, 64),
                Some("ASIN") => data.bibliography.asin = text(value, 64),
                _ => {}
            },
            "subject" => subjects.push(value),
            "tag" => tags.push(value),
            _ => {}
        }
    }
    data.fields.authors = nonempty(list(authors, 256));
    data.fields.narrators = nonempty(list(narrators, 256)).or(calibre_narrators);
    genres(&mut data, list(subjects, 128));
    if !tags.is_empty() {
        data.fields.tags = nonempty(list(tags, 128));
    }
    for (name, number) in calibre {
        series(&mut data, name, number)
    }
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_namespaces_roles_and_calibre_series() {
        let data=parse(r##"<opf:package xmlns:opf="http://www.idpf.org/2007/opf" xmlns:dc="http://purl.org/dc/elements/1.1/">
        <opf:metadata><dc:title>天涯</dc:title>
        <dc:creator opf:role="aut">作者</dc:creator>
        <dc:creator id="actor">演员</dc:creator><opf:meta property="role" refines="#actor">nrt</opf:meta>
        <dc:subject>小说</dc:subject><dc:identifier opf:scheme="ISBN">123</dc:identifier>
        <dc:description>&lt;p&gt;甲 &amp; 乙&lt;/p&gt;</dc:description>
        <opf:meta name="calibre:series" content="山海"/><opf:meta name="calibre:series_index" content="4"/>
        </opf:metadata></opf:package>"##).unwrap();
        assert_eq!(data.fields.title.unwrap(), "天涯");
        assert_eq!(data.fields.authors.unwrap(), ["作者"]);
        assert_eq!(data.fields.narrators.unwrap(), ["演员"]);
        assert_eq!(data.bibliography.genres, ["小说"]);
        assert_eq!(data.fields.description.unwrap().unwrap(), "甲 & 乙");
        assert_eq!(data.bibliography.isbn.unwrap(), "123");
        assert_eq!(data.sequences["山海"], "4");
        assert!(parse("<!DOCTYPE package><package><metadata/></package>").is_none());
    }
}
