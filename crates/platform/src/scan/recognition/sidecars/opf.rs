use quick_xml::{Reader, Writer, events::Event};
use std::{
    collections::BTreeMap,
    io::{self, BufRead},
};

use roxmltree::{Document, Node, ParsingOptions};

use super::{Metadata, genres, list, nonempty, series, text};

fn attr<'a>(node: Node<'a, '_>, key: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == key)
        .map(|a| a.value().trim())
}

// Only the package and its direct metadata child contribute catalog fields.
// Stream through the manifest and spine without building a node per track,
// retaining the package's namespace declarations for the metadata parser.
pub(super) fn read(input: impl BufRead) -> io::Result<Option<Metadata>> {
    const XML_BYTES: u64 = 8 * 1024 * 1024;
    let mut reader = Reader::from_reader(input.take(XML_BYTES + 1));
    let mut document = Writer::new(Vec::new());
    let mut buffer = Vec::new();
    let mut depth = 0usize;
    let mut metadata = false;
    loop {
        // Bound one token and the selected XML, not the book's inventory.
        reader.get_mut().set_limit(XML_BYTES + 1);
        buffer.clear();
        let event = match reader.read_event_into(&mut buffer) {
            Ok(event) if reader.get_ref().limit() != 0 => event,
            Err(quick_xml::Error::Io(error)) => return Err(io::Error::other(error)),
            _ => return Ok(None),
        };
        let retain = match &event {
            Event::Eof if depth == 0 => break,
            Event::Eof | Event::DocType(_) => return Ok(None),
            Event::Start(element) => {
                if depth == 1 {
                    metadata = element.local_name().as_ref() == "metadata";
                }
                depth += 1;
                depth == 1 || metadata
            }
            Event::End(_) => {
                let Some(parent) = depth.checked_sub(1) else {
                    return Ok(None);
                };
                let keep = depth == 1 || metadata;
                depth = parent;
                if depth == 1 {
                    metadata = false;
                }
                keep
            }
            Event::Empty(element) if depth == 1 => element.local_name().as_ref() == "metadata",
            _ => depth == 0 || metadata,
        };
        if retain {
            document.write_event(event)?;
            if document.get_ref().len() as u64 > XML_BYTES {
                return Ok(None);
            }
        }
    }
    Ok(std::str::from_utf8(document.get_ref()).ok().and_then(parse))
}

fn parse(value: &str) -> Option<Metadata> {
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
            // OPF descriptions may use escaped HTML, CDATA or child elements.
            // Preserve the same source markup accepted in other descriptions.
            let mut raw = String::new();
            for child in node.children() {
                if child.is_element() {
                    raw.push_str(&value[child.range()]);
                } else if child.is_text() {
                    raw.push_str(child.text().unwrap_or_default());
                }
            }
            data.fields.description = text(&raw, 8192).map(Some);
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
    fn stream_large_inventory_and_reject_partial_or_unsafe_xml() {
        let mut xml = String::from(
            r#"<opf:package xmlns:opf="urn:o" xmlns:dc="urn:d"><opf:metadata><dc:title>长书 &amp; 正文</dc:title></opf:metadata><manifest>"#,
        );
        // An ordinary count of files in a long audiobook already exceeds the old node cap.
        for i in 0..6416 {
            xml.push_str(&format!("<item id='a{i}' href='{}'/>\n", "a".repeat(1400)));
        }
        xml.push_str("</manifest><spine></spine></opf:package>");
        assert!(xml.len() > 8 * 1024 * 1024);
        let data = read(xml.as_bytes()).unwrap().unwrap();
        assert_eq!(data.fields.title.as_deref(), Some("长书 & 正文"));
        for bad in [
            "<!DOCTYPE package><package><metadata/></package>",
            "<package><metadata/><manifest>",
            "<package><manifest><metadata/></manifest></package>",
            "<package><metadata/><manifest></spine></package>",
        ] {
            assert!(read(bad.as_bytes()).unwrap().is_none());
        }
    }

    #[test]
    fn keeps_markup_in_descriptions() {
        let input = "<package><metadata><description><![CDATA[<p>河畔</p>]]><h3>故事</h3><p>山 &amp; 水</p></description></metadata></package>";
        let data = read(input.as_bytes()).unwrap().unwrap();
        assert_eq!(
            data.fields.description.unwrap().unwrap(),
            "<p>河畔</p><h3>故事</h3><p>山 &amp; 水</p>"
        );
    }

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
        assert_eq!(data.fields.description.unwrap().unwrap(), "<p>甲 & 乙</p>");
        assert_eq!(
            serde_json::to_value(&data.bibliography).unwrap(),
            serde_json::json!({"genres":["小说"]})
        );
        assert_eq!(data.sequences["山海"], "4");
        assert!(parse("<!DOCTYPE package><package><metadata/></package>").is_none());
    }
}
