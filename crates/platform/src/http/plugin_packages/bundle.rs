//! Decode one bounded declaration in memory. The registry only ever sees the
//! reviewed JSON, even if the download also contains scripts or other files.
use std::io::{Cursor, Read};

use axum::http::StatusCode;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use sha2::{Digest, Sha256};
use zip::{CompressionMethod, ZipArchive};

use super::{Package, Problem, conflict, manifest, path_hash};

pub(super) const MAX_ARCHIVE_BYTES: usize = 128 * 1024;
const MAX_ENTRIES: usize = 32;
const INVALID_ARCHIVE: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "INVALID_PLUGIN_ARCHIVE",
    "无法读取 ZIP。请使用完整、未加密的普通 ZIP 文件，或直接选择其中的插件 JSON。",
);
const INVALID_MANIFEST_COUNT: Problem = Problem::Domain(
    StatusCode::UNPROCESSABLE_ENTITY,
    "PLUGIN_MANIFEST_COUNT",
    "ZIP 中须有且仅有一份 .abplugin.json。请解压后单独选择要安装的清单。",
);

#[derive(Serialize)]
pub(super) struct Bundle {
    pub raw: String,
    pub package: Package,
    verified_digest: bool,
    file_digest: String,
    file_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest_path: Option<String>,
}

pub(super) fn checked_digest(hash: &str) -> Result<String, Problem> {
    if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(Problem::Domain(
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_PLUGIN_DIGEST",
            "SHA-256 应为 64 位十六进制字符。",
        ));
    }
    Ok(hash.to_ascii_lowercase())
}

pub(super) fn is_archive(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04") || bytes.starts_with(b"PK\x05\x06")
}

impl Bundle {
    pub fn uploaded(encoded: &str, digest: Option<&str>) -> Result<Self, Problem> {
        if encoded.len() > MAX_ARCHIVE_BYTES.div_ceil(3) * 4 {
            return Err(Problem::TooLarge);
        }
        let data = STANDARD.decode(encoded).map_err(|_| INVALID_ARCHIVE)?;
        if !is_archive(&data) {
            return Err(INVALID_ARCHIVE);
        }
        Self::read(data, digest)
    }

    pub fn read(bytes: Vec<u8>, expected: Option<&str>) -> Result<Self, Problem> {
        let file_bytes = bytes.len();
        let zipped = is_archive(&bytes);
        if file_bytes > MAX_ARCHIVE_BYTES || (!zipped && file_bytes > manifest::MAX_PACKAGE_BYTES) {
            return Err(Problem::TooLarge);
        }
        let file_digest = path_hash(&Sha256::digest(&bytes));
        if let Some(expected) = expected
            && checked_digest(expected)? != file_digest
        {
            return Err(conflict(
                "PLUGIN_DIGEST_MISMATCH",
                "文件与指定的 SHA-256 不一致。请核对来源和版本，暂勿安装。",
            ));
        }
        let (bytes, manifest_path) = if zipped {
            let (raw, path) = read_archive(&bytes)?;
            (raw, Some(path))
        } else {
            (bytes, None)
        };
        let raw = String::from_utf8(bytes)
            .map_err(|_| manifest::invalid("请使用 UTF-8 编码的插件 JSON 或 ZIP 文件。"))?;
        if raw.trim_start().starts_with('<') {
            return Err(manifest::invalid(
                "读取到了网页。请复制文件的原始下载地址，或下载后从本地上传。",
            ));
        }
        let package = Package::parse(&raw)?;
        Ok(Self {
            raw,
            package,
            verified_digest: expected.is_some(),
            file_digest,
            file_bytes,
            manifest_path,
        })
    }
}

fn read_archive(bytes: &[u8]) -> Result<(Vec<u8>, String), Problem> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_| INVALID_ARCHIVE)?;
    if zip.len() > MAX_ENTRIES || zip.offset() != 0 {
        return Err(INVALID_ARCHIVE);
    }
    // Check both sets of headers, including duplicate and overlapping entries.
    zip.validate_header_consistency()
        .map_err(|_| INVALID_ARCHIVE)?;
    let mut selected = None;
    for index in 0..zip.len() {
        let entry = zip.by_index_data(index).map_err(|_| INVALID_ARCHIVE)?;
        let name = entry.name().map_err(|_| INVALID_ARCHIVE)?;
        let path = name.strip_suffix('/').unwrap_or(&name);
        if entry.encrypted()
            || entry.is_symlink()
            || entry.enclosed_name().is_none()
            || name.len() > 256
            || name.contains(['\\', ':'])
            || name.chars().any(super::unsafe_character)
            || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        {
            return Err(INVALID_ARCHIVE);
        }
        if !entry.is_file() || !name.to_ascii_lowercase().ends_with(".abplugin.json") {
            continue;
        }
        if selected.is_some() {
            return Err(INVALID_MANIFEST_COUNT);
        }
        if entry.size() > manifest::MAX_PACKAGE_BYTES as u64 {
            return Err(Problem::TooLarge);
        }
        if !matches!(
            entry.compression(),
            CompressionMethod::Stored | CompressionMethod::Deflated
        ) {
            return Err(INVALID_ARCHIVE);
        }
        selected = Some((index, name.into_owned(), entry.size()));
    }
    let (index, name, size) = selected.ok_or(INVALID_MANIFEST_COUNT)?;
    let file = zip.by_index(index).map_err(|_| INVALID_ARCHIVE)?;
    let mut data = Vec::with_capacity(size as usize);
    file.take(manifest::MAX_PACKAGE_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| INVALID_ARCHIVE)?;
    if data.len() as u64 != size {
        return Err(INVALID_ARCHIVE);
    }
    Ok((data, name))
}
