use std::{env, fmt::Write, fs, path::PathBuf};

use sha2::{Digest, Sha256};

const HEADER: &str = "-- migration: ";
// Released SQLx history is immutable. Add new versions after this prefix.
const PUBLISHED_THROUGH: usize = 61;
const PUBLISHED_SHA256: &str = "4d4df5362ee5289313a549da7afbc2f9c39e2e8a79d59ea5b864e81310d03fdd";

fn main() {
    let dir = "../../migrations";
    println!("cargo:rerun-if-changed={dir}");
    for file in fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "sql") {
            assert!(
                path.ends_with("schema.sql"),
                "append migrations to schema.sql"
            );
        }
    }

    // Split only at reserved headers. Keep every byte of the SQL, including
    // the final newline, so SQLx sees exactly the original checksums.
    let source = fs::read_to_string(format!("{dir}/schema.sql")).unwrap();
    let sections = source
        .strip_prefix(HEADER)
        .expect("missing first migration header");
    let mut published = Sha256::new();
    let mut entries = String::from("&[\n");
    for (index, section) in sections.split(HEADER).enumerate() {
        let version = index + 1;
        let (header, sql) = section
            .split_once('\n')
            .expect("incomplete migration header");
        let name = header
            .strip_prefix(&format!("{version:04}_"))
            .expect("migration versions must be consecutive from 0001");
        assert!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "invalid migration name at version {version}"
        );
        assert!(
            !sql.trim().is_empty() && sql.ends_with('\n') && !sql.contains('\r'),
            "expected non-empty LF-terminated SQL at version {version}"
        );
        if version <= PUBLISHED_THROUGH {
            published.update(HEADER);
            published.update(section);
        }
        let description = name.replace('_', " ");
        writeln!(entries, "({version}, {description:?}, {sql:?}),").unwrap();
    }
    assert_eq!(
        format!("{:x}", published.finalize()),
        PUBLISHED_SHA256,
        "published migrations changed. Append a new section to schema.sql"
    );
    entries.push_str("]\n");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("migrations.rs"), entries).unwrap();
}
