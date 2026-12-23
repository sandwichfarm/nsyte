use super::*;
use crate::ui::strip_ansi;
use serde_json::json;

#[test]
fn labels_paths_and_keys() {
    assert_eq!(title("Deploy"), bold(cyan("Deploy")));
    assert_eq!(section_header("Summary"), bold(magenta("Summary")));
    assert_eq!(summary_title("OK", true), green("OK"));
    assert_eq!(summary_title("FAIL", false), yellow("FAIL"));
    for (input, expected) in [
        ("", ""),
        ("12345678901", "12345678901"),
        ("123456789012", "12345678..."),
        ("🌸Ω🌸Ω🌸Ω🌸Ω🌸Ω🌸Ω", "🌸Ω🌸Ω🌸Ω🌸Ω..."),
    ] {
        assert_eq!(truncate(input), expected);
    }
    assert_eq!(truncate_hash("0123456789abcdef"), "0123456789abcdef");
    assert_eq!(truncate_hash("01234567abc89abcdef"), "01234567...89abcdef");
    assert_eq!(
        file_path("/dir/index"),
        format!("{}{}", gray("/dir/"), white("index"))
    );
    assert_eq!(file_path("index"), white("index"));
    assert_eq!(file_path("/index"), white("index"));
    assert_eq!(file_path(""), white(""));
    assert_eq!(file_status("nEw"), green("New"));
    assert_eq!(file_status("UNCHANGED"), gray("Unchanged"));
    assert_eq!(file_status("Modified"), yellow("Modified"));
    assert_eq!(file_status("Deleted"), red("Deleted"));
    assert_eq!(file_status("unusual"), "unusual");
}

#[test]
fn size_and_duration_boundaries() {
    for (bytes, expected) in [
        (0, "0 B"),
        (1023, "1023 B"),
        (1024, "1.0 KB"),
        (1280, "1.3 KB"),
        (1536, "1.5 KB"),
        (1_048_575, "1024.0 KB"),
        (1_048_576, "1.0 MB"),
        (1_073_741_824, "1.0 GB"),
        (u64::MAX, "17179869184.0 GB"),
    ] {
        assert_eq!(optional_size(Some(bytes)), expected);
    }
    assert_eq!(optional_size(None), gray("unknown size"));
    for (ms, expected) in [
        (-500, "-500ms"),
        (0, "0ms"),
        (999, "999ms"),
        (1000, "1.0s"),
        (1250, "1.3s"),
        (1750, "1.8s"),
        (59_999, "60.0s"),
        (60_000, "1m 0s"),
        (121_999, "2m 1s"),
        (3_600_000, "1h 0m"),
        (7_500_999, "2h 5m"),
    ] {
        assert_eq!(duration(ms), expected);
    }
}

#[test]
fn ratios_and_status_colors() {
    assert_eq!(percentage(0, 0), "0%");
    assert_eq!(percentage(59, 100), red("59%"));
    assert_eq!(percentage(60, 100), yellow("60%"));
    assert_eq!(percentage(89, 100), yellow("89%"));
    assert_eq!(percentage(90, 100), green("90%"));
    assert_eq!(percentage(2, 3), yellow("67%"));
    assert_eq!(success_ratio(0, 0), green("0/0 (0%)"));
    assert_eq!(success_ratio(0, 2), red(format!("0/2 ({})", red("0%"))));
    assert_eq!(success_ratio(1, 2), yellow(format!("1/2 ({})", red("50%"))));
    assert_eq!(
        success_ratio(2, 2),
        green(format!("2/2 ({})", green("100%")))
    );
}

#[test]
fn compact_and_expanded_lists() {
    let list = ["a", "b", "c", "d", "e"].map(str::to_owned);
    assert_eq!(relay_list(&[]), "");
    assert_eq!(
        strip_ansi(&format_relays(&list, Mode::Interactive)),
        "a, b, c and 2 more"
    );
    assert_eq!(format_relays(&list, Mode::NonInteractive), "a, b, c, d, e");
    assert_eq!(
        strip_ansi(&format_relays(&list, Mode::Debug)),
        "a, b, c, d, e"
    );
    assert_eq!(
        strip_ansi(&file_summary(1, 2, 3)),
        "1 new, 2 unchanged, 3 to delete"
    );
    assert_eq!(format_files(0, 0, 0, Mode::Interactive), "No files");
    assert_eq!(
        format_files(0, 0, 3, Mode::Debug),
        format!("{} to delete", red("3"))
    );
    assert_eq!(
        format_files(0, 0, 0, Mode::NonInteractive),
        "0 new, 0 unchanged, 0 to delete"
    );
}

#[test]
fn alignment_uses_display_width_and_handles_ragged_rows() {
    assert_eq!(table(&[], 2), "");
    let rows = vec![
        vec![cyan("🌸"), "test".into(), red("end")],
        vec!["abc".into(), "data".into()],
        vec!["x".into(), "1".into(), "two".into()],
        vec!["tail".into()],
    ];
    assert_eq!(
        strip_ansi(&table(&rows, 2)),
        "  🌸    test  end\n  abc   data\n  x     1     two\n  tail"
    );
}

#[test]
fn server_and_relay_summaries() {
    assert_eq!(relay_publish_results(&[]), "No relay results available");
    let receipts = [
        Receipt {
            relay: "a".into(),
            ok: true,
            message: "duplicate".into(),
        },
        Receipt {
            relay: "b".into(),
            ok: false,
            message: "".into(),
        },
        Receipt {
            relay: "r2".into(),
            ok: false,
            message: "bad".into(),
        },
    ];
    assert_eq!(
        format_receipts(&receipts, Mode::NonInteractive),
        "a: ok (duplicate), b: failed, r2: failed (bad)"
    );
    assert_eq!(
        strip_ansi(&format_receipts(&receipts, Mode::Interactive)),
        "✓  a   accepted\n✗  b   rejected\n✗  r2  bad"
    );
    assert_eq!(server_results(&[]), "No server results available");
    let stats = [("a", 1, 1), ("b", 0, 1), ("c", 1, 2)];
    assert_eq!(
        strip_ansi(&format_servers(&stats, Mode::Interactive)),
        "✓  a  1/1 (100%)\n✗  b  0/1 (0%)\n!  c  1/2 (50%)"
    );
    assert_eq!(
        format_servers(&stats, Mode::NonInteractive),
        "a: 1/1 (100%), b: 0/1 (0%), c: 1/2 (50%)"
    );
}

#[test]
fn config_values_are_padded_and_typed() {
    for (value, colored) in [
        (json!(true), green("true")),
        (json!(false), red("false")),
        (json!(4), yellow("4")),
        (json!([]), gray("none")),
        (json!(["A", "B"]), "A, B".to_owned()),
        (json!("none"), gray("none")),
        (json!("file"), cyan("file")),
        (Value::Null, cyan("null")),
    ] {
        assert_eq!(
            config_value("Test", value, false),
            format!("Test{}: {colored}", " ".repeat(30))
        );
    }
    assert_eq!(
        config_value("Force", false, true),
        format!(
            "Force{}: {}{}",
            " ".repeat(29),
            red("false"),
            dim(" (default)")
        )
    );
}

#[test]
fn relative_ages_and_absolute_date_cutoff() {
    const NOW: u64 = 1_700_000_000;
    for (diff, expected) in [
        (0, "just now"),
        (59, "just now"),
        (MINUTE, "1 minute ago"),
        (HOUR - 1, "59 minutes ago"),
        (HOUR, "1 hour ago"),
        (DAY - 1, "23 hours ago"),
        (2 * DAY, "2 days ago"),
        (WEEK, "1 week ago"),
        (2 * WEEK, "2 weeks ago"),
        (MONTH, "1 month ago"),
        (2 * MONTH, "2 months ago"),
        (YEAR - 1, "12 months ago"),
    ] {
        assert_eq!(timestamp_at(NOW - diff, NOW), expected);
        assert_eq!(relative(diff), expected);
    }
    assert_eq!(relative(DAY), "1 day ago");
    assert_eq!(timestamp_at(NOW - DAY, NOW), "yesterday");
    assert_eq!(relative(YEAR), "1 year ago");
    assert_eq!(relative(2 * YEAR), "2 years ago");
    assert!(
        Regex::new(r"^[A-Z][a-z]{2} \d{1,2}, 2022, \d\d:\d\d [AP]M$")
            .unwrap()
            .is_match(&timestamp_at(NOW - YEAR, NOW))
    );
    assert_eq!(
        timestamp_at(10_000_000_000_000, 10_000_000_000_000 + YEAR),
        "Invalid Date"
    );
    assert_eq!(timestamp_at(NOW + 1, NOW), "-1 hours ago");
    assert_eq!(timestamp(crate::now()), "just now");
    assert_eq!(manifest_age("id", u64::MAX), "id (just now)");
}

#[test]
fn highlighting_preserves_json_with_escapes_and_invalid_fragments() {
    let json = "{\n  \"Ω\" : [\"val\\\"ue\",-0.01e+02,true,false,null]\n}";
    let highlighted = highlight_json(json);
    for token in [
        cyan("\"Ω\""),
        green("\"val\\\"ue\""),
        yellow("-0.01e+02"),
        magenta("true"),
        magenta("false"),
        gray("null"),
        gray(":"),
        gray("["),
    ] {
        assert!(highlighted.contains(&token));
    }
    assert_eq!(strip_ansi(&highlighted), json);
    for text in [
        "",
        "  \n",
        "unknown123!",
        " \"key\" : \"unfinished\\",
        "日\"🌸\"",
    ] {
        assert_eq!(strip_ansi(&highlight_json(text)), text);
    }
    assert_eq!(
        strip_ansi(&line_numbers("a\nb\n", 9)),
        " 9 │ a\n10 │ b\n11 │ "
    );
    assert_eq!(strip_ansi(&line_numbers("", 1)), "1 │ ");
}
