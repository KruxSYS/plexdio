//! The YouTube Music worker: one thread that runs InnerTube calls for the UI, in order, and hands
//! the results back through a callback. It exists only while the feature is on; dropping the
//! [`Service`] ends the thread (its request channel closes).

use super::catalog::CatalogDb;
use super::client::{Endpoints, YtClient};
use super::{Page, Result};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;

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
}

impl Response {
    /// The call came back signed out although a cookie was sent.
    pub fn signed_out(&self) -> bool {
        let err = match self {
            Response::Account(r) => r.as_ref().err(),
            Response::Page { result, .. }
            | Response::More { result, .. }
            | Response::Search { result, .. } => result.as_ref().err(),
        };
        err == Some(&super::YtError::SignedOut)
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
                while let Ok(req) = rx.recv() {
                    let resp = match req {
                        Request::Account => Response::Account(worker.account_name()),
                        Request::Page(key) => {
                            let result = worker.browse(&key);
                            if let (Ok(p), Some(db)) = (&result, &db) {
                                db.save_page(&key, p);
                            }
                            Response::Page { key, result }
                        }
                        Request::More { key, token } => {
                            let result = worker.continuation(&token);
                            if let (Ok(p), Some(db)) = (&result, &db) {
                                db.save_songs(p.songs());
                            }
                            Response::More { key, result }
                        }
                        Request::Search(query) => {
                            let result = worker.search(&query, None);
                            Response::Search { query, result }
                        }
                        Request::ClearCache => {
                            if let Some(db) = &db {
                                db.clear();
                                log::info!("youtube page cache cleared");
                            }
                            continue;
                        }
                    };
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
