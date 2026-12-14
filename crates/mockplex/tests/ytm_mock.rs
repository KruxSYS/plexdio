//! The mock YouTube Music answers like the real service where Plexdio depends on it.

use mockplex::{ytm, MockConfig, MockServer};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpStream;

/// Minimal HTTP/1.1 client (mockplex has no HTTP client dependency).
fn http(
    server: &MockServer,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
) -> (u16, Vec<u8>) {
    let mut s = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).unwrap();
    s.write_all(body).unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).unwrap();
    let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&out[..split]).to_string();
    let code = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (code, out[split + 4..].to_vec())
}

fn post(server: &MockServer, ep: &str, body: Value, signed_in: bool, visitor: bool) -> Value {
    let auth = "SAPISIDHASH 1765700000_0123456789abcdef0123456789abcdef01234567";
    let mut h = vec![("Content-Type", "application/json")];
    if signed_in {
        h.push(("Cookie", ytm::COOKIE));
        h.push(("Authorization", auth));
    }
    if visitor {
        h.push(("X-Goog-Visitor-Id", ytm::VISITOR_DATA));
    }
    let (code, bytes) = http(
        server,
        "POST",
        &format!("/youtubei/v1/{ep}?prettyPrint=false"),
        &h,
        body.to_string().as_bytes(),
    );
    assert_eq!(code, 200, "{ep}");
    serde_json::from_slice(&bytes).unwrap()
}

fn logged_in(v: &Value) -> &str {
    v.pointer("/responseContext/serviceTrackingParams/0/params/0/value")
        .and_then(Value::as_str)
        .unwrap()
}

#[test]
fn library_needs_the_cookie_and_hash_and_expiry_signs_out() {
    let server = MockServer::start(MockConfig::default()).unwrap();
    let liked = json!({ "browseId": "FEmusic_liked_videos" });
    let v = post(&server, "browse", liked.clone(), true, false);
    assert_eq!(logged_in(&v), "1");
    assert!(v.to_string().contains("ytMockSong1"));
    let v = post(&server, "browse", liked.clone(), false, false);
    assert_eq!(logged_in(&v), "0");
    assert!(!v.to_string().contains("ytMockSong1"));
    server.with_ytm(|y| y.expired = true);
    let v = post(&server, "browse", liked, true, false);
    assert_eq!(logged_in(&v), "0");
    let menu = post(&server, "account/account_menu", json!({}), true, false);
    assert!(!menu.to_string().contains(ytm::ACCOUNT_NAME));
}

#[test]
fn liked_songs_paginate_with_continuations() {
    let server = MockServer::start(MockConfig::default()).unwrap();
    let first = post(
        &server,
        "browse",
        json!({ "browseId": "FEmusic_liked_videos" }),
        true,
        false,
    );
    assert!(first.to_string().contains("\"continuation\":\"liked:4\""));
    let next = post(
        &server,
        "browse",
        json!({ "continuation": "liked:4" }),
        true,
        false,
    );
    let s = next.to_string();
    assert!(
        s.contains("musicShelfContinuation")
            && s.contains("ytMockSong7")
            && !s.contains("nextContinuationData")
    );
}

#[test]
fn player_needs_a_visitor_id_and_streams_serve_closed_ranges() {
    let server = MockServer::start(MockConfig::default()).unwrap();
    let req =
        json!({ "videoId": "ytMockSong1", "context": { "client": { "clientName": "VISIONOS" } } });
    let bot = post(&server, "player", req.clone(), false, false);
    assert_eq!(
        bot.pointer("/playabilityStatus/status").unwrap(),
        "LOGIN_REQUIRED"
    );
    let ok = post(&server, "player", req, false, true);
    assert_eq!(ok.pointer("/playabilityStatus/status").unwrap(), "OK");
    let f140 = ok
        .pointer("/streamingData/adaptiveFormats")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["itag"] == 140)
        .unwrap()
        .clone();
    let len: usize = f140["contentLength"].as_str().unwrap().parse().unwrap();
    let path = f140["url"]
        .as_str()
        .unwrap()
        .strip_prefix(&server.url)
        .unwrap()
        .to_string();
    let (code, body) = http(&server, "GET", &path, &[("Range", "bytes=0-99")], b"");
    assert_eq!((code, body.len()), (206, 100));
    let (code, body) = http(
        &server,
        "GET",
        &path,
        &[("Range", &format!("bytes=100-{}", len + 50))],
        b"",
    );
    assert_eq!((code, body.len()), (206, len - 100));
    assert_eq!(server.with_ytm(|y| y.stream_calls["ytMockSong1"]), 2);
}

#[test]
fn faults_break_single_videos_and_clients() {
    let mut cfg = MockConfig::default();
    cfg.ytm.bad_videos.insert("ytMockSong2".into());
    cfg.ytm.no_140.insert("ytMockSong3".into());
    cfg.ytm.dead_clients.insert("VISIONOS".into());
    let server = MockServer::start(cfg).unwrap();
    let ask = |vid: &str, client: &str| {
        post(
            &server,
            "player",
            json!({ "videoId": vid, "context": { "client": { "clientName": client } } }),
            false,
            true,
        )
    };
    assert_eq!(
        ask("ytMockSong1", "VISIONOS")["playabilityStatus"]["status"],
        "UNPLAYABLE"
    );
    assert_eq!(
        ask("ytMockSong1", "IOS_PRODUCER")["playabilityStatus"]["status"],
        "OK"
    );
    assert_eq!(
        ask("ytMockSong2", "IOS_PRODUCER")["playabilityStatus"]["status"],
        "ERROR"
    );
    let no140 = ask("ytMockSong3", "IOS_PRODUCER");
    assert!(no140["streamingData"]["adaptiveFormats"]
        .as_array()
        .unwrap()
        .iter()
        .all(|f| f["itag"] != 140));
}

#[test]
fn pages_search_and_art() {
    let server = MockServer::start(MockConfig::default()).unwrap();
    let home = post(
        &server,
        "browse",
        json!({ "browseId": "FEmusic_home" }),
        false,
        false,
    )
    .to_string();
    assert!(
        home.contains("musicCarouselShelfRenderer")
            && home.contains("MPREb_mockTidalLights")
            && home.contains("VLPLmockCoastalDrive")
    );
    let album = post(
        &server,
        "browse",
        json!({ "browseId": "MPREb_mockTidalLights" }),
        false,
        false,
    )
    .to_string();
    assert!(album.contains("musicResponsiveHeaderRenderer") && album.contains("Lighthouse Keeper"));
    let artist = post(
        &server,
        "browse",
        json!({ "browseId": "UCmockNeonHarbour0000001" }),
        false,
        false,
    )
    .to_string();
    assert!(artist.contains("musicImmersiveHeaderRenderer") && artist.contains("Tidal Lights"));
    let found = post(
        &server,
        "search",
        json!({ "query": "static" }),
        false,
        false,
    )
    .to_string();
    assert!(
        found.contains("Static Bloom")
            && found.contains("Juniper Static")
            && !found.contains("Harbour Lights")
    );
    let (code, jpg) = http(
        &server,
        "GET",
        "/ytm/art/MPREb_mockTidalLights=w226-h226-l90-rj",
        &[],
        b"",
    );
    assert_eq!(code, 200);
    assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
}
