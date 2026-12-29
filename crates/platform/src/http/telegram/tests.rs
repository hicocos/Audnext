use super::*;
use cards::{Buttons, clip};

fn binding() -> Binding {
    Binding {
        owner: Uuid::new_v4(),
        chat: 4_500_000_000,
        bot: 5_000_000_001,
    }
}

#[test]
fn token_syntax_rejects_paths_and_oversized_ids() {
    let sample = "5000000001:abcdefghijklmnopqrstuvwxyz_-A1";
    assert_eq!(token_id(sample), Some(5_000_000_001));
    for bad in [
        "",
        "-1",
        "0",
        "01",
        " 1",
        "4503599627370496",
        "@alias",
        "1e8",
        "１",
    ] {
        assert!(numeric_id(bad).is_none());
    }
    for suffix in ["/getMe", "\n", "?x=1", "#", " :", ":", "@", "%2f", "\\x"] {
        assert_eq!(token_id(&format!("{sample}{suffix}")), None);
    }
}

#[test]
fn token_and_buttons_are_bound_to_the_site_account_and_recipient() {
    let key = Key::new(&[0; 32]).unwrap();
    let who = binding();
    let token = "5000000001:abcdefghijklmnopqrstuvwxyz_-A1";
    let mut cipher = key.seal(who, token).unwrap();
    assert_ne!(cipher, key.seal(who, token).unwrap());
    assert_eq!(key.open(who, &cipher).as_deref(), Some(token));
    let buttons = Buttons {
        relay: false,
        key: &key,
        revision: 7,
        binding: who,
        scope: None,
    };
    let data = "cancel:acb51dd0-3e7d-4cb4-bc97-c93720655024";
    let callback = buttons.encode(data);
    assert_eq!(buttons.decode(&callback), Some(data));
    assert_eq!(buttons.decode(&format!("{callback}a")), None);
    assert_eq!(
        Buttons {
            revision: 8,
            ..buttons
        }
        .decode(&callback),
        None
    );
    for other in [
        Binding { chat: 1, ..who },
        Binding { bot: 1, ..who },
        Binding {
            owner: Uuid::new_v4(),
            ..who
        },
    ] {
        assert!(key.open(other, &cipher).is_none());
        assert!(
            Buttons {
                binding: other,
                ..buttons
            }
            .decode(&callback)
            .is_none()
        );
    }
    assert!(Key::new(&[1; 32]).unwrap().open(who, &cipher).is_none());
    cipher[14] ^= 0x10;
    assert!(key.open(who, &cipher).is_none());
}

#[test]
fn command_routing_and_untrusted_text() {
    use commands::{Input, parse};
    assert_eq!(
        parse("/start@AB_bot  register ", "ab_Bot"),
        Some(Input::Register)
    );
    assert_eq!(parse("/start@unrelated_bot", "ab_Bot"), None);
    assert_eq!(parse("绑定", "ab_Bot"), Some(Input::Bind));
    assert_eq!(parse("  ABC-abc ", "bot"), Some(Input::Text("ABC-abc")));
    assert_eq!(parse("x\0y", "bot"), None);
    assert_eq!(clip("🌙\n山\u{202e}海\t经", 5), "🌙 山海…");
    assert_eq!(
        handoff::code_digest("abcd-2345-6efg"),
        handoff::code_digest(" ABCD23456EFG ")
    );
    assert!(handoff::code_digest("ABCD-2345-6EFG").is_some());
    assert!(handoff::code_digest("ABCD-2345-60lG").is_none());
}

#[test]
fn menus_require_safe_defaults_and_single_binding_across_customizations() {
    let menu = menu::Menu::default();
    assert!(menu.valid());
    let mut json = json!(menu);
    let valid =
        |json: &Value| serde_json::from_value::<menu::Menu>(json.clone()).is_ok_and(|m| m.valid());
    json["buttons"][1]["enabled"] = json!(false);
    assert!(!valid(&json));
    json["buttons"][1]["enabled"] = json!(true);
    json["welcome"] = json!("欢迎来到 {站名}\n{公告}\n{联系方式}");
    assert!(valid(&json));
    for text in [
        "{用户名}",
        "{到期时间}",
        "{missing}",
        "{站名}}",
        "{公告}{公告}{公告}{公告}",
        "{站名}\u{202e}",
        "https://api.telegram.org/bot5000000001:abcdefghijklmnopqrstuvwxyz_-A1/getMe",
    ] {
        json["welcome"] = json!(text);
        assert!(!valid(&json));
    }
    let mut json = json!(menu);
    json["buttons"][2] = json["buttons"][1].clone();
    assert!(!valid(&json));
    let mut json = json!(menu);
    for field in ["token", "enabled", "chat_id", "owner_id", "url"] {
        json[field] = json!(true);
        assert!(!valid(&json));
        json.as_object_mut().unwrap().remove(field);
    }
}

#[test]
fn lines_are_opt_in_and_legacy_edits_preserve_the_current_reply() {
    let default = menu::Menu::default();
    assert!(default.line_reply().is_none());
    let mut old = json!(default);
    let mut line = old["buttons"].as_array_mut().unwrap().pop().unwrap();
    assert_eq!(line["id"], "lines");
    let mut current = old.clone();
    line["enabled"] = json!(true);
    line["urls"] = json!([
        "https://reader.example.org/a?b=1#part",
        "https://b.example.org:8443"
    ]);
    current["buttons"].as_array_mut().unwrap().insert(2, line);
    let saved: menu::Menu = serde_json::from_value(current.clone()).unwrap();
    assert!(saved.valid());
    assert_eq!(
        saved.line_reply().unwrap(),
        "https://reader.example.org/a?b=1#part\nhttps://b.example.org:8443"
    );
    current["buttons"][2]["url_prefixes"] = json!(["直连线路：\n", "\nCF线路："]);
    let saved: menu::Menu = serde_json::from_value(current.clone()).unwrap();
    assert!(saved.valid());
    assert_eq!(
        saved.line_reply().unwrap(),
        "直连线路：\nhttps://reader.example.org/a?b=1#part\n\nCF线路：https://b.example.org:8443"
    );
    let mut legacy: menu::Menu = serde_json::from_value(old).unwrap();
    assert!(legacy.needs_lines_button());
    legacy.include_lines_button(&saved);
    assert_eq!(json!(legacy), current);
    assert!(!legacy.needs_lines_button());
    for bad in [
        vec![],
        vec!["http://books.example.org"],
        vec!["https://a.example.org\nhttps://b.example.org"],
        vec!["https://name:password@books.example.org"],
        vec!["https://127.0.0.1"],
        vec!["https://books.example.org"; 200],
    ] {
        let mut invalid = current.clone();
        invalid["buttons"][2]["urls"] = json!(bad);
        invalid["buttons"][2]
            .as_object_mut()
            .unwrap()
            .remove("url_prefixes");
        assert!(
            !serde_json::from_value::<menu::Menu>(invalid)
                .unwrap()
                .valid()
        );
    }
    for prefixes in [
        vec!["错位：\n"],
        vec!["没有分隔符", ""],
        vec!["http://bad.example\n", ""],
        vec!["直连：\n另一行\n", ""],
        vec!["直连\u{202e}：\n", ""],
        vec!["5000000001:abcdefghijklmnopqrstuvwxyz_-A1\n", ""],
    ] {
        let mut invalid = current.clone();
        invalid["buttons"][2]["url_prefixes"] = json!(prefixes);
        assert!(
            !serde_json::from_value::<menu::Menu>(invalid)
                .unwrap()
                .valid()
        );
    }
    let mut invalid = current.clone();
    invalid["buttons"][0]["url_prefixes"] = json!(["站点：\n"]);
    assert!(
        !serde_json::from_value::<menu::Menu>(invalid)
            .unwrap()
            .valid()
    );
    current["buttons"][0]["urls"] = json!(["https://reader.example.org"]);
    assert!(
        !serde_json::from_value::<menu::Menu>(current)
            .unwrap()
            .valid()
    );
}

#[test]
fn line_reply_budget_includes_names_spacing_and_supplementary_characters() {
    let url = "https://a.example.org/";
    let mut data = json!(menu::Menu::default());
    let line = data["buttons"].as_array_mut().unwrap().last_mut().unwrap();
    line["enabled"] = json!(true);
    line["urls"] = json!([url]);
    for units in [4096, 4097] {
        let prefix = format!("🎧{}", "\n".repeat(units - url.len() - 2));
        data["buttons"].as_array_mut().unwrap().last_mut().unwrap()["url_prefixes"] =
            json!([prefix]);
        let parsed: menu::Menu = serde_json::from_value(data.clone()).unwrap();
        assert_eq!(parsed.valid(), units <= 4096);
    }
}

#[test]
fn keyboards_and_rendered_templates_are_scoped_to_the_reader() {
    let key = Key::new(&[1; 32]).unwrap();
    let buttons = Buttons {
        relay: false,
        key: &key,
        revision: 9,
        binding: binding(),
        scope: Some(Uuid::new_v4()),
    };
    for action in [
        "checkin:2026-12-16",
        "pay:8a1d908b-5a8e-454f-8c9c-d820deb96acb",
        "pick:8a1d908b5a8e454f8c9cd820deb96acb:2",
        "discover:8a1d908b-5a8e-454f-8c9c-d820deb96acb",
    ] {
        let data = buttons.encode(action);
        assert!(data.len() <= 64);
        assert_eq!(buttons.decode(&data), Some(action));
        assert_eq!(
            Buttons {
                scope: None,
                ..buttons
            }
            .decode(&data),
            None
        );
        assert_eq!(
            Buttons {
                scope: Some(Uuid::new_v4()),
                ..buttons
            }
            .decode(&data),
            None
        );
    }
    let site = pg::accounts::Rules {
        version: 1,
        name: "测试{积分}".into(),
        announcement: "".into(),
        help: "".into(),
        contact: "".into(),
        registration: "invite".into(),
        maintenance: false,
        scanner_parse_subtitle: None,
        default_group_id: Uuid::new_v4(),
    };
    let reader = menu::Person {
        name: "Read{站名}",
        balance: 34,
        expiry: Some("2026-12-31T20:30:00Z".parse().unwrap()),
    };
    assert_eq!(
        menu::render(
            "{站名}\n{用户名} · {积分} · {到期时间}",
            &site,
            Some(&reader),
            true
        ),
        "测试{积分}\nRead{站名} · 34 · 2027-01-01 04:30"
    );
    assert_eq!(
        menu::render("{积分}", &site, Some(&reader), false),
        "未开放"
    );
}

#[test]
fn legacy_menus_commands_and_modern_service_controls() {
    use commands::{Input, parse};
    let mut before = json!(menu::Menu::default());
    before.as_object_mut().unwrap().remove("services");
    let upgraded: menu::Menu = serde_json::from_value(before).unwrap();
    assert!(upgraded.valid());
    assert!(
        !upgraded.services.password_reset
            && !upgraded.services.ticket_admin
            && !upgraded.services.referrals
            && !upgraded.services.auto_renew
    );
    for (raw, want) in [
        ("/start bind_TG-abc", Input::Pair("TG-abc")),
        ("/bind TG-abc", Input::Pair("TG-abc")),
        ("/search@readerbot 三体", Input::Command("search", "三体")),
        ("/start invite_bad", Input::Start),
        ("退订通知", Input::Command("news_off", "")),
        ("退订", Input::Command("unsubscribe", "")),
        ("退出排行榜", Input::Command("board_off", "")),
        ("关闭自动续期", Input::Command("auto_off", "")),
        ("🎯 签到", Input::Command("checkin", "")),
        ("👑 创建账户", Input::Register),
        ("🏠 用户首页", Input::Start),
        ("/admin_requests", Input::Command("queue", "")),
        (
            "/request 书名\n演播者",
            Input::Command("request", "书名\n演播者"),
        ),
        ("/pay attacker", Input::Command("unknown", "")),
    ] {
        assert_eq!(parse(raw, "readerBot"), Some(want))
    }
    for image in [
        "file:///etc/hosts",
        "https://a:abc@example.org/",
        "http://example.org/image.jpg",
    ] {
        let mut menu = menu::Menu::default();
        menu.services.welcome_image = image.into();
        assert!(!menu.valid());
    }
}

#[test]
fn private_command_menu_tracks_role_and_service_switches() {
    use transport::ChatMenu;
    let mut menu = menu::Menu::default();
    menu.services.ticket_admin = true;
    menu.services.search = false;
    let names = |kind: ChatMenu, menu: &menu::Menu| {
        kind.commands(menu)
            .iter()
            .map(|c| c["command"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let guest = names(ChatMenu::Guest, &menu);
    let member = names(ChatMenu::Member, &menu);
    let operator = names(ChatMenu::Operator, &menu);
    assert!(guest.iter().any(|c| c == "bind"));
    assert!(!guest.iter().any(|c| c == "requests" || c == "admin"));
    assert!(member.iter().any(|c| c == "request"));
    assert!(
        !member
            .iter()
            .any(|c| c == "search" || c == "admin_requests")
    );
    assert!(operator.iter().any(|c| c == "admin_requests"));
    assert!(!operator.iter().any(|c| c == "checkin" || c == "bind"));
    menu.services.requests = false;
    assert!(
        !names(ChatMenu::Operator, &menu)
            .iter()
            .any(|c| c.starts_with("admin"))
    );
}

mod portal;
