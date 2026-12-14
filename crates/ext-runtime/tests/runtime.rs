//! The worker and the host functions: puts, cursors, credentials, HTTP,
//! hot folders, helpers, limits, crashes.

mod common;

use std::collections::BTreeMap;

use common::{SECRET, bench, run, run_with, value, worker};
use ext_runtime::http::{
    Exchange, HttpRequest, HttpResponse, HttpTransport, Recorded, TransportError,
};
use ext_runtime::worker::Runner;
use ext_runtime::{ErrorKind, FailureKind, Limits};
use serde_json::json;

const PUT: &str = r#"
fn run(ctx) {
    let a = intake_put(#{
        type: "kassenbeleg",
        source_ref: "R-1",
        original: "receipt one",
        media_type: "text/plain",
        fields: #{ receipt_number: "1", receipt_date: "2026-11-02", gross_total: dec("12,50"), payment_type: "bar" }
    });
    let b = intake_put(#{
        type: "kassenbeleg",
        source_ref: "R-1",
        original: "receipt one",
        fields: #{ receipt_number: "1", receipt_date: "2026-11-02", gross_total: "12.50" }
    });
    cursor_set("R-1");
    #{ a: a.outcome, b: b.outcome, proposed: a.proposed, cursor: cursor_get() }
}
"#;

#[test]
fn a_put_is_typed_filed_and_idempotent() {
    let mut b = bench();
    let r = run(&mut b, PUT);
    assert_eq!(
        value(&r),
        json!({ "a": "filed", "b": "existing", "proposed": true, "cursor": "R-1" })
    );
    let d = b.intake.vault().documents().next().unwrap();
    assert_eq!(d.doc_type, "kassenbeleg");
    assert_eq!(d.fields["gross_total"].display(), "12.50 EUR");
    assert_eq!(b.intake.vault().original(d.guid).unwrap(), b"receipt one");
    assert_eq!(r.1.cursors, ["R-1"]);
    assert_eq!(b.postings.0.lock().unwrap().len(), 1);
}

#[test]
fn the_same_script_runs_in_a_worker_process() {
    let mut b = bench();
    let r = run_with(
        &mut b,
        &worker(),
        &mut ext_runtime::http::NoNetwork,
        PUT,
        Limits::default(),
        None,
    );
    assert_eq!(value(&r)["a"], "filed");
    assert_eq!(value(&r)["b"], "existing");
}

#[test]
fn bad_puts_are_explained() {
    let mut b = bench();
    let r = run(
        &mut b,
        r#"
fn kind(f) { let r = "ok"; try { f.call(); } catch (e) { r = e.kind; } r }
fn msg(f) { let r = "ok"; try { f.call(); } catch (e) { r = e.message; } r }
fn run(ctx) {
    #{
        undeclared_type: kind(|| intake_put(#{ type: "eingangsrechnung", source_ref: "x", original: "x" })),
        unknown_field: msg(|| intake_put(#{ type: "kassenbeleg", source_ref: "x", original: "x", fields: #{ nope: 1 } })),
        bad_date: kind(|| intake_put(#{ type: "kassenbeleg", source_ref: "x", original: "x", fields: #{ receipt_date: "02.11.2026" } })),
        no_ref: kind(|| intake_put(#{ type: "kassenbeleg", original: "x" })),
        missing_required: kind(|| intake_put(#{ type: "kassenbeleg", source_ref: "x", original: "x", fields: #{ receipt_number: "1" } })),
    }
}
"#,
    );
    let v = value(&r);
    assert_eq!(v["undeclared_type"], "permission_denied");
    assert!(
        v["unknown_field"]
            .as_str()
            .unwrap()
            .contains("receipt_number"),
        "{v}"
    );
    assert_eq!(v["bad_date"], "invalid_argument");
    assert_eq!(v["no_ref"], "invalid_argument");
    assert_eq!(v["missing_required"], "invalid_argument");
    assert_eq!(r.1.denials.len(), 1);
    assert_eq!(b.intake.vault().documents().count(), 0);
}

/// A transport that remembers what it was sent.
#[derive(Default)]
struct Spy(Vec<HttpRequest>);

impl HttpTransport for Spy {
    fn fetch(&mut self, req: &HttpRequest, _: usize) -> Result<HttpResponse, TransportError> {
        self.0.push(req.clone());
        Ok(HttpResponse {
            status: 200,
            headers: vec![("content-type".into(), "application/json".into())],
            body: br#"{"items":[1,2]}"#.to_vec(),
        })
    }
}

#[test]
fn a_credential_is_a_handle_the_host_fills_in() {
    let mut b = bench();
    let mut spy = Spy::default();
    let r = run_with(
        &mut b,
        &worker(),
        &mut spy,
        r#"
fn run(ctx) {
    let token = credential("api_token");
    log("info", `token is ${token}`);
    print(token);
    let r = http_fetch(#{
        url: "https://api.pos.example/v1/items?since=0",
        headers: #{ Authorization: "Bearer " + token },
        basic_auth: #{ user: "me", password: token }
    });
    #{ token: token, status: r.status, n: json_parse(r.text).items.len(), ct: r.headers["content-type"] }
}
"#,
        Limits::default(),
        None,
    );
    let v = value(&r);
    let token = v["token"].as_str().unwrap();
    assert!(token.starts_with("{{credential:api_token#"), "{token}");
    assert!(!token.contains(SECRET));
    assert_eq!(v["status"], 200);
    assert_eq!(v["n"], 2);
    assert_eq!(v["ct"], "application/json");
    // The transport got the secret; the script and the log did not.
    let sent = &spy.0[0];
    assert!(
        sent.headers
            .contains(&("authorization".into(), format!("Bearer {SECRET}")))
    );
    let basic = sent
        .headers
        .iter()
        .find(|(k, v)| k == "authorization" && v.starts_with("Basic "))
        .unwrap();
    assert!(!basic.1.contains(SECRET), "base64 of user:secret");
    let logs = format!("{:?}", r.1.logs);
    assert!(!logs.contains(SECRET), "{logs}");
    assert!(logs.contains("{{credential:api_token#"));
    assert_eq!(r.1.http[0].url, "https://api.pos.example/v1/items?since=0");
}

#[test]
fn a_log_line_with_a_secret_is_redacted() {
    let mut b = bench();
    let r = run_with(
        &mut b,
        &Runner::InProcess,
        &mut Spy::default(),
        &format!(r#"fn run(ctx) {{ credential("api_token"); log("warn", "echo: {SECRET}"); }}"#),
        Limits::default(),
        None,
    );
    assert!(r.0.is_ok());
    assert_eq!(r.1.logs[0].message, "echo: [redacted]");
}

#[test]
fn permissions_are_enforced_by_the_host() {
    let mut b = bench();
    std::fs::write(b.folder.path().join("a.csv"), "x;y\n1;2\n").unwrap();
    let outside = b.folder.path().parent().unwrap().join("outside-secret.txt");
    let r = run(
        &mut b,
        r#"
fn kind(f) { let r = "allowed"; try { f.call(); } catch (e) { r = e.kind; } r }
fn run(ctx) {
    #{
        other_origin: kind(|| http_fetch(#{ url: "https://evil.example/" })),
        look_alike: kind(|| http_fetch(#{ url: "https://api.pos.example.evil.example/" })),
        user_info: kind(|| http_fetch(#{ url: "https://api.pos.example@evil.example/" })),
        plain_http: kind(|| http_fetch(#{ url: "http://api.pos.example/" })),
        forged_handle: kind(|| http_fetch(#{ url: "https://api.pos.example/", headers: #{ a: "{{credential:api_token#77}}" } })),
        slot: kind(|| credential("password")),
        folder: kind(|| hotfolder_list("elsewhere")),
        escape: kind(|| hotfolder_read("inbox", "../outside-secret.txt")),
        hidden: kind(|| hotfolder_read("inbox", ".env")),
        missing: kind(|| hotfolder_read("inbox", "nope.csv")),
        listed: hotfolder_list("inbox").map(|f| f.name),
        read: text_utf8(hotfolder_read("inbox", "a.csv")),
    }
}
"#,
    );
    let _ = outside;
    let v = value(&r);
    for k in [
        "other_origin",
        "look_alike",
        "user_info",
        "plain_http",
        "forged_handle",
        "slot",
        "folder",
        "escape",
        "hidden",
    ] {
        assert_eq!(v[k], "permission_denied", "{k}: {v}");
    }
    assert_eq!(v["missing"], "not_found");
    assert_eq!(v["listed"], json!(["a.csv"]));
    assert_eq!(v["read"], "x;y\n1;2\n");
    assert_eq!(r.1.denials.len(), 9);
}

#[test]
fn an_unbound_folder_and_an_empty_slot_say_what_to_do() {
    let types = vault::TypeRegistry::builtin();
    let mut v = vault::Vault::create(
        types.clone(),
        vault::Ports::in_memory(),
        Box::new(vault::keys::AeadKeyWrap::generate("o")),
        "O",
    )
    .unwrap();
    let shop = v.create_business_space("Shop", &[]).unwrap();
    let mut intake = intake::Intake::new(v, intake::bundled::pipeline());
    intake
        .install(
            intake::Manifest::parse(common::MANIFEST, &types).unwrap(),
            shop,
        )
        .unwrap();
    let mut b = common::Bench {
        intake,
        postings: common::Postings::default(),
        id: "test.intake.pos".into(),
        folder: tempfile::tempdir().unwrap(),
    };
    let r = run(
        &mut b,
        r#"
fn kind(f) { let r = "allowed"; try { f.call(); } catch (e) { r = e.kind; } r }
fn run(ctx) { #{ slot: kind(|| credential("api_token")), folder: kind(|| hotfolder_list("inbox")) } }
"#,
    );
    let v = value(&r);
    assert_eq!(v["slot"], "missing_credential");
    assert_eq!(v["folder"], "missing_folder");
}

#[test]
fn recorded_http_matches_method_url_and_credential_headers() {
    let mut b = bench();
    let ex: Exchange = serde_json::from_value(json!({
        "request": { "url": "https://api.pos.example/v1/closings", "match": "path",
                     "headers": { "Authorization": "Bearer {{credential:api_token}}" } },
        "response": { "json": { "closings": [ { "z": 413 } ] } }
    }))
    .unwrap();
    let creds = BTreeMap::from([("api_token".to_string(), SECRET.to_string())]);
    let mut rec = Recorded::new(vec![ex], creds);
    let r = run_with(
        &mut b,
        &Runner::InProcess,
        &mut rec,
        r#"
fn kind(f) { let r = "ok"; try { f.call(); } catch (e) { r = e.kind; } r }
fn run(ctx) {
    let t = credential("api_token");
    let ok = http_fetch(#{ url: "https://api.pos.example/v1/closings?since=1", headers: #{ authorization: "Bearer " + t } });
    #{
        z: json_parse(ok.text).closings[0].z,
        no_auth: kind(|| http_fetch(#{ url: "https://api.pos.example/v1/closings" })),
        other: kind(|| http_fetch(#{ url: "https://api.pos.example/v2/closings", headers: #{ authorization: "Bearer " + t } })),
    }
}
"#,
        Limits::default(),
        None,
    );
    let v = value(&r);
    assert_eq!(v["z"], 413);
    assert_eq!(v["no_auth"], "http");
    assert_eq!(v["other"], "http");
    assert_eq!(rec.unmatched.len(), 2);
}

#[test]
fn helpers_read_csv_json_xml_zip_decimals_and_dates() {
    let mut b = bench();
    let r = run(
        &mut b,
        r#"
fn run(ctx) {
    let rows = csv_parse("A;B\r\n\"x;1\";\"2,50\"\r\n", #{ delimiter: ";" });
    let doc = xml_parse("<?xml version=\"1.0\"?><!DOCTYPE DataSet SYSTEM \"x.dtd\"><DataSet><Media><Table><URL>a.csv</URL></Table><Table><URL>b.csv</URL></Table></Media></DataSet>");
    let total = dec(rows[0].B) * dec(3);
    #{
        a: rows[0].A,
        total: dec_str(total, 2),
        rounded: dec_str(dec_round(dec("2.345"), 2), 2),
        urls: xml_find_all(doc, "Media/Table").map(|t| xml_text(t, "URL")),
        missing: xml_text(doc, "Nope"),
        json: json_encode(#{ b: [1, dec("1.50")], a: () }),
        back: json_parse("{\"x\": [true, 1.5, null]}"),
        date: date_parse("02.11.2026", "%d.%m.%Y"),
        date_of_datetime: date_parse("2026-11-02T10:05:02", "%Y-%m-%d"),
        datetime: datetime_parse("2026-11-02T19:02:41+01:00", "rfc3339"),
        naive: datetime_parse("2026-11-02T19:02:41", "rfc3339"),
        plus: date_add_days("2026-12-31", 1),
        diff: date_diff_days("2026-11-01", "2026-12-01"),
        formatted: date_format("2026-11-02", "%d.%m.%Y"),
        sha: sha256_hex("abc"),
        latin1: text_latin1(utf8_bytes("x")),
    }
}
"#,
    );
    let v = value(&r);
    assert_eq!(v["a"], "x;1");
    assert_eq!(v["total"], "7.50");
    assert_eq!(v["rounded"], "2.35");
    assert_eq!(v["urls"], json!(["a.csv", "b.csv"]));
    assert_eq!(v["missing"], "");
    assert_eq!(v["json"], r#"{"a":null,"b":[1,"1.50"]}"#);
    assert_eq!(v["back"], json!({ "x": [true, 1.5, null] }));
    assert_eq!(v["date"], "2026-11-02");
    assert_eq!(v["date_of_datetime"], "2026-11-02");
    assert_eq!(v["datetime"], "2026-11-02T19:02:41+01:00");
    assert_eq!(v["naive"], "2026-11-02T19:02:41");
    assert_eq!(v["plus"], "2027-01-01");
    assert_eq!(v["diff"], 30);
    assert_eq!(v["formatted"], "02.11.2026");
    assert_eq!(
        v["sha"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(v["latin1"], "x");
}

#[test]
fn zip_entries_are_read_and_bombs_refused() {
    use std::io::Write;
    let mut b = bench();
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        z.start_file("dir/a.csv", o).unwrap();
        z.write_all(b"A\n1\n").unwrap();
        z.start_file("big.bin", o).unwrap();
        z.write_all(&vec![0u8; 100_000]).unwrap();
        z.finish().unwrap();
    }
    std::fs::write(b.folder.path().join("x.zip"), buf.into_inner()).unwrap();
    let r = run_with(
        &mut b,
        &Runner::InProcess,
        &mut ext_runtime::http::NoNetwork,
        r#"
fn kind(f) { let r = "ok"; try { f.call(); } catch (e) { r = e.kind; } r }
fn run(ctx) {
    let z = hotfolder_read("inbox", "x.zip");
    #{
        names: zip_list(z).map(|e| e.name),
        a: csv_parse(text_utf8(zip_read(z, "dir/a.csv")))[0].A,
        big: kind(|| zip_read(z, "big.bin")),
        none: kind(|| zip_read(z, "nope")),
        not_zip: kind(|| zip_list(utf8_bytes("nope"))),
    }
}
"#,
        Limits {
            max_zip_entry_bytes: 10_000,
            ..Limits::default()
        },
        None,
    );
    let v = value(&r);
    assert_eq!(v["names"], json!(["dir/a.csv", "big.bin"]));
    assert_eq!(v["a"], "1");
    assert_eq!(v["big"], "too_large");
    assert_eq!(v["none"], "not_found");
    assert_eq!(v["not_zip"], "parse");
}

fn limited(script: &str, limits: Limits) -> ext_runtime::Failure {
    let mut b = bench();
    let r = run_with(
        &mut b,
        &worker(),
        &mut ext_runtime::http::NoNetwork,
        script,
        limits,
        None,
    );
    r.0.expect_err("the limit should stop it")
}

#[test]
fn limits_stop_a_worker() {
    let f = limited(
        "fn run(ctx) { loop {} }",
        Limits {
            max_operations: 10_000,
            ..Limits::default()
        },
    );
    assert_eq!(f.limit.as_deref(), Some("operations"), "{f:?}");
    let f = limited(
        "fn run(ctx) { loop {} }",
        Limits {
            max_operations: u64::MAX >> 1,
            timeout_ms: 200,
            ..Limits::default()
        },
    );
    assert_eq!(f.limit.as_deref(), Some("timeout"), "{f:?}");
    let f = limited("fn f() { f() } fn run(ctx) { f() }", Limits::default());
    assert_eq!(f.limit.as_deref(), Some("call_depth"), "{f:?}");
    let f = limited(
        "fn run(ctx) { let a = []; loop { a.push(1); } }",
        Limits {
            max_array_len: 1000,
            ..Limits::default()
        },
    );
    assert_eq!(f.limit.as_deref(), Some("data_size"), "{f:?}");
    // A host call in an endless loop cannot hold the worker past its time.
    let f = limited(
        "fn run(ctx) { loop { cursor_get(); } }",
        Limits {
            max_operations: u64::MAX >> 1,
            timeout_ms: 300,
            ..Limits::default()
        },
    );
    assert_eq!(f.limit.as_deref(), Some("timeout"), "{f:?}");
}

#[test]
fn the_memory_watchdog_kills_a_greedy_worker() {
    let f = limited(
        // Many small blobs: no single one is too large.
        "fn run(ctx) { let a = []; loop { a.push(blob(1000, 1)); } }",
        Limits {
            max_memory_mb: 64,
            timeout_ms: 30_000,
            max_operations: u64::MAX >> 1,
            ..Limits::default()
        },
    );
    assert_eq!(f.limit.as_deref(), Some("memory"), "{f:?}");
}

#[test]
fn a_limit_cannot_be_caught() {
    let f = limited(
        "fn run(ctx) { try { loop {} } catch { 1 } }",
        Limits {
            max_operations: 10_000,
            ..Limits::default()
        },
    );
    assert_eq!(f.kind, FailureKind::Limit);
}

#[test]
fn the_sandbox_has_no_eval_import_or_stdout() {
    let mut b = bench();
    for script in [
        "fn run(ctx) { eval(\"1\") }",
        "import \"std\" as s; fn run(ctx) { 1 }",
        "fn main() { 1 }",
    ] {
        let r = run(&mut b, script);
        assert_eq!(r.0.unwrap_err().kind, FailureKind::Compile, "{script}");
    }
    // print goes to the log, not to the protocol on stdout.
    let r = run_with(
        &mut b,
        &worker(),
        &mut ext_runtime::http::NoNetwork,
        "fn run(ctx) { print(\"hello\"); debug(\"dbg\"); 7 }",
        Limits::default(),
        None,
    );
    assert_eq!(value(&r), json!(7));
    assert_eq!(r.1.logs[0].message, "hello");
    assert_eq!(r.1.logs[1].level, "debug");
}

#[test]
fn an_uncaught_host_error_names_its_kind() {
    let mut b = bench();
    let r = run(&mut b, "fn run(ctx) { credential(\"nope\") }");
    let f = r.0.unwrap_err();
    assert_eq!(f.kind, FailureKind::Script);
    assert_eq!(f.error, Some(ErrorKind::PermissionDenied));
}

#[test]
fn a_crash_after_a_put_keeps_the_put_and_loses_the_rest() {
    let mut b = bench();
    let script = r#"
fn run(ctx) {
    for n in 1..=4 {
        intake_put(#{ type: "kassenbeleg", source_ref: `R-${n}`, original: `r${n}`,
                      fields: #{ receipt_number: `${n}`, receipt_date: "2026-11-02", gross_total: dec(n) } });
        cursor_set(`${n}`);
    }
}
"#;
    let r = run_with(
        &mut b,
        &worker(),
        &mut ext_runtime::http::NoNetwork,
        script,
        Limits::default(),
        Some(2),
    );
    assert_eq!(r.0.unwrap_err().kind, FailureKind::Crashed);
    assert_eq!(b.intake.vault().documents().count(), 2);
    assert_eq!(r.1.cursors, ["1"]);
    // In process too.
    let mut b = bench();
    let r = run_with(
        &mut b,
        &Runner::InProcess,
        &mut ext_runtime::http::NoNetwork,
        script,
        Limits::default(),
        Some(3),
    );
    assert_eq!(r.0.unwrap_err().kind, FailureKind::Crashed);
    assert_eq!(b.intake.vault().documents().count(), 3);
}

#[test]
fn the_posting_payload_reaches_accounting() {
    let mut b = bench();
    let r = run(
        &mut b,
        r#"
fn run(ctx) {
    intake_put(#{ type: "z_bon", source_ref: "K/1", original: "z",
        fields: #{ closing_number: 1, closing_date: "2026-11-02", register_id: "K", gross_total: dec("10") },
        posting: #{ date: "2026-11-02", register_id: "K", z_number: 1, sales_by_vat_rate: [#{ vat_key: 1, gross: dec_str(dec(10), 2) }] } })
}
"#,
    );
    assert_eq!(value(&r)["outcome"], "filed");
    let p = b.postings.0.lock().unwrap();
    assert_eq!(
        p[0].payload.as_ref().unwrap()["sales_by_vat_rate"][0]["gross"],
        "10.00"
    );
}
