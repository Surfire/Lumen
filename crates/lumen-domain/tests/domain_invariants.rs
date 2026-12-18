//! Exhaustive unit, drift-fix, and formal invariant tests (`INV-71..75`) for `lumen-domain`.

use lumen_domain::{
    ai_tools::{
        CLI_TOOL_CATALOG, DESKTOP_TOOL_CATALOG, build_encoded_powershell_command,
        build_posix_launch_script, build_powershell_command, desktop_tool_copies_path,
        posix_single_quoted,
    },
    bookmarks::{
        UrlSchemePolicy, normalize_bookmark_url, parse_chromium_bookmarks_json, search_bookmarks,
        stable_bookmark_id,
    },
    calc::{
        CalcOptions, CurrencyRateSnapshot, evaluate, evaluate_with_options, evaluate_with_rates,
        parse_open_er_json,
    },
    crypto::{base64_decode_strict, base64_encode, sha256_hex},
    double_tap::{
        DEFAULT_MAX_TAP_HOLD_MS, DEFAULT_MAX_TAP_INTERVAL_MS, DEFAULT_TRIGGER_COOLDOWN_MS,
        DoubleTapAction, DoubleTapEventKind, DoubleTapModifier, DoubleTapPhase, DoubleTapState,
    },
    frecency::{FrecencyStore, MAX_GLOBAL_ENTRIES, MAX_QUERY_ENTRIES},
    snippets::{
        LocalDateTime, MAX_SNIPPET_CONTENT_BYTES, MAX_TEMPLATE_CLIPBOARD_BYTES, SnippetLibrary,
        SnippetLoadStatus, SnippetSaveOutcome, bounded_non_empty_text, expand_template,
        truncate_utf8_boundary,
    },
    update_envelope::{
        AntiRollbackState, DeltaPatchMetadata, ENVELOPE_SCHEMA_VERSION, SignedUpdateEnvelope,
        UpdateChannel, UpdateDecision, UpdatePayload, parse_semver, verify_and_evaluate_envelope,
    },
    window_layout::{
        AutoTileLayout, DisplayInfo, Rect, Size, WindowCommand, WindowLayoutPlanner,
        WindowSplitRatio, distribute_1d, parse_window_command,
    },
};
use std::collections::BTreeMap;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn calc_handles_math_unicode_units_plurals_currency_shortcuts_and_inv75_finite_guard() {
    // Math + fullwidth ASCII + operator glyphs
    assert_eq!(evaluate("（１２＋３）×４").unwrap().copy_value, "60");
    assert_eq!(evaluate("200 * 15%").unwrap().copy_value, "30");
    assert_eq!(evaluate("2026-12-08"), None); // ISO date ignored without '='
    assert_eq!(evaluate("=2026-12-08").unwrap().copy_value, "2006");

    // Units: ℃/℉, fullwidth, plural units (liters, secs, mins, hrs)
    assert_eq!(evaluate("100℃ to ℉").unwrap().display, "212 °F");
    assert_eq!(evaluate("32℉ in c").unwrap().display, "0 °C");
    assert_eq!(evaluate("2 liters to ml").unwrap().display, "2,000 mL");
    assert_eq!(evaluate("120 secs to mins").unwrap().display, "2 min");
    assert_eq!(evaluate("2 hrs to mins").unwrap().display, "120 min");
    assert_eq!(evaluate("10 in to cm").unwrap().display, "25.4 cm");

    // 31-currency converter: BOTH bare shortcut ("100 usd" -> CNY) AND explicit pairs
    let bare_usd = evaluate("100 usd").unwrap();
    assert_eq!(bare_usd.display, "724.00 CNY");
    assert_eq!(bare_usd.copy_value, "724.00");

    let bare_cny = evaluate("724 cny").unwrap();
    assert_eq!(bare_cny.display, "100.00 USD");

    let explicit_en = evaluate("$100 to cny").unwrap();
    assert_eq!(explicit_en.display, "724.00 CNY");

    let explicit_zh = evaluate_with_options(
        "100美元换人民币",
        &CurrencyRateSnapshot::fallback(),
        &CalcOptions {
            prefer_chinese: true,
            ..CalcOptions::default()
        },
    )
    .unwrap();
    assert_eq!(explicit_zh.display, "724.00 CNY");
    assert!(explicit_zh.detail.unwrap().contains("内置汇率"));

    // Custom default target currency
    let custom_default = evaluate_with_options(
        "100 usd",
        &CurrencyRateSnapshot::fallback(),
        &CalcOptions {
            default_target_currency: "EUR".into(),
            secondary_target_currency: "USD".into(),
            prefer_chinese: false,
        },
    )
    .unwrap();
    assert_eq!(custom_default.display, "95.00 EUR");

    // INV-75: Non-finite arithmetic and extreme currency overflow MUST return None, never "inf"/"nan"
    assert_eq!(evaluate("10^400"), None);
    assert_eq!(evaluate("1 / 0"), None);
    let mut bad_rates = BTreeMap::new();
    bad_rates.insert("USD".into(), 1e-300);
    bad_rates.insert("CNY".into(), 1e300);
    let extreme_snap = CurrencyRateSnapshot {
        base: "USD".into(),
        rates: bad_rates,
        updated_date: "2026-12-08".into(),
        fetched_at_secs: 1,
        is_fallback: false,
    };
    assert_eq!(evaluate_with_rates("100 usd to cny", &extreme_snap), None);

    // Open ER JSON parser
    let er_json = br#"{"base_code":"USD","time_last_update_utc":"Tue, 08 Dec 2026 00:00:01 +0000","rates":{"USD":1,"CNY":7.2,"EUR":0.9,"JPY":150}}"#;
    let parsed = parse_open_er_json(er_json, 1_760_000_000).unwrap();
    assert_eq!(parsed.updated_date, "2026-12-08");
    assert_eq!(parsed.rates.get("CNY"), Some(&7.2));
}

#[test]
fn snippets_inv73_corruption_safety_and_inv74_utf8_capping_and_single_pass_expansion() {
    let now = LocalDateTime {
        year: 2026,
        month: 12,
        day: 8,
        hour: 9,
        minute: 5,
    };
    // Single-pass non-recursive expansion
    let expanded = expand_template(
        "Date={{date}} Time={{time}} DT={{datetime}} Clip={{clipboard}} Brace={{{date}}}",
        Some("nested {{date}} {{clipboard}}"),
        now,
    );
    assert_eq!(
        expanded,
        "Date=2026-12-08 Time=09:05 DT=2026-12-08 09:05 Clip=nested {{date}} {{clipboard}} Brace={2026-12-08}"
    );

    // INV-74: 16 KiB clipboard & 32 KiB snippet body capping NEVER splits multi-byte UTF-8 scalars
    let cjk = "测".repeat(6000); // 18,000 bytes (3-byte scalars)
    let clip_out = expand_template("{{clipboard}}", Some(&cjk), now);
    assert!(clip_out.len() <= MAX_TEMPLATE_CLIPBOARD_BYTES);
    assert_eq!(clip_out.len() % 3, 0);
    assert!(clip_out.chars().all(|c| c == '测'));

    let emoji = "🚀".repeat(9000); // 36,000 bytes (4-byte scalars)
    let body_out = bounded_non_empty_text(&emoji, MAX_SNIPPET_CONTENT_BYTES).unwrap();
    assert!(body_out.len() <= MAX_SNIPPET_CONTENT_BYTES);
    assert_eq!(body_out.len() % 4, 0);
    assert!(body_out.chars().all(|c| c == '🚀'));

    // Adversarial byte cap at every offset 0..=12 on mixed 1/2/3/4-byte scalars
    let mixed = "aé测🚀b";
    for cap in 0..=mixed.len() + 2 {
        let cut = truncate_utf8_boundary(mixed, cap);
        assert!(cut.len() <= cap);
        assert!(mixed.is_char_boundary(cut.len()));
    }

    // INV-73: Corrupted snippets.json MUST NOT be overwritten by saves or migrations!
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("lumen-domain-snip-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let corrupt_path = dir.join("snippets.json");
    let original_corrupt = b"{corrupt json user data!!";
    fs::write(&corrupt_path, original_corrupt).unwrap();

    let mut lib = SnippetLibrary::load(&corrupt_path);
    assert!(matches!(lib.load_status(), SnippetLoadStatus::Corrupted(_)));
    assert!(lib.is_storage_blocked());
    assert_eq!(
        lib.upsert(None, "hi", "Hello", "world", false, 100),
        SnippetSaveOutcome::StorageBlockedCorrupted
    );
    assert!(lib.mark_legacy_migrated().is_err());
    // Original file bytes MUST be untouched!
    assert_eq!(fs::read(&corrupt_path).unwrap(), original_corrupt);

    // Fresh missing file loads as Missing and persists cleanly
    let fresh_path = dir.join("fresh.json");
    let mut fresh = SnippetLibrary::load(&fresh_path);
    assert_eq!(*fresh.load_status(), SnippetLoadStatus::Missing);
    assert!(matches!(
        fresh.upsert(None, "fapiao", "Invoice", "Tax {{date}}", true, 200),
        SnippetSaveOutcome::Saved(_)
    ));
    assert_eq!(
        fresh.upsert(None, "qa", "Bad", "reserved", false, 201),
        SnippetSaveOutcome::ReservedAlias("qa".into())
    );
    let reloaded = SnippetLibrary::load(&fresh_path);
    assert_eq!(*reloaded.load_status(), SnippetLoadStatus::Loaded);
    assert_eq!(reloaded.snippets().len(), 1);
    assert_eq!(reloaded.search("fapiao", 5)[0].1, 108);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bookmarks_chromium_parser_sha256_ids_url_policy_and_token_search() {
    let json = br#"{
        "roots": {
            "bookmark_bar": {
                "name": "Bookmarks Bar",
                "type": "folder",
                "children": [
                    { "type": "url", "name": "Rust Docs", "url": "https://www.rust-lang.org/learn" },
                    { "type": "url", "name": "Local Spec", "url": "file:///Users/alice/spec.pdf" },
                    { "type": "url", "name": "XSS", "url": "javascript:alert(1)" },
                    { "type": "url", "name": "Userinfo", "url": "https://user:pass@evil.example/" }
                ]
            }
        }
    }"#;

    let with_file =
        parse_chromium_bookmarks_json(json, "Chrome", UrlSchemePolicy::HttpHttpsAndFile);
    assert_eq!(with_file.len(), 2);
    assert_eq!(with_file[0].domain, "rust-lang.org");
    assert_eq!(with_file[0].id.len(), 16);
    assert_eq!(
        with_file[0].id,
        stable_bookmark_id("Chrome", "https://www.rust-lang.org/learn", "Bookmarks Bar")
    );
    assert_eq!(with_file[0].title_tokens, vec!["rust", "docs"]);
    assert_eq!(with_file[0].host_tokens, vec!["rust", "lang", "org"]);
    assert_eq!(with_file[1].domain, "spec.pdf");

    let http_only = parse_chromium_bookmarks_json(json, "Chrome", UrlSchemePolicy::HttpHttpsOnly);
    assert_eq!(http_only.len(), 1);

    assert!(
        normalize_bookmark_url("javascript:alert(1)", UrlSchemePolicy::HttpHttpsAndFile).is_none()
    );
    assert!(
        normalize_bookmark_url("data:text/html,hi", UrlSchemePolicy::HttpHttpsAndFile).is_none()
    );

    let hits = search_bookmarks(&with_file, "rust learn", 5);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].0.title, "Rust Docs");
}

#[test]
fn frecency_privacy_no_plaintext_14d_3d_decay_and_512_query_lru() {
    let mut store = FrecencyStore::new();
    let t0 = 1_700_000_000u64;
    let secret_path = "/Users/alice/Private/TopSecretSalary2026.pdf";
    let secret_query = "salary2026";

    store.note_opened(secret_path, secret_query, t0);
    let json = String::from_utf8(store.to_json_bytes().unwrap()).unwrap();
    // Privacy invariant: zero plaintext path or query substrings in serialized storage!
    assert!(!json.contains("TopSecretSalary2026"));
    assert!(!json.contains("alice"));
    assert!(!json.contains(secret_query));
    assert!(json.contains("file:"));
    assert!(json.contains("q:"));

    // Same query gets global + query affinity boost; unrelated query gets only global boost
    let boost_matched = store.boost(secret_path, secret_query, t0);
    let boost_other = store.boost(secret_path, "unrelated", t0);
    assert!(boost_matched > boost_other);
    assert!(boost_other > 0);

    // After 14 days, boost decays significantly
    let boost_14d = store.boost(secret_path, secret_query, t0 + 14 * 86_400);
    assert!(boost_14d < boost_matched);

    // LRU cap enforcement at 512 for both global and query affinity tables
    for i in 0..600u64 {
        store.note_opened(
            &format!("/tmp/file-{i}.txt"),
            &format!("query-{i}"),
            t0 + i + 1,
        );
    }
    assert_eq!(store.global_len(), MAX_GLOBAL_ENTRIES);
    assert_eq!(store.query_len(), MAX_QUERY_ENTRIES);
    // Earliest evicted, newest retained
    assert_eq!(store.boost("/tmp/file-0.txt", "query-0", t0 + 601), 0);
    assert!(store.boost("/tmp/file-599.txt", "query-599", t0 + 601) > 0);
}

#[test]
fn window_layout_ratio_parser_inv71_water_filling_and_inv72_six_window_cap() {
    // WindowSplitRatio parser + win query parser
    assert_eq!(
        WindowSplitRatio::parse("win 21").unwrap().weights(),
        &[2, 1]
    );
    assert_eq!(
        WindowSplitRatio::parse("win 12").unwrap().weights(),
        &[1, 2]
    );
    assert_eq!(
        WindowSplitRatio::parse("win 73").unwrap().weights(),
        &[7, 3]
    );
    assert_eq!(
        WindowSplitRatio::parse("win 121").unwrap().weights(),
        &[1, 2, 1]
    );
    assert_eq!(
        WindowSplitRatio::parse("win 2:1").unwrap().weights(),
        &[2, 1]
    );
    assert_eq!(
        WindowSplitRatio::parse("win 70:30").unwrap().weights(),
        &[70, 30]
    );
    assert_eq!(
        WindowSplitRatio::parse("win 70：30").unwrap().weights(),
        &[70, 30]
    );
    // Bare fullwidth & multi-byte UTF-8 inputs where byte index 3 falls mid-scalar must never panic!
    assert_eq!(
        WindowSplitRatio::parse("70：30").unwrap().weights(),
        &[70, 30]
    );
    assert_eq!(WindowSplitRatio::parse("2：1").unwrap().weights(), &[2, 1]);
    assert_eq!(WindowSplitRatio::parse("窗口左半"), None);
    assert_eq!(parse_window_command("70：30"), None);
    assert_eq!(parse_window_command("窗口 21"), None);
    assert_eq!(parse_window_command("🚀✨"), None);
    assert_eq!(
        parse_window_command("WIN 70：30"),
        Some(WindowCommand::AutoTileRatio {
            ratio: WindowSplitRatio::new(vec![70, 30]).unwrap()
        })
    );
    assert!(WindowSplitRatio::parse("win 2/1").is_none());
    assert!(WindowSplitRatio::parse("win 95:5").is_none()); // < 10% minimum share
    assert_eq!(
        parse_window_command("win 70:30"),
        Some(WindowCommand::AutoTileRatio {
            ratio: WindowSplitRatio::new(vec![70, 30]).unwrap()
        })
    );

    // INV-71: Iterative water-filling sums exactly to `total` and never over-allocates
    let w = distribute_1d(
        1440.0,
        &[480.0, 480.0, 480.0],
        &[900.0, 480.0, 480.0],
        240.0,
    )
    .unwrap();
    assert_eq!(w.len(), 3);
    assert!((w.iter().sum::<f64>() - 1440.0).abs() < 1e-6);
    assert!(w.iter().all(|&x| x >= 1.0));

    // INV-71: Asymmetric weights triggering water-filling clamp
    let asym = distribute_1d(
        1000.0,
        &[100.0, 400.0, 500.0],
        &[600.0, 400.0, 500.0],
        240.0,
    )
    .unwrap();
    assert!((asym.iter().sum::<f64>() - 1000.0).abs() < 1e-6);
    assert!(asym.iter().all(|&x| x >= 1.0));

    // INV-71: Tight-budget fallback (`remaining < flexible.len()`) stays clamped to `min(min_flex, max(total, 1))`
    let tight = distribute_1d(100.0, &[50.0, 50.0], &[100.0, 50.0], 240.0).unwrap();
    assert_eq!(tight[0], 100.0);
    assert!(tight[1] >= 1.0 && tight[1] <= 100.0);

    // INV-72: Wide landscape display (`>= 2000pt`) yields `min(window_count, 6)` cells
    // even when given a 2-weight ratio for 5 or 6 windows!
    let wide = DisplayInfo {
        frame: Rect::new(0.0, 0.0, 2560.0, 1440.0),
        visible_frame: Rect::new(0.0, 25.0, 2560.0, 1415.0),
    };
    let planner = WindowLayoutPlanner::new(vec![wide]);
    let ratio_21 = WindowSplitRatio::parse("21").unwrap();
    let ratio_121 = WindowSplitRatio::parse("121").unwrap();
    for count in 1..=8 {
        let expected = count.min(6);
        assert_eq!(
            planner
                .auto_tile_layout(count, 0, None)
                .unwrap()
                .cells()
                .len(),
            expected,
            "default autoTile count={count}"
        );
        assert_eq!(
            planner
                .auto_tile_layout(count, 0, Some(&ratio_21))
                .unwrap()
                .cells()
                .len(),
            expected,
            "INV-72: 2-weight ratio autoTile count={count}"
        );
        assert_eq!(
            planner
                .auto_tile_layout(count, 0, Some(&ratio_121))
                .unwrap()
                .cells()
                .len(),
            expected,
            "3-weight ratio autoTile count={count}"
        );
    }

    // Reflow integration check
    let layout = planner.auto_tile_layout(3, 0, Some(&ratio_121)).unwrap();
    assert!(matches!(layout, AutoTileLayout::Columns { .. }));
    let reflowed = planner
        .reflow(
            &layout,
            &[
                Size::new(1200.0, 1415.0),
                Size::new(500.0, 1415.0),
                Size::new(500.0, 1415.0),
            ],
            wide.visible_frame,
        )
        .unwrap();
    assert_eq!(reflowed.len(), 3);
    let total_w: f64 = reflowed.iter().map(|r| r.width).sum();
    assert!((total_w - 2560.0).abs() < 1e-6);
}

#[test]
fn ai_tools_catalog_and_safe_shell_quoting() {
    assert_eq!(DESKTOP_TOOL_CATALOG.len(), 8);
    assert_eq!(CLI_TOOL_CATALOG.len(), 5);
    assert_eq!(
        desktop_tool_copies_path("antigravity-app"),
        Some("Antigravity")
    );
    assert_eq!(desktop_tool_copies_path("vscode-app"), None);

    assert_eq!(posix_single_quoted("a'b $(rm)"), "'a'\\''b $(rm)'");
    let zsh = build_posix_launch_script("/Users/alice/my 'proj'", "/usr/local/bin/dsh", &["tui"]);
    assert!(zsh.starts_with("#!/bin/zsh -l\n"));
    assert!(zsh.contains("exec '/usr/local/bin/dsh' 'tui'"));

    let ps = build_powershell_command(r"C:\Users\alice\proj's", r"C:\Tools\dsh.exe", &["web"]);
    assert_eq!(
        ps,
        r"Set-Location -LiteralPath 'C:\Users\alice\proj''s'; & 'C:\Tools\dsh.exe' 'web'"
    );
    let encoded =
        build_encoded_powershell_command(r"C:\Users\alice\proj's", r"C:\Tools\dsh.exe", &["web"]);
    assert!(!encoded.contains(';'));
    assert!(!encoded.chars().any(char::is_whitespace));
}

#[test]
fn update_envelope_semver_signature_anti_rollback_and_delta_matching() {
    assert!(parse_semver("0.10.0").unwrap() > parse_semver("0.10.0-rc.1").unwrap());
    assert!(parse_semver("0.10.0-rc.2").unwrap() > parse_semver("0.10.0-rc.1").unwrap());
    assert!(parse_semver("0.10.0-alpha.1").unwrap() < parse_semver("0.10.0-alpha.beta").unwrap());
    assert!(parse_semver("01.0.0").is_err());

    let cur_sha = sha256_hex(b"installed-binary-v0.9.9");
    let new_sha = sha256_hex(b"release-binary-v0.10.0");
    let patch_sha = sha256_hex(b"bsdiff-patch");

    let payload = UpdatePayload {
        version: "0.10.0".into(),
        build: "100".into(),
        channel: UpdateChannel::Stable,
        platform: "macos-arm64".into(),
        seq: 42,
        published_at: "2026-12-08T16:00:00Z".into(),
        url: "https://github.com/Surfire/Lumen/releases/download/v0.10.0/Lumen.zip".into(),
        sha256: new_sha.clone(),
        size: 12_000_000,
        notes: "Thunderbolt release".into(),
        delta_patches: vec![DeltaPatchMetadata {
            from_version: "0.9.9".into(),
            from_build: "99".into(),
            from_sha256: cur_sha.clone(),
            patch_url:
                "https://github.com/Surfire/Lumen/releases/download/v0.10.0/0.9.9-to-0.10.0.patch"
                    .into(),
            patch_sha256: patch_sha.clone(),
            patch_size: 420_000,
            algorithm: "bsdiff".into(),
        }],
    };
    let payload_bytes = serde_json::to_vec(&payload).unwrap();
    let fake_sig = [0x5Au8; 64];
    let env = SignedUpdateEnvelope {
        schema_version: ENVELOPE_SCHEMA_VERSION,
        payload_b64: base64_encode(&payload_bytes),
        sig_p256_b64: base64_encode(&fake_sig),
    };
    let env_json = serde_json::to_vec(&env).unwrap();

    let state = AntiRollbackState {
        current_version: "0.9.9".into(),
        current_build: "99".into(),
        installed_sha256: Some(cur_sha),
        last_accepted_seq: 40,
        channel: UpdateChannel::Stable,
        expected_platform: "macos-arm64".into(),
        allow_loopback_urls: false,
    };

    // Valid upgrade selects matching delta patch
    let decision = verify_and_evaluate_envelope(&env_json, &state, |p, s| {
        assert_eq!(p, payload_bytes.as_slice());
        assert_eq!(s, fake_sig.as_slice());
        Ok(())
    })
    .unwrap();
    match decision {
        UpdateDecision::Available {
            payload: dec,
            matched_delta,
        } => {
            assert_eq!(dec.version, "0.10.0");
            assert_eq!(dec.seq, 42);
            assert_eq!(matched_delta.unwrap().patch_sha256, patch_sha);
        }
        other => panic!("expected Available, got {other:?}"),
    }

    // Anti-rollback: lower `seq` MUST be rejected!
    let rollback_state = AntiRollbackState {
        last_accepted_seq: 43,
        ..state.clone()
    };
    let err = verify_and_evaluate_envelope(&env_json, &rollback_state, |_, _| Ok(()))
        .expect_err("seq rollback must fail");
    assert!(err.to_string().contains("anti-rollback"));

    // Signature failure MUST be rejected
    assert!(
        verify_and_evaluate_envelope(&env_json, &state, |_, _| { anyhow::bail!("bad signature") })
            .is_err()
    );

    // Base64 strict roundtrip
    let decoded = base64_decode_strict(&base64_encode(b"lumen-update")).unwrap();
    assert_eq!(decoded, b"lumen-update");
    assert!(base64_decode_strict("AB==").is_err()); // non-canonical trailing bits

    // Build tie-breaker: same version `0.9.9` with higher build `100` > `99` is Available
    let build_bump = UpdatePayload {
        version: "0.9.9".into(),
        build: "100".into(),
        seq: 41,
        delta_patches: vec![],
        ..payload.clone()
    };
    let bump_env = SignedUpdateEnvelope {
        schema_version: ENVELOPE_SCHEMA_VERSION,
        payload_b64: base64_encode(&serde_json::to_vec(&build_bump).unwrap()),
        sig_p256_b64: base64_encode(&fake_sig),
    };
    let bump_dec =
        verify_and_evaluate_envelope(&serde_json::to_vec(&bump_env).unwrap(), &state, |_, _| {
            Ok(())
        })
        .unwrap();
    assert!(matches!(bump_dec, UpdateDecision::Available { .. }));

    // Prerelease payload is skipped (UpToDate) on Stable channel, offered on Prerelease channel
    let pre_payload = UpdatePayload {
        version: "0.10.0-rc.2".into(),
        build: "102".into(),
        channel: UpdateChannel::Prerelease,
        seq: 42,
        delta_patches: vec![],
        ..payload.clone()
    };
    let pre_env = serde_json::to_vec(&SignedUpdateEnvelope {
        schema_version: ENVELOPE_SCHEMA_VERSION,
        payload_b64: base64_encode(&serde_json::to_vec(&pre_payload).unwrap()),
        sig_p256_b64: base64_encode(&fake_sig),
    })
    .unwrap();
    assert!(matches!(
        verify_and_evaluate_envelope(&pre_env, &state, |_, _| Ok(())).unwrap(),
        UpdateDecision::UpToDate { .. }
    ));
    let pre_state = AntiRollbackState {
        channel: UpdateChannel::Prerelease,
        ..state.clone()
    };
    assert!(matches!(
        verify_and_evaluate_envelope(&pre_env, &pre_state, |_, _| Ok(())).unwrap(),
        UpdateDecision::Available { .. }
    ));

    // Version downgrade with advancing seq MUST be rejected as anti-rollback violation
    let downgrade_payload = UpdatePayload {
        version: "0.9.8".into(),
        build: "98".into(),
        seq: 45,
        delta_patches: vec![],
        ..payload
    };
    let down_env = serde_json::to_vec(&SignedUpdateEnvelope {
        schema_version: ENVELOPE_SCHEMA_VERSION,
        payload_b64: base64_encode(&serde_json::to_vec(&downgrade_payload).unwrap()),
        sig_p256_b64: base64_encode(&fake_sig),
    })
    .unwrap();
    assert!(verify_and_evaluate_envelope(&down_env, &state, |_, _| Ok(())).is_err());
}

#[test]
fn property_inv71_and_inv72_exhaustive_grid_sweep() {
    // INV-71 property sweep across deterministic budgets, slot counts (2..=5), and constrained widths.
    let totals = [100.0, 400.0, 960.0, 1440.0, 2560.0];
    let min_flexes = [60.0, 180.0, 240.0, 320.0];
    for &total in &totals {
        for &min_flex in &min_flexes {
            for count in 2..=5 {
                let base = (total / count as f64).floor().max(1.0);
                let initial = vec![base; count];
                for locked_frac in [0.45, 0.75, 0.99, 1.2] {
                    let mut actual = initial.clone();
                    actual[0] = (total * locked_frac).max(base + 10.0);
                    let Some(out) = distribute_1d(total, &initial, &actual, min_flex) else {
                        continue;
                    };
                    assert_eq!(out.len(), count);
                    for &w in &out {
                        assert!(w.is_finite() && w >= 1.0, "cell < 1pt: {w}");
                    }
                    let locked = actual[0].clamp(1.0, total.max(1.0));
                    let remaining = (total - locked).max(0.0);
                    if remaining >= (count - 1) as f64 {
                        let sum: f64 = out.iter().sum();
                        assert!(
                            (sum - total).abs() < 1e-6,
                            "INV-71 sum mismatch: sum={sum}, total={total}, out={out:?}"
                        );
                    } else {
                        let expected_fallback = min_flex.min(total.max(1.0)).max(1.0);
                        for &w in &out[1..] {
                            assert!(
                                (w - expected_fallback).abs() < 1e-6,
                                "INV-71 tight fallback mismatch: w={w}, expected={expected_fallback}"
                            );
                        }
                    }
                }
            }
        }
    }

    // INV-72 sweep across portrait, laptop landscape, and ultrawide landscape displays
    let displays = [
        DisplayInfo {
            frame: Rect::new(0.0, 0.0, 900.0, 1600.0),
            visible_frame: Rect::new(0.0, 25.0, 900.0, 1575.0),
        },
        DisplayInfo {
            frame: Rect::new(0.0, 0.0, 1440.0, 900.0),
            visible_frame: Rect::new(0.0, 25.0, 1440.0, 875.0),
        },
        DisplayInfo {
            frame: Rect::new(0.0, 0.0, 3440.0, 1440.0),
            visible_frame: Rect::new(0.0, 25.0, 3440.0, 1415.0),
        },
    ];
    let planner = WindowLayoutPlanner::new(displays.to_vec());
    let ratios = [
        None,
        WindowSplitRatio::parse("21"),
        WindowSplitRatio::parse("70:30"),
        WindowSplitRatio::parse("121"),
    ];
    for (d_idx, display) in displays.iter().enumerate() {
        let vis = display.visible_frame;
        let wide_landscape = vis.width >= 2000.0 && vis.width >= vis.height;
        for count in 1..=8 {
            for ratio in &ratios {
                let layout = planner
                    .auto_tile_layout(count, d_idx, ratio.as_ref())
                    .unwrap();
                let cells = layout.cells();
                let expected = if wide_landscape {
                    count.min(6)
                } else {
                    count.min(4)
                };
                assert_eq!(cells.len(), expected);
                for cell in cells {
                    assert!(cell.width >= 1.0 && cell.height >= 1.0);
                    assert!(cell.min_x() >= vis.min_x() - 1e-6);
                    assert!(cell.min_y() >= vis.min_y() - 1e-6);
                    assert!(cell.max_x() <= vis.max_x() + 1e-6);
                    assert!(cell.max_y() <= vis.max_y() + 1e-6);
                }
            }
        }
    }
}

#[test]
fn double_tap_state_machine_and_canonical_codec_invariants() {
    // 1. C-ABI POD layout and discriminant bijections
    assert_eq!(std::mem::size_of::<DoubleTapState>(), 64);
    assert_eq!(std::mem::align_of::<DoubleTapState>(), 8);
    assert_eq!(DEFAULT_MAX_TAP_HOLD_MS, 300);
    assert_eq!(DEFAULT_MAX_TAP_INTERVAL_MS, 350);
    assert_eq!(DEFAULT_TRIGGER_COOLDOWN_MS, 250);

    for v in 0u8..=16 {
        if let Some(m) = DoubleTapModifier::from_u8(v) {
            assert_eq!(m.as_u8(), v);
        }
        if let Some(e) = DoubleTapEventKind::from_u8(v) {
            assert_eq!(e.as_u8(), v);
        }
        if let Some(a) = DoubleTapAction::from_u8(v) {
            assert_eq!(a.as_u8(), v);
        }
        if let Some(p) = DoubleTapPhase::from_u8(v) {
            assert_eq!(p.as_u8(), v);
        }
    }

    // 2. Canonical codec round-trip invariants for every modifier
    for &modifier in DoubleTapModifier::ALL {
        let win = modifier.canonical_windows();
        let mac = modifier.canonical_macos();
        let glyph = modifier.display_macos();
        assert_eq!(DoubleTapModifier::parse_canonical(win), Some(modifier));
        assert_eq!(DoubleTapModifier::parse_canonical(mac), Some(modifier));
        assert_eq!(DoubleTapModifier::parse_canonical(glyph), Some(modifier));
        assert_eq!(
            DoubleTapModifier::parse_canonical(&win.to_ascii_lowercase()),
            Some(modifier)
        );
        assert_eq!(
            DoubleTapModifier::parse_canonical(&mac.to_ascii_uppercase()),
            Some(modifier)
        );
        // Serde snake_case round-trip & bare-name compatibility
        let serialized = serde_json::to_string(&modifier).unwrap();
        let bare = serialized.trim_matches('"');
        assert_eq!(DoubleTapModifier::parse_modifier_name(bare), Some(modifier));
        assert_eq!(DoubleTapModifier::parse_canonical(bare), None);
        assert_eq!(
            serde_json::from_str::<DoubleTapModifier>(&serialized).unwrap(),
            modifier
        );
    }

    // 3. Exhaustive interruption-suppression property:
    // Inserting an Interrupt at ANY position inside a valid double-tap MUST prevent Trigger.
    let valid_seq = [
        (DoubleTapEventKind::TargetDown, 1000u64),
        (DoubleTapEventKind::TargetUp, 1050),
        (DoubleTapEventKind::TargetDown, 1150),
        (DoubleTapEventKind::TargetUp, 1200),
    ];
    for &modifier in DoubleTapModifier::ALL {
        // Baseline without interrupt triggers exactly once at the final event
        let mut baseline = DoubleTapState::new(modifier);
        let baseline_triggers: Vec<usize> = valid_seq
            .iter()
            .enumerate()
            .filter_map(|(i, &(ev, ts))| {
                (baseline.step(ev, ts, false) == DoubleTapAction::Trigger).then_some(i)
            })
            .collect();
        assert_eq!(baseline_triggers, vec![3]);

        // Interrupt inserted after step 0 (during tap 1), after step 1 (between taps),
        // or after step 2 (during tap 2) MUST yield zero triggers.
        for insert_after in 0..3 {
            let mut st = DoubleTapState::new(modifier);
            let mut triggers = 0usize;
            for (i, &(ev, ts)) in valid_seq.iter().enumerate() {
                if st.step(ev, ts, false) == DoubleTapAction::Trigger {
                    triggers += 1;
                }
                if i == insert_after {
                    let intr_ts = ts + 10;
                    if st.step(DoubleTapEventKind::Interrupt, intr_ts, false)
                        == DoubleTapAction::Trigger
                    {
                        triggers += 1;
                    }
                }
            }
            assert_eq!(
                triggers, 0,
                "Interrupt after step {insert_after} must suppress trigger for {modifier:?}"
            );
        }
    }

    // 4. Exhaustive timing grid sweep over (hold1, gap, hold2) checking exact boundary contract
    let hold_samples = [0u64, 1, 150, 299, 300, 301, 500];
    let gap_samples = [0u64, 1, 150, 349, 350, 351, 600];
    for &h1 in &hold_samples {
        for &gap in &gap_samples {
            for &h2 in &hold_samples {
                let mut st = DoubleTapState::new(DoubleTapModifier::Control);
                let t0 = 10_000u64;
                let t1 = t0 + h1;
                let t2 = t1 + gap;
                let t3 = t2 + h2;
                assert_eq!(
                    st.step(DoubleTapEventKind::TargetDown, t0, false),
                    DoubleTapAction::None
                );
                assert_eq!(
                    st.step(DoubleTapEventKind::TargetUp, t1, false),
                    DoubleTapAction::None
                );
                assert_eq!(
                    st.step(DoubleTapEventKind::TargetDown, t2, false),
                    DoubleTapAction::None
                );
                let action = st.step(DoubleTapEventKind::TargetUp, t3, false);
                let should_trigger = h1 <= DEFAULT_MAX_TAP_HOLD_MS
                    && gap <= DEFAULT_MAX_TAP_INTERVAL_MS
                    && h2 <= DEFAULT_MAX_TAP_HOLD_MS;
                assert_eq!(
                    action == DoubleTapAction::Trigger,
                    should_trigger,
                    "timing mismatch for h1={h1}, gap={gap}, h2={h2}"
                );

                // If gap > max_interval_ms AND h2 <= max_hold_ms, tap 2 became a fresh tap 1,
                // so a quick 3rd tap 200ms later MUST trigger!
                if !should_trigger && h2 <= DEFAULT_MAX_TAP_HOLD_MS {
                    let t4 = t3 + 200;
                    let t5 = t4 + 40;
                    assert_eq!(
                        st.step(DoubleTapEventKind::TargetDown, t4, false),
                        DoubleTapAction::None
                    );
                    let third = st.step(DoubleTapEventKind::TargetUp, t5, false);
                    assert_eq!(
                        third,
                        DoubleTapAction::Trigger,
                        "re-armed 3rd tap should trigger for h1={h1}, gap={gap}, h2={h2}"
                    );
                }
            }
        }
    }

    // 5. Deterministic pseudo-random property fuzz across 10,000 events verifying global invariants:
    //    - Trigger ONLY occurs on TargetUp with other_modifier_or_mouse_down == false
    //    - After Trigger, phase is always Idle and has_triggered == 1
    //    - Every pair of Triggers is separated by >= cooldown_ms (monotonic clock)
    //    - A Trigger never occurs if an Interrupt happened since the tap-1 TargetDown
    let mut rng: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next_u64 = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };

    let mut st = DoubleTapState::new(DoubleTapModifier::Super);
    let mut now = 0u64;
    let mut last_trigger_seen: Option<u64> = None;
    let mut trigger_count = 0usize;
    let mut interrupt_in_gesture = false;
    let mut other_in_gesture = false;
    for _ in 0..25_000 {
        let dt = match next_u64() % 5 {
            0 => 0,
            1 => 25,
            2 => 100,
            3 => 260,
            _ => 400,
        };
        now += dt;
        let event = match next_u64() % 5 {
            0 | 1 => DoubleTapEventKind::TargetDown,
            2 | 3 => DoubleTapEventKind::TargetUp,
            _ => DoubleTapEventKind::Interrupt,
        };
        let other = (next_u64() % 8) == 0;

        let prev_phase = st.current_phase().unwrap();
        let action = st.step(event, now, other);
        let new_phase = st.current_phase().expect("phase must remain valid");

        if new_phase == DoubleTapPhase::FirstDown && prev_phase != DoubleTapPhase::FirstDown {
            interrupt_in_gesture = false;
            other_in_gesture = other;
        } else {
            if event == DoubleTapEventKind::Interrupt {
                interrupt_in_gesture = true;
            }
            if other {
                other_in_gesture = true;
            }
        }

        if action == DoubleTapAction::Trigger {
            trigger_count += 1;
            assert_eq!(prev_phase, DoubleTapPhase::SecondDown);
            assert_eq!(event, DoubleTapEventKind::TargetUp);
            assert!(
                !other,
                "Trigger must never fire with other modifier/mouse down"
            );
            assert!(
                !other_in_gesture,
                "Trigger must never fire if other modifier/mouse was down during gesture"
            );
            assert!(
                !interrupt_in_gesture,
                "Trigger must never fire if Interrupt occurred during gesture"
            );
            assert_eq!(new_phase, DoubleTapPhase::Idle);
            assert_eq!(st.has_triggered, 1);
            assert_eq!(st.last_trigger_ms, now);
            if let Some(prev_t) = last_trigger_seen {
                assert!(
                    now - prev_t >= DEFAULT_TRIGGER_COOLDOWN_MS,
                    "Cooldown violated: prev={prev_t}, now={now}"
                );
            }
            last_trigger_seen = Some(now);
        }
    }
    assert!(
        trigger_count > 50,
        "fuzz sweep should exercise many valid triggers, got {trigger_count}"
    );
}
