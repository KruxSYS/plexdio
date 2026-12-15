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

/// Cookies the session cannot do without: a `Set-Cookie` never removes these.
const KEEP: &[&str] = &["SAPISID", "__Secure-3PAPISID", "__Secure-1PAPISID"];

/// Merge `Set-Cookie` response headers into a `Cookie` request value, as a browser's jar would:
/// a cookie is replaced by name, a deleted or expired one (`Max-Age<=0`, an `Expires` in the past,
/// an empty value) is dropped, except the SAPISID ones. Google rotates `__Secure-*PSIDTS`, SIDCC
/// and friends this way. `Some(new)` only when the cookie changed. Every cookie is taken (see
/// [`merge`] for the domain-checked version the client uses).
pub fn merge_set_cookie(cookie: &str, set_cookies: &[&str]) -> Option<String> {
    merge(cookie, set_cookies, true).map(|m| m.cookie)
}

/// A changed cookie and the names that changed (added, replaced or dropped).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merged {
    pub cookie: String,
    pub changed: Vec<String>,
}

/// May a `Set-Cookie` with this `Domain` attribute (`None`: host-only) join the youtube.com jar?
/// Host-only cookies count only when the answer came from a youtube.com host (`host_ok`).
pub fn domain_ok(domain: Option<&str>, host_ok: bool) -> bool {
    match domain {
        None => host_ok,
        Some(d) => {
            let d = d.trim().trim_start_matches('.').to_ascii_lowercase();
            d == "youtube.com" || d.ends_with(".youtube.com")
        }
    }
}

/// [`merge_set_cookie`] with the jar rules the client needs: cookies for other domains (a
/// `.google.com` cookie on a redirect hop) are ignored, host-only ones only count when `host_ok`,
/// and a name the pasted cookie holds twice is replaced everywhere (the duplicates go).
pub fn merge(cookie: &str, set_cookies: &[&str], host_ok: bool) -> Option<Merged> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let mut jar: Vec<(String, String)> = cookie
        .split(';')
        .filter_map(|kv| kv.trim().split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
        .filter(|(k, _)| !k.is_empty())
        .collect();
    let mut changed: Vec<String> = Vec::new();
    for sc in set_cookies {
        let mut parts = sc.split(';');
        let Some((name, value)) = parts.next().and_then(|p| p.trim().split_once('=')) else {
            continue;
        };
        let (name, value) = (name.trim(), value.trim().trim_matches('"'));
        if name.is_empty() {
            continue;
        }
        let mut gone = value.is_empty();
        let mut domain = None;
        for attr in parts {
            let (k, v) = attr.trim().split_once('=').unwrap_or((attr.trim(), ""));
            if k.eq_ignore_ascii_case("max-age") {
                gone |= v.trim().parse::<i64>().is_ok_and(|a| a <= 0);
            } else if k.eq_ignore_ascii_case("expires") {
                gone |= http_date(v).is_some_and(|t| t <= now);
            } else if k.eq_ignore_ascii_case("domain") {
                domain = Some(v);
            }
        }
        if !domain_ok(domain, host_ok) {
            continue;
        }
        let before = jar.len();
        let first = jar.iter().position(|(k, _)| k == name);
        let mut did = false;
        if gone {
            if first.is_some() && !KEEP.contains(&name) {
                jar.retain(|(k, _)| k != name);
                did = true;
            }
        } else if let Some(i) = first {
            if jar[i].1 != value {
                jar[i].1 = value.to_string();
                did = true;
            }
            // Duplicates of the name (host-only and domain copies in a paste): keep only one.
            let mut seen = false;
            jar.retain(|(k, _)| k != name || !std::mem::replace(&mut seen, true));
            did |= jar.len() != before;
        } else {
            jar.push((name.to_string(), value.to_string()));
            did = true;
        }
        if did && !changed.iter().any(|c| c == name) {
            changed.push(name.to_string());
        }
    }
    (!changed.is_empty()).then(|| Merged {
        cookie: jar.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; "),
        changed,
    })
}

/// A cookie name as it may appear in a log: the `__Secure-`/`__Host-` prefix goes, so logs never
/// carry the full names secret scans look for. Names only, never values.
pub fn log_name(name: &str) -> &str {
    name.strip_prefix("__Secure-").or_else(|| name.strip_prefix("__Host-")).unwrap_or(name)
}

/// Cookie names for a log line ("3PSIDTS, SIDCC", or "nothing").
pub fn log_names(names: &[String]) -> String {
    if names.is_empty() {
        return "nothing".into();
    }
    names.iter().map(|n| log_name(n)).collect::<Vec<_>>().join(", ")
}

/// Size of a cookie for a log line: bytes and number of cookies (no names, no values).
pub fn size_note(cookie: &str) -> String {
    let n = cookie.split(';').filter(|kv| kv.contains('=')).count();
    format!("{} bytes, {n} cookies", cookie.len())
}

/// Seconds since the epoch of an HTTP date (`Thu, 01 Jan 1970 00:00:01 GMT`, also with dashes).
fn http_date(s: &str) -> Option<i64> {
    let f: Vec<&str> = s.split([' ', '-', ',']).filter(|p| !p.is_empty()).collect();
    // [Wdy, DD, Mon, YYYY, HH:MM:SS, GMT]
    let day: i64 = f.get(1)?.parse().ok()?;
    let mon = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"]
        .iter()
        .position(|m| f.get(2).is_some_and(|x| x.eq_ignore_ascii_case(m)))? as i64
        + 1;
    let mut year: i64 = f.get(3)?.parse().ok()?;
    if year < 100 {
        year += if year < 70 { 2000 } else { 1900 };
    }
    let hms: Vec<i64> = f.get(4)?.split(':').filter_map(|x| x.parse().ok()).collect();
    if hms.len() != 3 {
        return None;
    }
    // Days from civil (Howard Hinnant).
    let y = if mon <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (mon + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hms[0] * 3600 + hms[1] * 60 + hms[2])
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
    fn set_cookie_replaces_by_name_and_adds() {
        let c = "SID=a; SAPISID=s1; __Secure-3PSIDTS=old";
        let m = merge_set_cookie(c, &["__Secure-3PSIDTS=new; Path=/; Secure; HttpOnly", "SIDCC=x; Max-Age=3600"]).unwrap();
        assert_eq!(m, "SID=a; SAPISID=s1; __Secure-3PSIDTS=new; SIDCC=x");
        // Same values again: nothing changed.
        assert_eq!(merge_set_cookie(&m, &["__Secure-3PSIDTS=new; Path=/"]), None);
        assert_eq!(merge_set_cookie(&m, &[]), None);
    }

    #[test]
    fn set_cookie_deletes_expired_but_keeps_sapisid() {
        let c = "SID=a; SAPISID=s1; __Secure-3PAPISID=s1; SIDCC=x; NID=n";
        let m = merge_set_cookie(
            c,
            &[
                "SIDCC=; Max-Age=0",
                "NID=gone; Expires=Thu, 01-Jan-1970 00:00:01 GMT",
                "SAPISID=; Max-Age=0",
                "__Secure-3PAPISID=x; expires=Thu, 01 Jan 1970 00:00:01 GMT",
            ],
        )
        .unwrap();
        assert_eq!(m, "SID=a; SAPISID=s1; __Secure-3PAPISID=s1");
        assert_eq!(sapisid(&m), Some("s1"));
        // A future expiry is a normal update.
        let m2 = merge_set_cookie(&m, &["SID=b; Expires=Fri, 31 Dec 2100 23:59:59 GMT"]).unwrap();
        assert!(m2.starts_with("SID=b;"));
    }

    #[test]
    fn set_cookie_for_other_domains_is_ignored() {
        let c = "SID=a; SAPISID=s1; __Secure-3PSIDTS=old";
        // A google.com cookie of the same name never lands in the youtube.com jar.
        assert_eq!(merge(c, &["__Secure-3PSIDTS=g; Domain=.google.com; Path=/"], true), None);
        // youtube.com and its subdomains are fine, with or without the leading dot.
        let m = merge(c, &["__Secure-3PSIDTS=y; Domain=.youtube.com", "SIDCC=z; Domain=music.youtube.com"], true).unwrap();
        assert_eq!(m.cookie, "SID=a; SAPISID=s1; __Secure-3PSIDTS=y; SIDCC=z");
        assert_eq!(m.changed, ["__Secure-3PSIDTS", "SIDCC"]);
        // Host-only cookies count only from a youtube.com host.
        assert_eq!(merge(c, &["YSC=x; Path=/"], false), None);
        assert!(merge(c, &["YSC=x; Path=/"], true).is_some());
        assert!(domain_ok(Some("YouTube.com"), false));
        assert!(!domain_ok(Some("notyoutube.com"), true));
    }

    #[test]
    fn duplicate_names_are_replaced_everywhere() {
        let c = "PREF=a; SID=s; SAPISID=p; PREF=b; __Secure-3PSIDTS=t1; __Secure-3PSIDTS=t0";
        let m = merge(c, &["__Secure-3PSIDTS=t2; Domain=.youtube.com"], true).unwrap();
        assert_eq!(m.cookie, "PREF=a; SID=s; SAPISID=p; PREF=b; __Secure-3PSIDTS=t2");
        // Same value as the first copy: still a change, the stale duplicate goes.
        let m = merge("X=1; X=2; SAPISID=p", &["X=1"], true).unwrap();
        assert_eq!(m.cookie, "X=1; SAPISID=p");
        // Deleting drops every copy.
        let m = merge("X=1; X=2; SAPISID=p", &["X=; Max-Age=0"], true).unwrap();
        assert_eq!(m.cookie, "SAPISID=p");
    }

    #[test]
    fn log_names_drop_the_secure_prefix() {
        let names = vec!["__Secure-3PSIDTS".to_string(), "SIDCC".into(), "__Host-X".into()];
        assert_eq!(log_names(&names), "3PSIDTS, SIDCC, X");
        assert_eq!(log_names(&[]), "nothing");
        assert_eq!(size_note("A=1; B=22"), "9 bytes, 2 cookies");
    }

    #[test]
    fn http_dates() {
        assert_eq!(http_date("Thu, 01 Jan 1970 00:00:01 GMT"), Some(1));
        assert_eq!(http_date("Tue, 15 Dec 2026 12:00:00 GMT"), Some(1_797_336_000));
        assert_eq!(http_date("garbage"), None);
    }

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
