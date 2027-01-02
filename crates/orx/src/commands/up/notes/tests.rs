use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body};
use axum::http::{header, Method, Request, Uri};
use futures::StreamExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::history::{
    compute_note_content_fingerprint, prune_note_history_versions, NoteVersionSnapshot,
};
use super::proxy::{
    extract_html_title, extract_meta_content, format_chinese_overview_markdown,
    is_private_or_reserved_ip, is_safe_public_http_url,
};
use super::{router, NotesBridge};

fn bridge() -> (system::paths::TemporaryDirectory, Arc<NotesBridge>) {
    let t = system::paths::TemporaryDirectory::new("orx-notes-test").expect("temp");
    let d = t.path().to_path_buf();
    let b = Arc::new(NotesBridge::new(d.clone(), d.join("notes-components")));
    (t, b)
}

async fn send(
    app: &axum::Router,
    m: Method,
    u: &str,
    h: &[(&str, &str)],
    b: Body,
) -> axum::response::Response {
    let mut r = Request::builder().method(m).uri(u);
    for (k, v) in h {
        r = r.header(*k, *v);
    }
    app.clone().oneshot(r.body(b).unwrap()).await.unwrap()
}

async fn bytes(res: axum::response::Response) -> Vec<u8> {
    to_bytes(res.into_body(), 4 << 20).await.unwrap().to_vec()
}

async fn call(app: &axum::Router, m: Method, u: &str, body: Option<Value>) -> (u16, Value) {
    let h = if body.is_some() {
        &[("content-type", "application/json")][..]
    } else {
        &[]
    };
    let b = body.map_or_else(Body::empty, |v| Body::from(v.to_string()));
    let res = send(app, m, u, h, b).await;
    (
        res.status().as_u16(),
        serde_json::from_slice(&bytes(res).await).unwrap(),
    )
}

async fn upload(app: &axum::Router, ct: &str, name: &str, data: &[u8]) -> (u16, Value) {
    let mut h = vec![("content-type", ct)];
    if !name.is_empty() {
        h.push(("x-filename", name));
    }
    let res = send(app, Method::POST, "/assets", &h, Body::from(data.to_vec())).await;
    (
        res.status().as_u16(),
        serde_json::from_slice(&bytes(res).await).unwrap(),
    )
}

#[tokio::test]
async fn health_runtime_and_unknown_routes() {
    let (_t, b) = bridge();
    let app = router(Arc::clone(&b));
    let (st, h) = call(&app, Method::GET, "/health", None).await;
    assert_eq!(st, 200);
    assert_eq!(h["uiMode"], "embedded");
    let (st, rt) = call(&app, Method::GET, "/runtime", None).await;
    assert_eq!(st, 200);
    assert_eq!(
        rt["stateFile"],
        b.path("notion-notes-dev.json").to_string_lossy().as_ref()
    );
    for p in "/frame-check /web-shot /warm-batch /log /log/n1".split_whitespace() {
        assert_eq!(call(&app, Method::GET, p, None).await.0, 404);
    }
    let spa = crate::commands::up::spa(Uri::from_static("/__notes/x")).await;
    assert_eq!(spa.status(), 404);
}

#[tokio::test]
async fn state_crud_index_view_and_cas_conflict() {
    let (_t, b) = bridge();
    let app = router(Arc::clone(&b));
    let (st, empty) = call(&app, Method::GET, "/state", None).await;
    assert_eq!(st, 200);
    assert_eq!(empty["exists"], false);

    let n1 = json!({ "id": "note_a", "title": "Alpha", "updatedAt": 100, "blocks": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Hi" }] }] });
    let n2 = json!({ "id": "note_b", "title": "Beta", "updatedAt": 200, "blocks": [{ "type": "math", "props": { "latex": "x^2" } }] });
    let put = json!({ "folders": [], "notes": [n1, n2], "baseline": empty["revision"], "updatedNoteIds": ["note_a", "note_b"], "deletedNoteIds": [] });
    let (st, saved) = call(&app, Method::PUT, "/state", Some(put)).await;
    assert_eq!(st, 200);
    assert!(b.path("notion-notes-dev.json").is_file() && b.path(".notes-state.lock").is_file());

    let (st, idx) = call(&app, Method::GET, "/state?view=index&activeId=note_b", None).await;
    assert_eq!(st, 200);
    assert_eq!(idx["partial"], true);
    assert_eq!(idx["notes"][0]["blocksOmitted"], true);
    assert_eq!(idx["notes"][0]["hasContent"], true);
    assert_eq!(idx["notes"][1]["blocks"].as_array().unwrap().len(), 1);
    let (_, na) = call(&app, Method::GET, "/note/note_a", None).await;
    assert_eq!(na["note"]["title"], "Alpha");
    let nc = Some(json!({ "id": "note_c", "title": "G", "blocks": [] }));
    let (_, pc) = call(&app, Method::POST, "/note", nc).await;
    assert_eq!(pc["note"]["id"], "note_c");

    let stale = json!({ "folders": [], "notes": [{ "id": "note_a", "title": "Stale", "updatedAt": 999, "blocks": [] }], "baseline": saved["revision"], "updatedNoteIds": ["note_a"], "deletedNoteIds": ["note_b"] });
    assert_eq!(call(&app, Method::PUT, "/state", Some(stale)).await.0, 409);
    let (_, after) = call(&app, Method::GET, "/note/note_a", None).await;
    assert_eq!(after["note"]["title"], "Alpha");
}

#[tokio::test]
async fn csrf_same_origin_guard_table() {
    let (_t, b) = bridge();
    let app = router(b);
    let chk = |put: bool, s: &'static str, host: &'static str, orig: &'static str| {
        let app = app.clone();
        async move {
            let mut h = Vec::new();
            for p in [("sec-fetch-site", s), ("host", host), ("origin", orig)] {
                if !p.1.is_empty() {
                    h.push(p);
                }
            }
            let (m, b) = if put {
                (Method::PUT, Body::from(r#"{"folders":[],"notes":[]}"#))
            } else {
                (Method::GET, Body::empty())
            };
            send(&app, m, "/state", &h, b).await.status().as_u16()
        }
    };
    assert_eq!(chk(false, "cross-site", "", "").await, 403);
    assert_eq!(
        chk(true, "", "127.0.0.1:4123", "https://evil.example").await,
        403
    );
    assert_eq!(
        chk(true, "", "127.0.0.1:4123", "ftp://127.0.0.1:4123").await,
        403
    );
    assert_eq!(chk(true, "", "", "http://127.0.0.1:4123").await, 403);
    assert_eq!(
        chk(
            true,
            "same-origin",
            "127.0.0.1:4123",
            "http://127.0.0.1:4123"
        )
        .await,
        200
    );
    assert_eq!(
        chk(true, "same-origin", "localhost", "http://localhost:80").await,
        200
    );
}

#[tokio::test]
async fn assets_components_and_history_lifecycle() {
    let (_t, b) = bridge();
    let app = router(b);

    let png = b"\x89PNG\r\n\x1a\nbody";
    let (st, up) = upload(&app, "image/png", "a%20b.png", png).await;
    assert_eq!(st, 200);
    assert_eq!(up["name"], "a b.png");
    let rel = &up["url"].as_str().unwrap()[8..];
    let dl = send(&app, Method::GET, rel, &[], Body::empty()).await;
    assert_eq!(
        dl.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    assert_eq!(bytes(dl).await, png);
    let hd = send(&app, Method::HEAD, rel, &[], Body::empty()).await;
    assert_eq!(hd.status(), 200);
    assert!(bytes(hd).await.is_empty());

    let (_, su) = upload(&app, "image/svg+xml", "", b"<svg/>").await;
    let sdl = send(
        &app,
        Method::GET,
        &su["url"].as_str().unwrap()[8..],
        &[],
        Body::empty(),
    )
    .await;
    let csp = sdl
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(csp.starts_with("sandbox;"));
    assert_eq!(upload(&app, "application/pdf", "", b"bad").await.0, 400);
    let (st_tr, _) = call(
        &app,
        Method::GET,
        "/assets/..%2Fnotion-notes-dev.json",
        None,
    )
    .await;
    assert_eq!(st_tr, 400);

    let c1 =
        json!({ "manifest": { "name": "Exp", "slashCommand": "/exp" }, "code": "<div>v1</div>" });
    let (st, r1) = call(&app, Method::PUT, "/components/exp-card", Some(c1)).await;
    assert_eq!(st, 200);
    assert_eq!(r1["component"]["manifest"]["version"], "1.0.0");
    assert_eq!(r1["component"]["manifest"]["slashCommand"], "exp");
    let c2 = json!({ "manifest": { "version": "1.0.0" }, "code": "<div>v2</div>" });
    let (_, r2) = call(&app, Method::PUT, "/components/exp-card", Some(c2)).await;
    assert_eq!(r2["component"]["manifest"]["version"], "1.0.1");
    let (_, cl) = call(&app, Method::GET, "/components", None).await;
    assert_eq!(cl["runtime"]["componentCount"], 1);
    let (st_rsv, _) = call(
        &app,
        Method::PUT,
        "/components/chat-embed",
        Some(json!({ "code": "<div/>" })),
    )
    .await;
    assert_eq!(st_rsv, 400);
    let (st_del, _) = call(&app, Method::DELETE, "/components/exp-card", None).await;
    assert_eq!(st_del, 200);

    let snap = json!({ "title": "T1", "blocks": [], "source": "manual", "label": "v1" });
    let (st, h1) = call(&app, Method::POST, "/history/note_h", Some(snap)).await;
    assert_eq!(st, 200);
    let vid = h1["version"]["id"].as_str().unwrap();
    let (_, hr) = call(&app, Method::GET, "/history", None).await;
    assert_eq!(hr["notes"], json!(["note_h"]));
    let (_, hd) = call(
        &app,
        Method::DELETE,
        &format!("/history/note_h/{vid}"),
        None,
    )
    .await;
    assert_eq!(hd["versions"], json!([]));

    let fp1 = compute_note_content_fingerprint("T", &[json!({ "id": "b", "heightPx": 100 })]);
    let fp2 = compute_note_content_fingerprint("T", &[json!({ "id": "b", "heightPx": 250 })]);
    assert_eq!(fp1, fp2);
    let snaps: Vec<NoteVersionSnapshot> = (0..10).map(|i| {
        let src = if i == 9 { "manual" } else { "auto" };
        serde_json::from_value(json!({ "id": format!("v{i}"), "noteId": "n", "ts": i, "source": src, "title": "", "blocks": [], "chars": 0, "blockCount": 0, "contentHash": format!("h{i}") })).unwrap()
    }).collect();
    let pruned = prune_note_history_versions(snaps, 4);
    assert_eq!(pruned.len(), 4);
    assert!(pruned.iter().any(|s| s.id == "v9"));
}

#[tokio::test]
async fn sse_stream_and_external_poll() {
    let (_t, b) = bridge();
    let app = router(Arc::clone(&b));
    let res = send(&app, Method::GET, "/events", &[], Body::empty()).await;
    assert_eq!(res.status(), 200);
    let mut s = res.into_body().into_data_stream();
    let t = Duration::from_secs(2);
    let ev1 = tokio::time::timeout(t, s.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&ev1).contains("event: ready"));
    let empty = Some(json!({ "folders": [], "notes": [] }));
    let _ = call(&app, Method::PUT, "/state", empty).await;
    let ev2 = tokio::time::timeout(t, s.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&ev2).contains("event: notes"));
    let ext = r#"{"folders":[],"notes":[{"id":"e1","title":"E","blocks":[]}]}"#;
    std::fs::write(b.path("notion-notes-dev.json"), ext).unwrap();
    assert!(b.poll_external_notes_change() && !b.poll_external_notes_change());
}

#[tokio::test]
async fn proxy_ssrf_pdf_ranges_and_html_helpers() {
    let bads = "http://127.0.0.1:8080/a http://localhost/a http://169.254.169.254/latest http://10.0.0.1/ http://172.16.5.1/ http://192.168.1.1/ http://100.64.0.1/ http://[::1]/ http://[::ffff:127.0.0.1]/ file:///etc/passwd ftp://example.com/a https://user:pass@example.com/ https://printer.local/ https://intranet/";
    for u in bads.split_whitespace() {
        assert!(!is_safe_public_http_url(u), "blocked: {u}");
    }
    assert!(is_safe_public_http_url("https://arxiv.org/abs/2404.09526"));
    assert!(is_safe_public_http_url("http://93.184.216.34/"));
    assert!(is_private_or_reserved_ip("fe80::1".parse().unwrap()));
    assert!(is_private_or_reserved_ip("fc00::1".parse().unwrap()));
    assert!(!is_private_or_reserved_ip("93.184.216.34".parse().unwrap()));

    let (_t, b) = bridge();
    let app = router(Arc::clone(&b));
    let uris = "/unfurl?url=http%3A%2F%2F127.0.0.1%3A9999%2Fa /favicon?url=http%3A%2F%2F169.254.169.254%2F /favicon /paper-pdf?id=..%2Fsecret";
    for u in uris.split_whitespace() {
        assert_eq!(call(&app, Method::GET, u, None).await.0, 400);
    }

    let pdir = b.path("notes-papers");
    std::fs::create_dir_all(&pdir).unwrap();
    let mut pdf = b"%PDF-1.7\n".to_vec();
    pdf.resize(2048, b'A');
    std::fs::write(pdir.join("2404.09526.pdf"), &pdf).unwrap();
    let (st, warm) = call(&app, Method::GET, "/paper-pdf?id=2404.09526v2&warm=1", None).await;
    assert_eq!(st, 200);
    assert_eq!(warm["paperId"], "2404.09526");

    let u = "/paper-pdf?id=2404.09526";
    let r_hdr = |v| [("range", v)];
    let rng = send(&app, Method::GET, u, &r_hdr("bytes=0-4"), Body::empty()).await;
    assert_eq!(rng.status(), 206);
    assert_eq!(
        rng.headers().get(header::CONTENT_RANGE).unwrap(),
        "bytes 0-4/2048"
    );
    assert_eq!(bytes(rng).await, b"%PDF-");
    let oob = send(&app, Method::GET, u, &r_hdr("bytes=9999-"), Body::empty()).await;
    assert_eq!(oob.status(), 416);
    let head = send(&app, Method::HEAD, u, &[], Body::empty()).await;
    assert_eq!(head.status(), 200);
    assert_eq!(head.headers().get(header::CONTENT_LENGTH).unwrap(), "2048");
    assert!(bytes(head).await.is_empty());

    let html = r#"<html><head><TITLE>深度研究 Hello</TITLE><meta property="og:title" content="Paper &amp; Notes"><meta content="Desc &#39;ok&#39;" name="description"></head></html>"#;
    assert_eq!(extract_html_title(html), "深度研究 Hello");
    assert_eq!(extract_meta_content(html, "og:title"), "Paper & Notes");
    assert_eq!(extract_meta_content(html, "description"), "Desc 'ok'");
    let ov = json!({ "summary": { "summary": "Takeaway", "solution": ["A"] }, "overview": "Body" });
    let md = format_chinese_overview_markdown(&ov);
    assert!(md.contains("Takeaway") && md.contains("**核心方法**") && md.contains("Body"));
}

#[tokio::test]
async fn plugins_install_serve_toggle_delete_and_security() {
    let (_t, b) = bridge();
    let app = router(Arc::clone(&b));
    let js_code = "export default () => ({ id: 'demo-ext', name: 'Demo', layer: 2 });";
    let pkg = json!({ "format": "orxplugin/v1", "manifest": { "id": "demo-ext", "name": "Demo", "version": "1.2.3" }, "entryJs": js_code, "styleCss": ".d{opacity:1}" });
    let (st, res) = call(&app, Method::POST, "/plugins", Some(pkg)).await;
    assert_eq!(
        (
            st,
            &res["plugin"]["manifest"]["id"],
            &res["plugin"]["enabled"]
        ),
        (200, &json!("demo-ext"), &json!(true))
    );
    let js = send(
        &app,
        Method::GET,
        "/plugins/demo-ext/index.js",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(js.status(), 200);
    assert!(String::from_utf8_lossy(&bytes(js).await).contains("demo-ext"));
    let css = send(
        &app,
        Method::GET,
        "/plugins/demo-ext/style.css",
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(css.status(), 200);
    assert_eq!(
        call(&app, Method::GET, "/plugins/demo-ext/..%2Fsecret", None)
            .await
            .0,
        404
    );
    let bad = Some(json!({ "manifest": { "id": "chat" }, "entryJs": "x" }));
    assert_eq!(call(&app, Method::POST, "/plugins", bad).await.0, 400);
    let off = Some(json!({ "enabled": false }));
    assert_eq!(
        call(&app, Method::PATCH, "/plugins/demo-ext", off).await.0,
        200
    );
    let ls = call(&app, Method::GET, "/plugins", None).await.1;
    assert_eq!(ls["installed"][0]["enabled"], false);
    assert_eq!(
        call(&app, Method::DELETE, "/plugins/demo-ext", None)
            .await
            .0,
        200
    );
    let ls2 = call(&app, Method::GET, "/plugins", None).await.1;
    assert!(ls2["installed"].as_array().unwrap().is_empty());
}
