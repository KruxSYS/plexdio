//! The YouTube Music worker: one thread that runs InnerTube calls for the UI, in order, and hands
//! the results back through a callback. It exists only while the feature is on; dropping the
//! [`Service`] ends the thread (its request channel closes).

use super::catalog::CatalogDb;
use super::client::{Endpoints, YtClient};
use super::{Page, Result, YtError};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the session is refreshed while the app runs (Google's PSIDTS lasts a few hours).
pub const REFRESH_EVERY: Duration = Duration::from_secs(45 * 60);
/// Rotated cookies are saved at most this often (a refresh saves at once).
pub const SAVE_EVERY: Duration = Duration::from_secs(60);

/// A cookie on its way to the secure store; `Debug` never shows it.
#[derive(Clone, PartialEq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(***)")
    }
}

/// What the UI asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// Check the sign-in and get the account name.
    Account,
    /// A page by browse id (`FEmusic_home`, `MPREb_…`, `UC…`, `VL…`, library lists).
    Page(String),
    /// The next part of a long page.
    More {
        key: String,
        token: String,
    },
    Search(String),
    /// Empty the page/song cache ("Clear" in Settings → Storage). No response.
    ClearCache,
}

/// What comes back.
#[derive(Debug, Clone, PartialEq)]
pub enum Response {
    Account(Result<String>),
    Page { key: String, result: Result<Page> },
    More { key: String, result: Result<Page> },
    Search { query: String, result: Result<Page> },
    /// The cookie changed (Google rotated it): save it.
    Cookie(Secret),
}

impl Response {
    /// The call came back signed out although a cookie was sent.
    pub fn signed_out(&self) -> bool {
        let err = match self {
            Response::Account(r) => r.as_ref().err(),
            Response::Page { result, .. }
            | Response::More { result, .. }
            | Response::Search { result, .. } => result.as_ref().err(),
            Response::Cookie(_) => None,
        };
        err == Some(&super::YtError::SignedOut)
    }
}

/// Run one request; `None` for those without an answer.
fn handle(worker: &YtClient, db: Option<&CatalogDb>, req: Request) -> Option<Response> {
    Some(match req {
        // Checking the sign-in also refreshes the session (at start-up).
        Request::Account => Response::Account(checked_refresh(worker)),
        Request::Page(key) => {
            let result = worker.browse(&key);
            if let (Ok(p), Some(db)) = (&result, db) {
                db.save_page(&key, p);
            }
            Response::Page { key, result }
        }
        Request::More { key, token } => {
            let result = worker.continuation(&token);
            if let (Ok(p), Some(db)) = (&result, db) {
                db.save_songs(p.songs());
            }
            Response::More { key, result }
        }
        Request::Search(query) => {
            let result = worker.search(&query, None);
            Response::Search { query, result }
        }
        Request::ClearCache => {
            if let Some(db) = db {
                db.clear();
                log::info!("youtube page cache cleared");
            }
            return None;
        }
    })
}

/// Refresh the session and check it signs in; a signed-out answer is checked a second time
/// before it counts. Only [`YtError::SignedOut`] after both means the sign-in is gone; network
/// errors and 5xx never do.
pub fn checked_refresh(worker: &YtClient) -> Result<String> {
    match worker.refresh() {
        Err(YtError::SignedOut) => {
            log::info!("youtube: the session looked signed out; checking again");
            std::thread::sleep(RECHECK_PAUSE);
            worker.refresh()
        }
        r => r,
    }
}

#[cfg(not(test))]
const RECHECK_PAUSE: Duration = Duration::from_secs(2);
#[cfg(test)]
const RECHECK_PAUSE: Duration = Duration::from_millis(10);

/// A signed-out answer whose re-check could not reach YouTube: report that error instead.
fn demote(resp: Response, e: YtError) -> Response {
    match resp {
        Response::Account(_) => Response::Account(Err(e)),
        Response::Page { key, .. } => Response::Page { key, result: Err(e) },
        Response::More { key, .. } => Response::More { key, result: Err(e) },
        Response::Search { query, .. } => Response::Search { query, result: Err(e) },
        c @ Response::Cookie(_) => c,
    }
}

pub struct Service {
    pub client: Arc<YtClient>,
    tx: Sender<Request>,
}

impl Service {
    /// Start the worker. `db` caches fetched pages and songs (`None` in tests that don't care).
    pub fn start(
        endpoints: Endpoints,
        cookie: Option<String>,
        db: Option<std::path::PathBuf>,
        deliver: impl Fn(Response) + Send + 'static,
    ) -> Self {
        let client = Arc::new(YtClient::new(endpoints, cookie));
        let (tx, rx) = channel::<Request>();
        let worker = client.clone();
        let spawned = std::thread::Builder::new()
            .name("ytm".into())
            .spawn(move || {
                let db = db.and_then(|p| {
                    CatalogDb::open(&p)
                        .map_err(|e| log::warn!("youtube cache db: {e}"))
                        .ok()
                });
                let mut saved_gen = worker.generation();
                let mut saved_at = Instant::now();
                let mut next_refresh = Instant::now() + REFRESH_EVERY;
                let save = |saved_gen: &mut u64, saved_at: &mut Instant, now: bool| {
                    let g = worker.generation();
                    if g != *saved_gen && (now || saved_at.elapsed() >= SAVE_EVERY) {
                        if let Some(c) = worker.cookie() {
                            deliver(Response::Cookie(Secret(c)));
                        }
                        *saved_gen = g;
                        *saved_at = Instant::now();
                    }
                };
                loop {
                    let wait = next_refresh.saturating_duration_since(Instant::now());
                    let req = match rx.recv_timeout(wait) {
                        Ok(r) => r,
                        Err(RecvTimeoutError::Timeout) => {
                            next_refresh = Instant::now() + REFRESH_EVERY;
                            if worker.signed_in() {
                                let res = checked_refresh(&worker);
                                save(&mut saved_gen, &mut saved_at, true);
                                // Only news goes to the UI: a name, or a sign-in that is really gone.
                                if matches!(res, Ok(_) | Err(YtError::SignedOut)) {
                                    deliver(Response::Account(res));
                                }
                            }
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    };
                    if req == Request::Account {
                        next_refresh = Instant::now() + REFRESH_EVERY;
                    }
                    let Some(resp) = handle(&worker, db.as_ref(), req.clone()) else {
                        continue;
                    };
                    let resp = if resp.signed_out() && req != Request::Account {
                        // One signed-out answer is not an expiry: refresh, re-check, retry once.
                        match checked_refresh(&worker) {
                            Ok(_) => handle(&worker, db.as_ref(), req).unwrap_or(resp),
                            Err(YtError::SignedOut) => resp,
                            Err(e) => demote(resp, e),
                        }
                    } else {
                        resp
                    };
                    save(&mut saved_gen, &mut saved_at, matches!(resp, Response::Account(_)));
                    if let Some(e) = match &resp {
                        Response::Account(Err(e)) => Some(e),
                        Response::Page { result: Err(e), .. }
                        | Response::More { result: Err(e), .. }
                        | Response::Search { result: Err(e), .. } => Some(e),
                        _ => None,
                    } {
                        log::info!("youtube: {e}");
                    }
                    deliver(resp);
                }
                save(&mut saved_gen, &mut saved_at, true);
                if let Some(db) = db {
                    db.trim();
                }
                log::debug!("youtube worker stopped");
            });
        if let Err(e) = spawned {
            log::warn!("cannot start the YouTube Music worker: {e}");
        }
        Self { client, tx }
    }

    pub fn request(&self, r: Request) {
        let _ = self.tx.send(r);
    }

    /// The resolver the audio cache uses for YouTube songs.
    pub fn resolver(&self) -> Arc<dyn crate::audio::source::StreamResolver> {
        Arc::new(super::stream::Resolver(self.client.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mockplex::{ytm, MockConfig, MockServer};
    use std::sync::mpsc::Receiver;

    fn start(url: &str) -> (Service, Receiver<Response>) {
        let (tx, rx) = channel();
        let s = Service::start(Endpoints::single(url), Some(ytm::COOKIE.into()), None, move |r| {
            let _ = tx.send(r);
        });
        (s, rx)
    }

    /// Ask for Home; every response up to its answer, then the rest after the worker stops.
    fn home(s: Service, rx: &Receiver<Response>) -> Vec<Response> {
        s.request(Request::Page("FEmusic_home".into()));
        let mut out = Vec::new();
        loop {
            let r = rx.recv_timeout(Duration::from_secs(20)).expect("no answer");
            let done = matches!(r, Response::Page { .. });
            out.push(r);
            if done {
                break;
            }
        }
        drop(s);
        while let Ok(r) = rx.recv_timeout(Duration::from_secs(2)) {
            out.push(r);
        }
        out
    }

    #[test]
    fn one_signed_out_answer_is_not_an_expiry() {
        let mock = MockServer::start(MockConfig::default()).unwrap();
        mock.with_ytm(|f| f.signed_out_once = 1);
        let (s, rx) = start(&mock.url);
        let out = home(s, &rx);
        assert!(out.iter().all(|r| !r.signed_out()), "{out:?}");
        assert!(matches!(&out[0], Response::Page { result: Ok(_), .. }));
        // The rotated session reaches the store, and SAPISID stays.
        let saved = out.iter().find_map(|r| match r {
            Response::Cookie(c) => Some(c.0.clone()),
            _ => None,
        });
        let saved = saved.expect("rotated cookie not saved");
        assert!(saved.contains(&format!("__Secure-3PSIDTS={}", ytm::ROTATED_PREFIX)));
        assert!(saved.contains("SAPISID=mock-sapisid"));
        assert!(!format!("{out:?}").contains(ytm::ROTATED_PREFIX), "Debug shows the cookie");
    }

    #[test]
    fn outages_and_network_errors_are_not_an_expiry() {
        let mock = MockServer::start(MockConfig::default()).unwrap();
        mock.with_ytm(|f| f.server_error = true);
        let (s, rx) = start(&mock.url);
        let out = home(s, &rx);
        assert!(matches!(&out[0], Response::Page { result: Err(YtError::Http(503)), .. }), "{out:?}");
        assert!(out.iter().all(|r| !r.signed_out()));
        // Nothing listens on port 9 (discard): a network error.
        let (s, rx) = start("http://127.0.0.1:9");
        let out = home(s, &rx);
        assert!(matches!(&out[0], Response::Page { result: Err(YtError::Network(_)), .. }), "{out:?}");
        assert!(out.iter().all(|r| !r.signed_out()));
    }

    #[test]
    fn a_session_that_stays_signed_out_expires() {
        let mock = MockServer::start(MockConfig::default()).unwrap();
        mock.with_ytm(|f| f.expired = true);
        let (s, rx) = start(&mock.url);
        let out = home(s, &rx);
        assert!(out[0].signed_out(), "{out:?}");
    }
}
