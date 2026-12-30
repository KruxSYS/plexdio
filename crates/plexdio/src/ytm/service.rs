//! The YouTube Music worker: one thread that runs InnerTube calls for the UI, in order, and hands
//! the results back through a callback. It exists only while the feature is on; dropping the
//! [`Service`] ends the thread (its request channel closes). Every call is anonymous.

use super::catalog::CatalogDb;
use super::client::{Endpoints, YtClient};
use super::{Page, Result};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;

/// What the UI asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// A page by browse id (`FEmusic_home`, `MPREb_…`, `UC…`, `VL…`).
    Page(String),
    /// The next part of a long page.
    More {
        key: String,
        token: String,
    },
    Search(String),
    /// A song's radio and related shelves, by video id (answered as a `Page` with
    /// [`radio_key`]).
    Radio(String),
    /// Empty the page/song cache ("Clear" in Settings → Storage). No response.
    ClearCache,
}

/// What comes back.
#[derive(Debug, Clone, PartialEq)]
pub enum Response {
    Page { key: String, result: Result<Page> },
    /// `token` is the one the page was asked with.
    More { key: String, token: String, result: Result<Page> },
    Search { query: String, result: Result<Page> },
}

/// The page key of a song's radio.
pub fn radio_key(video_id: &str) -> String {
    format!("radio:{video_id}")
}

/// Run one request; `None` for those without an answer.
fn handle(client: &YtClient, db: Option<&CatalogDb>, req: Request) -> Option<Response> {
    let resp = match req {
        Request::Page(key) => {
            let result = client.browse(&key);
            if let (Ok(p), Some(db)) = (&result, db) {
                db.save_page(&key, p);
            }
            Response::Page { key, result }
        }
        Request::More { key, token } => {
            let result = client.continuation(&token);
            if let (Ok(p), Some(db)) = (&result, db) {
                db.save_songs(p.songs());
            }
            Response::More { key, token, result }
        }
        Request::Radio(vid) => {
            let result = client.radio(&vid);
            if let (Ok(p), Some(db)) = (&result, db) {
                db.save_songs(p.songs());
            }
            Response::Page { key: radio_key(&vid), result }
        }
        Request::Search(query) => {
            let result = client.search(&query, None);
            Response::Search { query, result }
        }
        Request::ClearCache => {
            if let Some(db) = db {
                db.clear();
                log::info!("youtube page cache cleared");
            }
            return None;
        }
    };
    if let Response::Page { result: Err(e), .. }
    | Response::More { result: Err(e), .. }
    | Response::Search { result: Err(e), .. } = &resp
    {
        log::info!("youtube: {e}");
    }
    Some(resp)
}

pub struct Service {
    pub client: Arc<YtClient>,
    tx: Option<Sender<Request>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Service {
    /// Start the worker. `db` caches fetched pages and songs (`None` in tests that don't care).
    pub fn start(
        endpoints: Endpoints,
        db: Option<std::path::PathBuf>,
        deliver: impl Fn(Response) + Send + 'static,
    ) -> Self {
        let client = Arc::new(YtClient::new(endpoints));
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
                while let Ok(req) = rx.recv() {
                    if let Some(resp) = handle(&worker, db.as_ref(), req) {
                        deliver(resp);
                    }
                }
                if let Some(db) = db {
                    db.trim();
                }
                log::debug!("youtube worker stopped");
            });
        let thread = match spawned {
            Ok(t) => Some(t),
            Err(e) => {
                log::warn!("cannot start the YouTube Music worker: {e}");
                None
            }
        };
        Self { client, tx: Some(tx), thread }
    }

    pub fn request(&self, r: Request) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(r);
        }
    }

    /// Stop the worker and wait for it.
    pub fn shutdown(mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    /// The resolver the audio cache uses for YouTube songs.
    pub fn resolver(&self) -> Arc<dyn crate::audio::source::StreamResolver> {
        Arc::new(super::stream::Resolver(self.client.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ytm::YtError;
    use mockplex::{MockConfig, MockServer};
    use std::time::Duration;

    fn ask(url: &str, req: Request) -> Response {
        let (tx, rx) = channel();
        let s = Service::start(Endpoints::single(url), None, move |r| {
            let _ = tx.send(r);
        });
        s.request(req);
        let r = rx.recv_timeout(Duration::from_secs(20)).expect("no answer");
        s.shutdown();
        r
    }

    #[test]
    fn home_and_search_work_without_an_account() {
        let mock = MockServer::start(MockConfig::default()).unwrap();
        let r = ask(&mock.url, Request::Page("FEmusic_home".into()));
        assert!(matches!(&r, Response::Page { result: Ok(p), .. } if p.songs().count() > 0), "{r:?}");
        let r = ask(&mock.url, Request::Search("neon".into()));
        assert!(matches!(&r, Response::Search { result: Ok(p), .. } if p.songs().count() > 0), "{r:?}");
        // No call carries a cookie or an Authorization header.
        assert!(mock.with_ytm(|y| y.calls.iter().all(|c| !c.contains("signed"))));
    }

    #[test]
    fn outages_and_network_errors_are_reported() {
        let mock = MockServer::start(MockConfig::default()).unwrap();
        mock.with_ytm(|f| f.server_error = true);
        let r = ask(&mock.url, Request::Page("FEmusic_home".into()));
        assert!(matches!(r, Response::Page { result: Err(YtError::Http(503)), .. }), "{r:?}");
        // Nothing listens on port 9 (discard): a network error.
        let r = ask("http://127.0.0.1:9", Request::Page("FEmusic_home".into()));
        assert!(matches!(r, Response::Page { result: Err(YtError::Network(_)), .. }), "{r:?}");
    }
}
