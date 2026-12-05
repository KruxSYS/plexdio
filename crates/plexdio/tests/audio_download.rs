//! Audio cache downloads against the in-process mock server.

use mockplex::{MockConfig, MockServer, SERVER_TOKEN};
use plexdio::audio::source::{AudioCache, SourceSpec};
use plexdio::plex::{ClientInfo, Http};
use std::io::Read;
use std::path::PathBuf;

fn temp_dir(tag: &str) -> PathBuf {
    let mut p = std::env::temp_dir();
    p.push(format!("plexdio-audio-test-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    p
}

fn http() -> Http {
    Http::new(ClientInfo::new("test-client"))
}

#[test]
fn transcode_stream_downloads_completely() {
    let mock = MockServer::start(MockConfig::default()).unwrap();
    let dir = temp_dir("transcode");
    let cache = AudioCache::new(dir.clone(), 1 << 30, true);
    let url = format!(
        "{}/music/:/transcode/universal/start.mp3?path=%2Flibrary%2Fmetadata%2F10012&X-Plex-Token={SERVER_TOKEN}",
        mock.url
    );
    let mut src = cache
        .open(&http(), &SourceSpec::Http { url, key: "10012_t320.mp3".into() })
        .unwrap();
    let mut all = Vec::new();
    src.read_to_end(&mut all).unwrap();
    assert_eq!(all.len(), mockplex::library::AUDIO[0].bytes.len(), "full body, not a truncated chunk");
    assert_eq!(all, mockplex::library::AUDIO[0].bytes);
    drop(src);

    // A second open must be served from the completed cache file without hitting the network.
    let file = dir.join("10012_t320_mp3.audio");
    assert!(file.exists());
    let mut again = cache
        .open(&http(), &SourceSpec::Http { url: "http://127.0.0.1:1/nope".into(), key: "10012_t320.mp3".into() })
        .unwrap();
    let mut copied = Vec::new();
    again.read_to_end(&mut copied).unwrap();
    assert_eq!(copied, all, "cache hit returns the same bytes");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn m4a_stream_decodes_while_it_is_still_downloading() {
    use plexdio::audio::decode::TrackDecoder;

    let mock = MockServer::start(MockConfig::default()).unwrap();
    let dir = temp_dir("m4a");
    let cache = AudioCache::new(dir.clone(), 1 << 30, true);
    let url = format!("{}/library/parts/10010/1/t03.m4a?X-Plex-Token={SERVER_TOKEN}", mock.url);
    let spec = SourceSpec::Http { url, key: "10010.mp4".into() };

    // Opening an MP4 needs a seek to the end for its index, before the body is complete.
    let first = cache.open(&http(), &spec).unwrap();
    let mut dec = TrackDecoder::open(first, Some("mp4"), 44_100).unwrap();
    let mut frames = 0usize;
    loop {
        let block = dec.next_block(1024).unwrap();
        if block.is_empty() {
            break;
        }
        frames += block.len() / 2;
    }
    let seconds = frames as f64 / 44_100.0;
    assert!((7.5..8.5).contains(&seconds), "decoded {seconds:.2} s of the 8 s fixture");

    // A second reader (a prefetch of the track already playing) must not truncate the cache
    // file or cancel the transfer.
    let again = cache.open(&http(), &spec).unwrap();
    let mut second = TrackDecoder::open(again, Some("mp4"), 44_100).unwrap();
    let block = second.next_block(4096).unwrap();
    assert!(block.len() > 1000, "second reader decodes audio");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Read a source to the end, returning the bytes or the first error.
fn drain(mut src: Box<dyn symphonia::core::io::MediaSource>) -> Result<Vec<u8>, String> {
    let mut all = Vec::new();
    src.read_to_end(&mut all).map(|_| all).map_err(|e| e.to_string())
}

#[test]
fn error_pages_and_empty_bodies_are_never_cached_as_audio() {
    use mockplex::BadBody;
    let mock = MockServer::start(MockConfig::default()).unwrap();
    mock.with_faults(|f| {
        f.bad_parts.insert(30001, BadBody::Html);
        f.bad_transcodes.insert(30002, BadBody::Empty);
    });
    let dir = temp_dir("not-audio");
    let cache = AudioCache::new(dir.clone(), 1 << 30, true);

    let url = format!("{}/library/parts/30001/1/t02.flac?X-Plex-Token={SERVER_TOKEN}", mock.url);
    let err = drain(cache.open(&http(), &SourceSpec::Http { url, key: "30001.flac".into() }).unwrap()).unwrap_err();
    assert!(err.contains("web page instead of audio"), "{err}");
    assert!(!dir.join("30001_flac.done").exists(), "an HTML page is not marked as a finished song");

    let url = format!("{}/music/:/transcode/universal/start.mp3?path=%2Flibrary%2Fmetadata%2F30002&session=s&X-Plex-Token={SERVER_TOKEN}", mock.url);
    let err = drain(cache.open(&http(), &SourceSpec::Http { url, key: "30002_t320.mp3".into() }).unwrap()).unwrap_err();
    assert!(err.contains("empty response"), "{err}");
    assert!(!dir.join("30002_t320_mp3.done").exists(), "an empty transcode is not cached");
    assert!(cache.cached_ids().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refused_request_fails_at_once_instead_of_retrying() {
    // Plex refuses a second session for the track it transcoded last with a 400; retrying the
    // same request cannot help and only keeps the player waiting.
    let mock = MockServer::start(MockConfig::default()).unwrap();
    mock.with_faults(|f| f.strict_sessions = true);
    let dir = temp_dir("refused");
    let cache = AudioCache::new(dir.clone(), 1 << 30, true);
    let start = |session: &str| format!("{}/music/:/transcode/universal/start.mp3?path=%2Flibrary%2Fmetadata%2F30011&session={session}&X-Plex-Token={SERVER_TOKEN}", mock.url);
    drain(cache.open(&http(), &SourceSpec::Http { url: start("first"), key: "30011_t320.mp3".into() }).unwrap()).unwrap();
    cache.invalidate(&SourceSpec::Http { url: String::new(), key: "30011_t320.mp3".into() });
    let began = std::time::Instant::now();
    let err = drain(cache.open(&http(), &SourceSpec::Http { url: start("second"), key: "30011_t320.mp3".into() }).unwrap()).unwrap_err();
    assert!(err.contains("400"), "{err}");
    assert!(began.elapsed() < std::time::Duration::from_secs(3), "took {:?}", began.elapsed());
    let tries = mock.with_faults(|f| f.transcode_starts.iter().filter(|(_, s)| s == "second").count());
    assert_eq!(tries, 1, "no retries for a 4xx");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn invalidate_drops_cached_streams_but_never_local_files() {
    let dir = temp_dir("invalidate");
    std::fs::create_dir_all(&dir).unwrap();
    let cache = AudioCache::new(dir.join("cache"), 1 << 30, true);
    std::fs::create_dir_all(cache.dir()).unwrap();
    std::fs::write(cache.dir().join("30021_mp3.audio"), b"x").unwrap();
    std::fs::write(cache.dir().join("30021_mp3.done"), b"").unwrap();
    cache.scan();
    assert!(cache.cached_ids().contains(&30021));
    cache.invalidate(&SourceSpec::Http { url: "http://unused".into(), key: "30021.mp3".into() });
    assert!(!cache.dir().join("30021_mp3.audio").exists() && !cache.dir().join("30021_mp3.done").exists());
    assert!(!cache.cached_ids().contains(&30021));

    let offline = dir.join("30022.mp3");
    std::fs::write(&offline, b"user data").unwrap();
    cache.invalidate(&SourceSpec::Local(offline.clone()));
    assert!(offline.exists(), "a downloaded-for-offline file is never deleted");
    let _ = std::fs::remove_dir_all(&dir);
}
