use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, types::Json};

use super::Error;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Allowlist,
    Blocklist,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EmailFilter {
    pub enabled: bool,
    pub mode: Mode,
    pub keywords: String,
}

impl EmailFilter {
    // Persist one literal per line, in the administrator's original order.
    pub(crate) fn normalize(&mut self) -> Result<(), &'static str> {
        if self.keywords.chars().count() > 4000 {
            return Err("邮箱限制关键词合计不能超过 4,000 个字符");
        }
        let mut seen = HashSet::new();
        let mut keywords = Vec::new();
        for word in self.keywords.split([',', '，', '\n', '\r']).map(str::trim) {
            if word.is_empty() {
                continue;
            }
            if word.len() > 254 || word.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err("每个邮箱关键词不能超过 254 字节，且不能包含空白或控制字符");
            }
            if seen.insert(word.to_lowercase()) {
                keywords.push(word);
            }
        }
        if self.enabled && keywords.is_empty() {
            return Err("启用用户邮箱限制时，请至少填写一个关键词");
        }
        self.keywords = keywords.join("\n");
        Ok(())
    }

    pub(crate) fn check(&self, address: &str) -> Result<(), Error> {
        if !self.enabled {
            return Ok(());
        }
        let address = address.to_lowercase();
        let matched = self.keywords.to_lowercase().lines().any(|word| {
            // A domain entry must not admit lookalikes such as @example.org.evil.
            if word.starts_with('@') && word.len() > 1 {
                address.ends_with(word)
            } else {
                address.contains(word)
            }
        });
        if matched == matches!(self.mode, Mode::Allowlist) {
            Ok(())
        } else {
            Err(Error::EmailRestricted)
        }
    }
}

#[derive(Serialize, sqlx::FromRow)]
pub(crate) struct Policy {
    pub registration_email_required: bool,
    pub email_filter: Json<EmailFilter>,
}

impl Policy {
    // Hold the same lock through code issuance or binding, including signup.
    pub(crate) async fn lock(conn: &mut PgConnection) -> Result<Self, Error> {
        Ok(sqlx::query_as(
            "SELECT registration_email_required,email_filter FROM smtp_settings WHERE singleton FOR SHARE",
        )
        .fetch_one(conn)
        .await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_are_case_insensitive_literals_and_domains_are_exact() {
        let mut filter = EmailFilter {
            enabled: true,
            mode: Mode::Allowlist,
            keywords: " @Gmail.com, ，foo+bar\r\n 123123@，@gmail.com, ".into(),
        };
        filter.normalize().unwrap();
        assert_eq!(filter.keywords, "@Gmail.com\nfoo+bar\n123123@");
        for (address, matched) in [
            ("reader@GMAIL.COM", true),
            ("reader@gmail.com.example", false),
            ("reader@anothergmail.com", false),
            ("abcFOO+BAR@example.org", true),
            ("abcfoooobar@example.org", false),
            ("123123@example.org", true),
            ("reader@example.org", false),
        ] {
            filter.mode = Mode::Allowlist;
            assert_eq!(filter.check(address).is_ok(), matched, "{address}");
            filter.mode = Mode::Blocklist;
            assert_eq!(filter.check(address).is_ok(), !matched, "{address}");
        }
        filter.enabled = false;
        assert!(filter.check("reader@gmail.com").is_ok());
    }

    #[test]
    fn active_filters_require_usable_keywords() {
        let mut filter = EmailFilter {
            enabled: false,
            mode: Mode::Blocklist,
            keywords: String::new(),
        };
        filter.normalize().unwrap();
        filter.enabled = true;
        for invalid in [
            " , \r\n，",
            "two words",
            "a\0b",
            &"a".repeat(255),
            &"a,".repeat(2001),
        ] {
            filter.keywords = invalid.to_owned();
            assert!(filter.normalize().is_err());
        }
    }
}
