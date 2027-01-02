use std::collections::HashMap;
use std::io::{Read as _, Seek as _};
use std::net::IpAddr;
use std::sync::Mutex;

use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse as _, Response};
use futures::StreamExt as _;
use serde_json::{json, Value};
use tokio::net::lookup_host;
use url::Url;

use super::{
    blocking, hdr, json_ok, qstr, write_atomic, Bridge, NotesBridge, NotesError, NotesRes, Q,
};

type FetchOut = (StatusCode, String, String, Vec<u8>);
const UA: &[(&str, &str)] = &[("user-agent", "OpenResearch-Notes/1.0"), ("accept", "*/*")];
const AX_API: &str = "https://api.alphaxiv.org/papers/v3";
const AX_PDF: &str = "https://pdfs.assets.alphaxiv.org";
const LOCALS: &[&str] = &[".localhost", ".local", ".internal", ".home.arpa"];
const SAFE_FAVICON_MIMES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/x-icon",
    "image/vnd.microsoft.icon",
    "image/bmp",
    "image/avif",
];

#[derive(Default)]
pub(super) struct ProxyCaches(Mutex<HashMap<String, (i64, Value)>>);
impl ProxyCaches {
    fn get(&self, k: &str, ttl: i64) -> Option<Value> {
        let (ts, v) = self.0.lock().ok()?.get(k).cloned()?;
        (system::now_ms().saturating_sub(ts) < ttl).then_some(v)
    }
    fn put(&self, k: String, v: Value) {
        let Ok(mut m) = self.0.lock() else { return };
        if m.len() >= 128 && !m.contains_key(&k) {
            if let Some(o) = m.keys().next().cloned() {
                m.remove(&o);
            }
        }
        m.insert(k, (system::now_ms(), v));
    }
}
fn bad_gw(m: impl std::fmt::Display) -> NotesError {
    NotesError::msg(StatusCode::BAD_GATEWAY, m)
}
pub(super) fn is_private_or_reserved_ip(ip: IpAddr) -> bool {
    let p4 = |v: std::net::Ipv4Addr| {
        let [a, b, ..] = v.octets();
        let r = a == 0 || a >= 224 || (a == 100 && (64..=127).contains(&b));
        r || v.is_private() || v.is_loopback() || v.is_link_local()
    };
    match ip {
        IpAddr::V4(v) => p4(v),
        IpAddr::V6(v) => {
            let s = v.segments();
            let v4 = (u32::from(s[6]) << 16) | u32::from(s[7]);
            let loc = (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80;
            let map = v.to_ipv4_mapped().is_some_and(p4) || (s[..6] == [0; 6] && p4(v4.into()));
            v.is_unspecified() || v.is_loopback() || v.is_multicast() || loc || map
        }
    }
}
fn clean_host(u: &Url) -> Option<String> {
    let h = u.host_str()?.trim_matches(['[', ']']).trim_end_matches('.');
    (!h.is_empty()).then(|| h.to_ascii_lowercase())
}
pub(super) fn is_safe_public_http_url(raw: &str) -> bool {
    let Ok(u) = Url::parse(raw) else { return false };
    let pub_u =
        matches!(u.scheme(), "http" | "https") && u.username().is_empty() && u.password().is_none();
    let Some(h) = pub_u.then(|| clean_host(&u)).flatten() else {
        return false;
    };
    let loc = h == "localhost" || LOCALS.iter().any(|s| h.ends_with(s));
    !loc && h
        .parse::<IpAddr>()
        .map_or(h.contains('.'), |ip| !is_private_or_reserved_ip(ip))
}
async fn fetch_safe(url: &str, hs: &[(&str, &str)], l: (u64, usize, bool)) -> NotesRes<FetchOut> {
    let (secs, max, trunc, bad) = (l.0, l.1, l.2, NotesError::bad);
    ensure!(is_safe_public_http_url(url) => bad("Private URL blocked."));
    let mut cur = url.to_string();
    for hop in 0..=5 {
        let u = Url::parse(&cur).map_err(|_| bad("Invalid URL."))?;
        let host = clean_host(&u).ok_or_else(|| bad("Missing host."))?;
        let port = u.port_or_known_default().unwrap_or(443);
        let addrs: Vec<std::net::SocketAddr> = match host.parse::<IpAddr>() {
            Ok(ip) => vec![(ip, port).into()],
            Err(_) => lookup_host((&*host, port)).await.map_err(bad_gw)?.collect(),
        };
        let priv_ip = addrs.iter().any(|a| is_private_or_reserved_ip(a.ip()));
        ensure!(!addrs.is_empty() => bad_gw("No DNS records."); !priv_ip => bad("Private URL blocked."));
        let mut cb = system::net::remote_client().redirect(reqwest::redirect::Policy::none());
        cb = cb
            .timeout(std::time::Duration::from_secs(secs))
            .resolve_to_addrs(&host, &addrs);
        let cli = cb.build().map_err(bad_gw)?;
        let q = hs.iter().fold(cli.get(&cur), |q, &(k, v)| q.header(k, v));
        let r = q.send().await.map_err(bad_gw)?;
        if r.status().is_redirection() {
            let loc = hdr(r.headers(), "location").to_string();
            drop(r);
            ensure!(hop < 5 && !loc.is_empty() => bad_gw("Redirect error."));
            cur = u.join(&loc).map_err(|_| bad("Invalid redirect."))?.into();
            ensure!(is_safe_public_http_url(&cur) => bad("Private redirect blocked."));
            continue;
        }
        let (st, mut out) = (r.status(), Vec::new());
        let ct = hdr(r.headers(), "content-type").to_string();
        if st.is_success() {
            let big = || bad_gw("Response too large.");
            ensure!(trunc || !r.content_length().is_some_and(|n| n as usize > max) => big());
            let mut strm = r.bytes_stream();
            while let Some(c) = strm.next().await {
                let (c, rem) = (c.map_err(bad_gw)?, max.saturating_sub(out.len()));
                ensure!(c.len() <= rem || trunc => big());
                out.extend_from_slice(&c[..c.len().min(rem)]);
                if c.len() > rem {
                    break;
                }
            }
        }
        return Ok((st, cur, ct, out));
    }
    Err(bad_gw("Redirect limit."))
}
fn validate_paper_id(raw: &str) -> NotesRes<String> {
    let t = raw.trim();
    let dig = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let base = match t.rfind(['v', 'V']) {
        Some(i) if i > 0 && dig(&t[i + 1..]) => &t[..i],
        _ => t,
    };
    let cat = |c: &str| !c.is_empty() && c.bytes().all(|b| b.is_ascii_alphabetic() || b == b'-');
    let ok = match base.split_once('.') {
        Some((a, b)) => a.len() == 4 && (4..=5).contains(&b.len()) && dig(a) && dig(b),
        None => matches!(base.split_once('/'), Some((c, n)) if cat(c) && n.len() == 7 && dig(n)),
    };
    let err = || NotesError::bad("Invalid paper id.");
    ok.then(|| base.into()).ok_or_else(err)
}
async fn ensure_pdf(b: &NotesBridge, id: &str) -> NotesRes<(std::path::PathBuf, u64, bool)> {
    let dir = b.path("notes-papers");
    let dest = dir.join(format!("{}.pdf", id.replace('/', "_")));
    let ok_m = |m: &std::fs::Metadata| m.is_file() && m.len() > 1024;
    if let Some(m) = std::fs::metadata(&dest).ok().filter(ok_m) {
        return Ok((dest, m.len(), true));
    }
    let (enc, mut got) = (urlencoding::encode(id), None);
    for host in ["export.arxiv.org", "arxiv.org"] {
        let u = format!("https://{host}/pdf/{enc}");
        if let Ok((st, _, _, bs)) = fetch_safe(&u, UA, (45, 90 << 20, false)).await {
            if st.is_success() && bs.len() >= 1024 && bs.starts_with(b"%PDF-") {
                got = Some(bs);
                break;
            }
        }
    }
    let bytes = got.ok_or_else(|| bad_gw(format!("No valid PDF for {id}.")))?;
    let (len, dst) = (bytes.len() as u64, dest.clone());
    blocking(move || {
        write_atomic(&dst, &bytes)?;
        let mut pdfs = Vec::new();
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = e.path();
            if let Some(m) = e
                .metadata()
                .ok()
                .filter(|m| m.is_file() && p.extension().is_some_and(|s| s == "pdf"))
            {
                pdfs.push((m.modified().unwrap_or(std::time::UNIX_EPOCH), p));
            }
        }
        pdfs.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (_, p) in pdfs.into_iter().skip(45) {
            let _ = std::fs::remove_file(p);
        }
        Ok(())
    })
    .await?;
    Ok((dest, len, false))
}
fn parse_range(raw: &str, total: u64) -> Option<(u64, u64)> {
    let (s, e) = raw.trim().strip_prefix("bytes=")?.split_once('-')?;
    if s.contains(',') || e.contains(',') || total == 0 {
        return None;
    }
    if s.is_empty() {
        let suf: u64 = e.parse().ok().filter(|&n| n > 0)?;
        return Some((total.saturating_sub(suf), total - 1));
    }
    let start: u64 = s.parse().ok().filter(|&n| n < total)?;
    let pe = e.parse::<u64>().ok().map(|n| n.min(total - 1));
    let end = if e.is_empty() { total - 1 } else { pe? };
    (end >= start).then_some((start, end))
}
pub(super) async fn paper_pdf(State(b): Bridge, Query(q): Q, m: Method, hm: HeaderMap) -> NotesRes {
    let id = validate_paper_id(qstr(&q, "id"))?;
    let (path, total, cached) = ensure_pdf(&b, &id).await?;
    if qstr(&q, "warm") == "1" {
        let v = json!({ "ok": true, "paperId": id, "cached": cached, "bytes": total });
        return Ok(json_ok(&v));
    }
    let (head, rng) = (m == Method::HEAD, hdr(&hm, "range"));
    let parsed = (!head && !rng.is_empty()).then(|| parse_range(rng, total));
    if parsed == Some(None) {
        let cr = ("content-range", format!("bytes */{total}"));
        let hs = [("accept-ranges", "bytes".into()), cr];
        return Ok((StatusCode::RANGE_NOT_SATISFIABLE, hs).into_response());
    }
    let range = parsed.flatten();
    let (st, len, body) = if head {
        (200u16, total, Body::empty())
    } else {
        let data = blocking(move || {
            let Some((s, e)) = range else {
                return Ok(std::fs::read(&path)?);
            };
            let (mut f, mut buf) = (std::fs::File::open(&path)?, vec![0u8; (e - s + 1) as usize]);
            f.seek(std::io::SeekFrom::Start(s))?;
            f.read_exact(&mut buf)?;
            Ok(buf)
        })
        .await?;
        let st = if range.is_some() { 206 } else { 200 };
        (st, data.len() as u64, Body::from(data))
    };
    let disp = format!("inline; filename=\"{}.pdf\"", urlencoding::encode(&id));
    let mut res = Response::builder()
        .status(st)
        .header("content-type", "application/pdf")
        .header("content-disposition", disp)
        .header("accept-ranges", "bytes")
        .header("cache-control", "public, max-age=31536000, immutable")
        .header("content-length", len);
    if let Some((s, e)) = range {
        res = res.header("content-range", format!("bytes {s}-{e}/{total}"));
    }
    Ok(res.body(body)?)
}
pub(super) fn format_chinese_overview_markdown(ov: &Value) -> String {
    fn trim(v: &Value) -> Option<&str> {
        v.as_str().map(str::trim).filter(|s| !s.is_empty())
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(s) = trim(&ov["summary"]["summary"]) {
        parts.push(format!("> **AI 核心导读** — {s}"));
    }
    let mut dig = Vec::new();
    let secs = "研究问题:originalProblem 核心方法:solution 关键洞察:keyInsights 实验结果:results";
    for (lbl, k) in secs.split(' ').filter_map(|p| p.split_once(':')) {
        let arr = ov["summary"][k].as_array().map_or(&[][..], Vec::as_slice);
        let rows: Vec<_> = arr.iter().take(3).filter_map(trim).collect();
        if !rows.is_empty() {
            dig.push(format!("**{lbl}**\n- {}", rows.join("\n- ")));
        }
    }
    if !dig.is_empty() {
        parts.push(dig.join("\n\n"));
    }
    if let Some(body) = trim(&ov["overview"]) {
        let pfx = if parts.is_empty() { "" } else { "---\n\n" };
        parts.push(format!("{pfx}{body}"));
    } else if parts.is_empty() {
        let zh = |s: &&str| s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c));
        if let Some(abs) = trim(&ov["abstract"]).filter(zh) {
            parts.push(format!("### 中文摘要\n\n{abs}"));
        }
    }
    parts.join("\n\n").trim().into()
}
pub(super) async fn paper_overview(State(b): Bridge, Query(q): Q) -> NotesRes {
    let id = validate_paper_id(qstr(&q, "id"))?;
    let (refresh, enc) = (qstr(&q, "refresh") == "1", urlencoding::encode(&id));
    let meta_url = format!("{AX_API}/{enc}");
    let ax_pdf = |m: &Value| {
        let u = m["universalId"].as_str().unwrap_or(&id);
        let v = m["versionLabel"].as_str().unwrap_or("");
        format!("{AX_PDF}/{}.pdf", urlencoding::encode(&format!("{u}{v}")))
    };
    let cached = |k: &str, ttl| (!refresh).then(|| b.proxy_caches.get(k, ttl)).flatten();
    if qstr(&q, "fulltext") == "1" {
        let key = format!("ft:{id}");
        if let Some(c) = cached(&key, 30 * 60_000) {
            return Ok(json_ok(&c));
        }
        let md_u = format!("https://www.alphaxiv.org/abs/{enc}.md");
        let (mst, _, _, mbs) = fetch_safe(&meta_url, UA, (8, 512 << 10, true)).await?;
        ensure!(mst.is_success() => bad_gw(format!("alphaXiv metadata HTTP {}.", mst.as_u16())));
        let meta: Value = serde_json::from_slice(&mbs).map_err(bad_gw)?;
        let pdf_url = ax_pdf(&meta);
        let (st, _, _, bs) = fetch_safe(&md_u, UA, (12, 4 << 20, true)).await?;
        ensure!(st.is_success() => bad_gw(format!("alphaXiv fulltext HTTP {}.", st.as_u16())));
        let md = String::from_utf8_lossy(&bs).trim().to_string();
        let out = json!({ "ok": true, "paperId": id, "pdfUrl": pdf_url, "fullTextMarkdown": md });
        if !md.is_empty() {
            b.proxy_caches.put(key, out.clone());
        }
        return Ok(json_ok(&out));
    }
    let zh = "https://www.alphaxiv.org/zh";
    let (ov_url, abs_url) = (format!("{zh}/overview/{enc}"), format!("{zh}/abs/{enc}"));
    let key = format!("ov:{id}");
    if let Some(c) = cached(&key, 15 * 60_000) {
        return Ok(json_ok(&c));
    }
    let out = async {
        let (st, _, _, bs) = fetch_safe(&meta_url, UA, (10, 512 << 10, true)).await?;
        ensure!(st.is_success() => bad_gw(format!("alphaXiv metadata HTTP {}.", st.as_u16())));
        let meta: Value = serde_json::from_slice(&bs).map_err(bad_gw)?;
        let ver = meta["versionId"].as_str().ok_or_else(|| bad_gw("Missing paper version."))?;
        let (zst, _, _, zbs) = fetch_safe(&format!("{AX_API}/{}/overview/zh", urlencoding::encode(ver)), UA, (12, 2 << 20, true)).await?;
        let (mut zh_title, mut md) = (String::new(), String::new());
        if zst.is_success() {
            if let Ok(ov) = serde_json::from_slice::<Value>(&zbs) {
                zh_title = ov["title"].as_str().map_or("", str::trim).into();
                md = format_chinese_overview_markdown(&ov);
            }
        } else {
            ensure!(zst == StatusCode::NOT_FOUND => bad_gw(format!("alphaXiv overview HTTP {}.", zst.as_u16())));
        }
        let src = if md.is_empty() { "pending_zh" } else { "overview_zh" };
        Ok(json!({ "ok": true, "paperId": id, "source": src, "zhTitle": zh_title, "markdown": md, "pdfUrl": ax_pdf(&meta), "overviewUrl": ov_url, "absUrl": abs_url }))
    }.await.map_err(|e: NotesError| e.merge(json!({ "overviewUrl": ov_url })))?;
    if out["source"] == "overview_zh" {
        b.proxy_caches.put(key, out.clone());
    }
    Ok(json_ok(&out))
}
fn dec_html(s: &str) -> String {
    let s = s.replace("&amp;", "&").replace("&quot;", "\"");
    s.replace("&#39;", "'").trim().into()
}
pub(super) fn extract_html_title(html: &str) -> String {
    let low = html.to_ascii_lowercase();
    let s = low
        .find("<title")
        .and_then(|i| low[i..].find('>').map(|o| i + o + 1));
    let t = s.and_then(|s| low[s..].find("</title>").map(|e| &html[s..s + e]));
    t.filter(|x| !x.contains('<'))
        .map_or_else(String::new, dec_html)
}
fn meta_attr(tl: &str, to: &str, k: &str) -> Option<String> {
    let mut i = 0;
    while let Some(r) = tl[i..].find(k) {
        let (ks, ke) = (i + r, i + r + k.len());
        i = ke;
        let rest = to[ke..].trim_start();
        if (ks == 0 || tl.as_bytes()[ks - 1].is_ascii_whitespace()) && rest.starts_with('=') {
            let v = rest[1..].trim_start();
            let q = *v.as_bytes().first().filter(|b| matches!(b, b'"' | b'\''))?;
            return Some(dec_html(&v[1..1 + v[1..].find(q as char)?]));
        }
    }
    None
}
pub(super) fn extract_meta_content(html: &str, name: &str) -> String {
    let (low, mut pos) = (html.to_ascii_lowercase(), 0);
    while let Some(r) = low[pos..].find("<meta") {
        let s = pos + r + 5;
        let Some(e) = low[s..].find('>') else { break };
        pos = s + e + 1;
        let (tl, to) = (&low[s..s + e], &html[s..s + e]);
        let hit = meta_attr(tl, to, "property").or_else(|| meta_attr(tl, to, "name"));
        if hit.is_some_and(|v| v.eq_ignore_ascii_case(name)) {
            let c = meta_attr(tl, to, "content").unwrap_or_default();
            if !c.is_empty() {
                return c;
            }
        }
    }
    String::new()
}
pub(super) async fn unfurl(State(b): Bridge, Query(q): Q) -> NotesRes {
    let raw = qstr(&q, "url").trim().to_string();
    let bad = NotesError::bad("Only public http/https URLs are allowed.");
    ensure!(is_safe_public_http_url(&raw) => bad.merge(json!({ "ok": false })));
    let key = format!("uf:{raw}");
    if let Some(c) = b.proxy_caches.get(&key, 15 * 60_000) {
        return Ok(json_ok(&c));
    }
    let ua = "Mozilla/5.0 Chrome/126.0.0.0 Safari/537.36";
    let hs = [("user-agent", ua), ("accept", "text/html,*/*;q=0.8")];
    let out = async {
        let (_, resolved, _, bytes) = fetch_safe(&raw, &hs, (6, 256 << 10, true)).await?;
        let html: String = String::from_utf8_lossy(&bytes).chars().take(140_000).collect();
        let pick = |ks: &[&str]| ks.iter().map(|k| extract_meta_content(&html, k)).find(|s| !s.is_empty());
        let title = pick(&["og:title", "twitter:title"]).unwrap_or_else(|| extract_html_title(&html));
        let desc = pick(&["og:description", "description", "twitter:description"]).unwrap_or_default();
        let cover = pick(&["og:image", "twitter:image"])
            .and_then(|c| Some(Url::parse(&resolved).ok()?.join(&c).ok()?.to_string()))
            .filter(|u| is_safe_public_http_url(u)).unwrap_or_default();
        Ok(json!({ "ok": true, "url": raw, "resolvedUrl": resolved, "title": title, "description": desc, "coverImage": cover }))
    }.await.map_err(|e: NotesError| e.merge(json!({ "ok": false, "url": raw, "resolvedUrl": raw, "title": "", "description": "", "coverImage": "" })))?;
    b.proxy_caches.put(key, out.clone());
    Ok(json_ok(&out))
}
pub(super) async fn favicon(Query(q): Q) -> NotesRes {
    let raw = qstr(&q, "url").trim();
    let bad = || NotesError::bad("Only public http/https URLs are allowed.");
    ensure!(is_safe_public_http_url(raw) => bad());
    let u = Url::parse(raw)
        .and_then(|u| u.join("/favicon.ico"))
        .map_err(|_| bad())?;
    ensure!(is_safe_public_http_url(u.as_str()) => bad());
    let (st, _, raw_ct, bytes) = fetch_safe(u.as_str(), UA, (5, 512 << 10, false)).await?;
    ensure!(st.is_success() && !bytes.is_empty() => NotesError::msg(StatusCode::NOT_FOUND, "Favicon not found."));
    let c = raw_ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let trimmed = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let trimmed = trimmed
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map_or(&[][..], |i| &trimmed[i..]);
    let has_svg = bytes.windows(4).any(|w| w.eq_ignore_ascii_case(b"<svg"));
    if c.contains("svg")
        || c.contains("xml")
        || c.contains("html")
        || trimmed.starts_with(b"<")
        || has_svg
    {
        return Err(NotesError::msg(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "SVG favicons are not allowed.",
        ));
    }
    let ct = if let Some(&allowed) = SAFE_FAVICON_MIMES.iter().find(|&&m| m == c) {
        allowed
    } else if c.is_empty() || c == "application/octet-stream" {
        "image/x-icon"
    } else {
        return Err(NotesError::msg(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Unsupported favicon media type.",
        ));
    };
    let cc = ("cache-control", "public, max-age=86400");
    let ns = ("x-content-type-options", "nosniff");
    let csp = ("content-security-policy", "default-src 'none'; sandbox");
    Ok((StatusCode::OK, [("content-type", ct), cc, ns, csp], bytes).into_response())
}
