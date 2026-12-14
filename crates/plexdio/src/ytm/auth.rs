//! The YouTube Music sign-in: a cookie from the user's own browser session.
//!
//! Google no longer lets third-party apps use a shared OAuth client for YouTube Music, so the
//! sign-in reuses the browser's session, like ytmusicapi's "browser" authentication: the user copies
//! the request headers (or just the `Cookie` value, or "Copy as cURL") of any music.youtube.com
//! request. Signed-in calls send that cookie plus `Authorization: SAPISIDHASH <ts>_<sha1>`.
//! The cookie is a secret: it lives in the secure store and is never logged.

use std::time::{SystemTime, UNIX_EPOCH};

pub const ORIGIN: &str = "https://music.youtube.com";

/// Pull the cookie out of whatever the user pasted: a raw `Cookie` value, a block of request
/// headers (Firefox/Chrome "Copy request headers"), or a "Copy as cURL" command line.
pub fn parse_cookie(pasted: &str) -> Result<String, &'static str> {
    let s = pasted.trim();
    if s.is_empty() {
        return Err("Paste the request headers or the cookie first.");
    }
    let mut cookie = None;
    // cURL: -H 'cookie: …' / --header "Cookie: …" / -b '…'
    for (i, _) in s.match_indices(['\'', '"']) {
        let quote = &s[i..i + 1];
        let rest = &s[i + 1..];
        let Some(end) = rest.find(quote) else {
            continue;
        };
        let inner = &rest[..end];
        let before = s[..i].trim_end();
        if let Some(v) = strip_name(inner) {
            cookie = Some(v.to_string());
            break;
        }
        if before.ends_with(" -b") || before.ends_with("--cookie") {
            cookie = Some(inner.to_string());
            break;
        }
    }
    // Header block: a line "Cookie: …" (or "cookie\n…" as Chrome's DevTools copies it).
    if cookie.is_none() {
        let lines: Vec<&str> = s.lines().map(str::trim).collect();
        for (i, line) in lines.iter().enumerate() {
            if let Some(v) = strip_name(line) {
                cookie = Some(v.to_string());
                break;
            }
            if line.eq_ignore_ascii_case("cookie") || line.eq_ignore_ascii_case("cookie:") {
                if let Some(next) = lines.get(i + 1) {
                    cookie = Some(next.to_string());
                    break;
                }
            }
        }
    }
    // Otherwise the whole thing is the cookie value.
    let cookie = cookie.unwrap_or_else(|| s.lines().map(str::trim).collect::<Vec<_>>().join(" "));
    let cookie = cookie.trim().trim_end_matches(';').trim().to_string();
    if sapisid(&cookie).is_none() {
        return Err("That doesn't contain a signed-in YouTube cookie (no SAPISID). Copy the headers of a music.youtube.com request while signed in.");
    }
    if cookie.contains(['\n', '\r']) {
        return Err("The cookie spans several lines; copy it again.");
    }
    Ok(cookie)
}

fn strip_name(line: &str) -> Option<&str> {
    let (name, value) = line.split_once(':')?;
    name.trim()
        .eq_ignore_ascii_case("cookie")
        .then(|| value.trim())
}

/// The `SAPISID` (or `__Secure-3PAPISID`) value of a cookie.
pub fn sapisid(cookie: &str) -> Option<&str> {
    let mut fallback = None;
    for kv in cookie.split(';') {
        let (k, v) = kv.trim().split_once('=')?;
        match k.trim() {
            "SAPISID" if !v.is_empty() => return Some(v.trim()),
            "__Secure-3PAPISID" if !v.is_empty() => fallback = Some(v.trim()),
            _ => {}
        }
    }
    fallback
}

/// `SAPISIDHASH <ts>_<sha1(ts + " " + sapisid + " " + origin)>`.
pub fn sapisidhash(sapisid: &str, origin: &str, unix_secs: u64) -> String {
    let input = format!("{unix_secs} {sapisid} {origin}");
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, input.as_bytes());
    let hex: String = digest.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    format!("SAPISIDHASH {unix_secs}_{hex}")
}

/// The `Authorization` header for a cookie, at the current time.
pub fn authorization(cookie: &str) -> Option<String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    sapisid(cookie).map(|s| sapisidhash(s, ORIGIN, now))
}

/// Remove cookie values from a string before it goes near a log.
pub fn redact(s: &str, cookie: Option<&str>) -> String {
    let mut out = s.to_string();
    if let Some(c) = cookie {
        for kv in c.split(';') {
            if let Some((_, v)) = kv.split_once('=') {
                let v = v.trim();
                if v.len() >= 4 {
                    out = out.replace(v, "***");
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: &str =
        "SID=abc; HSID=def; SAPISID=sapi/xyz; __Secure-3PAPISID=sapi/xyz; LOGIN_INFO=AFmmF2s";

    #[test]
    fn raw_cookie() {
        assert_eq!(parse_cookie(&format!("  {C};\n")).unwrap(), C);
    }

    #[test]
    fn firefox_header_block() {
        let block = format!("POST /youtubei/v1/browse HTTP/2\nHost: music.youtube.com\nUser-Agent: Mozilla/5.0\nCookie: {C}\nX-Goog-AuthUser: 0\n");
        assert_eq!(parse_cookie(&block).unwrap(), C);
    }

    #[test]
    fn chrome_header_block() {
        let block = format!(":authority\nmusic.youtube.com\ncookie\n{C}\nx-goog-authuser\n0\n");
        assert_eq!(parse_cookie(&block).unwrap(), C);
    }

    #[test]
    fn curl_command() {
        let curl = format!("curl 'https://music.youtube.com/youtubei/v1/browse?prettyPrint=false' -X POST -H 'User-Agent: Mozilla/5.0' -H 'Cookie: {C}' --data-raw '{{}}'");
        assert_eq!(parse_cookie(&curl).unwrap(), C);
        let curl_b = format!("curl 'https://music.youtube.com/' -b '{C}' -H 'x: y'");
        assert_eq!(parse_cookie(&curl_b).unwrap(), C);
    }

    #[test]
    fn rejects_signed_out_cookies() {
        assert!(parse_cookie("VISITOR_INFO1_LIVE=abc; YSC=def").is_err());
        assert!(parse_cookie("").is_err());
    }

    #[test]
    fn sapisid_falls_back_to_secure_3p() {
        assert_eq!(sapisid(C), Some("sapi/xyz"));
        assert_eq!(sapisid("__Secure-3PAPISID=only; X=1"), Some("only"));
        assert_eq!(sapisid("X=1"), None);
    }

    #[test]
    fn hash_matches_the_reference() {
        // Python: hashlib.sha1(b"1700000000 abc https://music.youtube.com").hexdigest(), the same
        // input ytmusicapi's get_authorization hashes.
        assert_eq!(
            sapisidhash("abc", ORIGIN, 1_700_000_000),
            "SAPISIDHASH 1700000000_2f3ec011e870f3fbd0238c090c2062c208cead32"
        );
    }

    #[test]
    fn redaction_hides_values() {
        let line = format!("failed with cookie {C}");
        let r = redact(&line, Some(C));
        assert!(!r.contains("sapi/xyz") && !r.contains("AFmmF2s"));
    }
}
