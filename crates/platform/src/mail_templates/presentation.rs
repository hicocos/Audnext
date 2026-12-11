use std::{collections::BTreeMap, fmt::Write};

use super::expand;

const CODE_STYLE: &str = "color:#62d7ff;font-family:Consolas,'Courier New',monospace;font-size:20px;font-weight:700;letter-spacing:2px";
const DATE_STYLE: &str = "color:#a8ddff;font-weight:700";

pub(crate) struct Rendered {
    pub subject: String,
    pub plain: String,
    pub html: String,
}

pub(super) fn render(
    subject_template: &str,
    body_template: &str,
    values: &BTreeMap<String, String>,
    public_origin: Option<&str>,
) -> Option<Rendered> {
    let value = |key: &str| values.get(key).map(String::as_str);
    let mut subject = String::new();
    expand(subject_template, value, |_, text| {
        subject.extend(text.chars().map(|c| if c.is_control() { ' ' } else { c }));
    })?;
    let mut heading = String::new();
    escape(&mut heading, &subject);

    let mut plain = String::new();
    let mut body = String::new();
    expand(body_template, value, |key, text| {
        plain.push_str(text);
        let style = match key {
            Some("code") => Some(CODE_STYLE),
            Some("expires_at" | "grace_ends_at") => Some(DATE_STYLE),
            _ => None,
        };
        if let Some(style) = style {
            write!(body, r#"<strong style="{style}">"#).unwrap();
        }
        for line in text.split_inclusive('\n') {
            if let Some(line) = line.strip_suffix('\n') {
                escape(&mut body, line);
                body.push_str("<br>");
            } else {
                escape(&mut body, line);
            }
        }
        if style.is_some() {
            body.push_str("</strong>");
        }
    })?;

    let footer_link = public_origin.map_or_else(String::new, |origin| {
        let mut href = String::new();
        escape(&mut href, origin);
        format!(r#"<br><a href="{href}/" style="color:#7fc9ff;text-decoration:underline">访问 Audnext</a>"#)
    });
    let html = format!(
        include_str!("presentation.html"),
        heading = heading,
        body = body,
        footer_link = footer_link
    );
    Some(Rendered {
        subject,
        plain,
        html,
    })
}

fn escape(out: &mut String, text: &str) {
    for c in text.chars() {
        let entity = match c {
            '&' => "&amp;",
            '<' => "&lt;",
            '>' => "&gt;",
            '"' => "&quot;",
            '\'' => "&#39;",
            _ => {
                out.push(c);
                continue;
            }
        };
        out.push_str(entity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_only_expanded_body_variables_and_escapes_all_text() {
        let values = BTreeMap::from([
            ("username".into(), "小林<&\"'>\r\n{{code}}".into()),
            ("code".into(), "314159".into()),
            ("expires_at".into(), "2027-01-15 12:00 UTC".into()),
            ("grace_ends_at".into(), "2027-01-22 12:00 UTC".into()),
        ]);
        let mail = render(
            "<验证> {{username}}",
            "你好 {{username}}\n\n314159 / {{code}} / {{code}}\n{{grace_ends_at}}",
            &values,
            Some("https://library.example.invalid"),
        )
        .unwrap();
        assert_eq!(mail.subject, "<验证> 小林<&\"'>  {{code}}");
        assert_eq!(
            mail.plain,
            "你好 小林<&\"'>\r\n{{code}}\n\n314159 / 314159 / 314159\n2027-01-22 12:00 UTC"
        );
        assert!(
            mail.html
                .contains("&lt;验证&gt; 小林&lt;&amp;&quot;&#39;&gt;  {{code}}")
        );
        assert!(mail.html.contains("{{code}}<br><br>314159 / <strong"));
        assert_eq!(mail.html.matches(">314159</strong>").count(), 2);
        assert!(mail.html.contains(">2027-01-22 12:00 UTC</strong>"));
        assert!(!mail.html.contains("2027-01-15"));
        assert!(
            mail.html
                .contains(r#"href="https://library.example.invalid/""#)
        );
    }
}
