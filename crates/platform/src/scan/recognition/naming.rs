use std::{path::Path, sync::LazyLock};

use regex::Regex;

use super::{Metadata, names, series, text};

static ASIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^| )\[([A-Z0-9]{10})\](?: |$)").unwrap());
static NARRATORS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.+?)\s*[\{｛]([^{}｛｝]+)[\}｝]$").unwrap());
static SEQUENCE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:(vol\.?|volume|book)\s+)?",
        r"([0-9]{1,3}(?:\.[0-9]{1,2})?|\.[0-9]{1,2})(\.?)(?:\s+(.+))?$"
    ))
    .unwrap()
});
static YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\(?([0-9]{4})\)?\s+-\s+(.+)$").unwrap());
static DISC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:cd|disc|disk)\s*([0-9]{1,3})$").unwrap());

pub(in crate::scan) fn disc_folder(value: &str) -> Option<u32> {
    DISC.captures(value)?[1].parse().ok()
}

pub(super) fn stem(path: &str) -> &str {
    Path::new(path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(path)
}

fn sequence(title: &str) -> (String, Option<String>) {
    let mut parts: Vec<_> = title.split(" - ").collect();
    for index in 0..parts.len() {
        let Some(m) = SEQUENCE.captures(parts[index]) else {
            continue;
        };
        let suffix = m.get(4);
        // Keep titles such as "101 Dalmatians" intact.
        if suffix.is_some() && m.get(1).is_none() && m[3].is_empty() {
            continue;
        }
        let number = m[2].parse::<f64>().unwrap().to_string();
        if let Some(s) = suffix {
            parts[index] = s.as_str();
        } else if parts.len() > 1 {
            parts.remove(index);
        } else {
            break;
        }
        return (parts.join(" - "), Some(number));
    }
    (title.to_owned(), None)
}

/// Like ABS, only the book directory and its two closest ancestors name
/// a directory book. Files within the directory are tracks, even if there
/// is just one. Only a file placed directly in the library root names a book.
pub(in crate::scan) fn book_metadata(group: &str, single: bool, parse_subtitle: bool) -> Metadata {
    let path = if single { stem(group) } else { group };
    let mut folders = path.rsplit('/');
    let leaf = folders.next().unwrap_or(path);
    let parent = folders.next();
    let (author, collection) = match folders.next() {
        Some(author) => (Some(author), parent),
        None => (parent, None),
    };
    let mut folder = Metadata::default();
    folder.fields.authors = author.and_then(names);
    let mut title = leaf.trim().to_owned();
    if let Some(m) = ASIN.captures(&title) {
        folder.bibliography.asin = Some(m[1].to_owned());
        title.replace_range(m.get(0).unwrap().range(), " ");
        title = title.trim().to_owned();
    }
    if let Some(m) = NARRATORS.captures(&title) {
        folder.fields.narrators = names(&m[2]);
        title = m[1].trim().to_owned();
    }
    if let Some(collection) = collection {
        let (remaining, number) = sequence(&title);
        title = remaining;
        series(&mut folder, collection, number.as_deref());
    }
    if let Some(m) = YEAR.captures(&title) {
        folder.bibliography.published_year = Some(m[1].to_owned());
        title = m[2].trim().to_owned();
    }
    if parse_subtitle && let Some((name, subtitle)) = title.split_once(" - ") {
        folder.bibliography.subtitle = text(subtitle, 512);
        title = name.to_owned();
    }
    folder.fields.title = text(&title, 512)
        .or_else(|| text(leaf, 512))
        .or_else(|| Some("未命名书目".into()));

    let mut metadata = Metadata::default();
    metadata.overlay_scan(folder, if single { "filename" } else { "directory" });
    metadata
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abs_folder_fields_and_series_variants() {
        for (dir, number) in [
            ("Vol 1 - 1994 - First", "1"),
            ("1994 - First - Volume 2", "2"),
            ("(1994) - Book 3. First", "3"),
            ("Vol. 4 - 1994 - First", "4"),
            ("0.5 - 1994 - First", "0.5"),
            ("005. 1994 - First", "5"),
            ("1994 - First - Vol. 12", "12"),
        ] {
            let group = format!("类别/甲、乙/系列/{dir} {{丙, 丁}} [B002V0QK4C]");
            let b = book_metadata(&group, false, false);
            assert_eq!(b.fields.title.as_deref(), Some("First"), "{dir}");
            assert_eq!(b.fields.authors.unwrap(), ["甲", "乙"]);
            assert_eq!(b.fields.narrators.unwrap(), ["丙", "丁"]);
            assert_eq!(b.fields.series.unwrap(), ["系列"]);
            assert_eq!(b.sequences["系列"], number);
            assert_eq!(b.bibliography.asin.as_deref(), Some("B002V0QK4C"));
            assert_eq!(b.bibliography.published_year.as_deref(), Some("1994"));
        }
    }

    #[test]
    fn conservative_folder_parsing() {
        for group in [
            "101 Dalmatians",
            "1984",
            "A-Team {Jane}",
            "First - Subtitle",
            "三体-黑暗森林",
        ] {
            let book = book_metadata(&format!("Author/Series/{group}"), false, false);
            assert_eq!(
                book.fields.title.unwrap(),
                group.trim_end_matches(" {Jane}")
            );
        }
        let m = book_metadata("作者/主标题 - 副标题{甲、乙}", false, true);
        assert_eq!(m.fields.title.as_deref(), Some("主标题"));
        assert_eq!(m.bibliography.subtitle.as_deref(), Some("副标题"));
        assert_eq!(m.fields.narrators.unwrap(), ["甲", "乙"]);
        let m = book_metadata("刘慈欣/三体-黑暗森林{张三}", false, false);
        assert_eq!(m.fields.authors.unwrap(), ["刘慈欣"]);
        assert_eq!(m.fields.title.as_deref(), Some("三体-黑暗森林"));
        let m = book_metadata("三体-黑暗森林{张三}", false, false);
        assert_eq!(m.fields.title.as_deref(), Some("三体-黑暗森林"));
        assert_eq!(m.fields.authors, None);
    }

    #[test]
    fn narrator_comes_from_the_book_directory() {
        for leaf in [
            "三体{张三}",
            "三体 {张三}",
            "三体｛张三｝",
            "三体　{ 张三 }",
        ] {
            let b = book_metadata(&format!("刘慈欣/{leaf}"), false, false);
            assert_eq!(b.fields.title.as_deref(), Some("三体"));
            assert_eq!(b.fields.authors.unwrap(), ["刘慈欣"]);
            assert_eq!(b.fields.narrators.unwrap(), ["张三"]);
            assert_eq!(b.fields.series, None);
            for field in ["title", "authors", "narrators"] {
                assert_eq!(b.sources[field], "directory");
            }
        }
        let b = book_metadata("刘慈欣/三体{张三、李四}", false, false);
        assert_eq!(b.fields.narrators.unwrap(), ["张三", "李四"]);
    }

    #[test]
    fn only_a_root_file_supplies_the_book_filename() {
        let b = book_metadata("独立有声书.m4b", true, false);
        assert_eq!(b.fields.title.as_deref(), Some("独立有声书"));
        assert_eq!(b.sources["title"], "filename");
        assert!(b.fields.authors.is_none());
        let b = book_metadata("作者/原书名.mp3", false, false);
        assert_eq!(b.fields.title.as_deref(), Some("原书名.mp3"));
        assert_eq!(b.sources["title"], "directory");
    }
}
