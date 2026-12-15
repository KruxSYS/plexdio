//! `mockplex [--port N] [--bind ADDR] [--advertise HOST] [--synthetic N] [--no-sonic]
//!           [--manual-approve] [--quiet] [--bad-part ID[:html|empty|garbage]]
//!           [--bad-transcode ID[:html|empty|garbage]] [--sticky-transcode-sessions] [--strict-sessions]
//!           [--ytm-expired] [--ytm-bad-video ID] [--ytm-no-140 ID] [--ytm-dead-client NAME]`
//!
//! The same listener also serves a mock YouTube Music (InnerTube) catalogue: start Plexdio with
//! `--ytm-url http://HOST:PORT` and sign in with the cookie `mockplex::ytm::COOKIE`.
//!
//! The fault flags serve broken audio (status 200, not audio) for one track, to reproduce
//! playback failures; see `mockplex::Faults`.
//!
//! Then start Plexdio with `--plex-tv-url http://HOST:PORT`.
//!
//! `mockplex --releases DIR [--port N] [--bind ADDR]` instead serves a releases folder like
//! plexdio.kruxsys.com does (update manifests and downloads; see `releases.rs`), for
//! `plexdio --update-url http://HOST:PORT`.

use mockplex::{MockConfig, MockServer};

fn main() {
    let mut cfg = MockConfig { port: 32500, verbose: true, ..Default::default() };
    let mut releases: Option<std::path::PathBuf> = None;
    let mut rotate_elsewhere: Option<std::time::Duration> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => cfg.port = args.next().and_then(|v| v.parse().ok()).expect("--port N"),
            "--bind" => cfg.bind = args.next().expect("--bind ADDR"),
            "--advertise" => cfg.advertise_host = args.next().expect("--advertise HOST"),
            "--synthetic" => cfg.synthetic_tracks = args.next().and_then(|v| v.parse().ok()),
            "--no-sonic" => cfg.sonic = false,
            "--manual-approve" => cfg.auto_approve_after = None,
            "--quiet" => cfg.verbose = false,
            "--bad-part" | "--bad-transcode" => {
                let v = args.next().expect("--bad-part ID[:html|empty|garbage]");
                let (id, kind) = v.split_once(':').unwrap_or((&v, "html"));
                let id: u64 = id.parse().expect("track id");
                let kind = mockplex::BadBody::parse(kind).expect("html, empty or garbage");
                if a == "--bad-part" {
                    cfg.faults.bad_parts.insert(id, kind);
                } else {
                    cfg.faults.bad_transcodes.insert(id, kind);
                }
            }
            "--sticky-transcode-sessions" => cfg.faults.sticky_sessions = true,
            "--strict-sessions" => cfg.faults.strict_sessions = true,
            "--ytm-expired" => cfg.ytm.expired = true,
            "--ytm-psidts-ttl" => {
                let s: u64 = args.next().and_then(|v| v.parse().ok()).expect("--ytm-psidts-ttl SECS");
                cfg.ytm.psidts_ttl = Some(std::time::Duration::from_secs(s));
            }
            "--ytm-psidts-grace" => {
                let s: u64 = args.next().and_then(|v| v.parse().ok()).expect("--ytm-psidts-grace SECS");
                cfg.ytm.psidts_grace = Some(std::time::Duration::from_secs(s));
            }
            "--ytm-rotate-redirect" => cfg.ytm.rotate_redirect = true,
            "--ytm-rotate-elsewhere-every" => {
                let s: u64 = args.next().and_then(|v| v.parse().ok()).expect("--ytm-rotate-elsewhere-every SECS");
                rotate_elsewhere = Some(std::time::Duration::from_secs(s));
            }
            "--ytm-bad-video" => {
                cfg.ytm.bad_videos.insert(args.next().expect("--ytm-bad-video ID"));
            }
            "--ytm-no-140" => {
                cfg.ytm.no_140.insert(args.next().expect("--ytm-no-140 ID"));
            }
            "--ytm-dead-client" => {
                cfg.ytm.dead_clients.insert(args.next().expect("--ytm-dead-client NAME"));
            }
            "--releases" => releases = Some(args.next().expect("--releases DIR").into()),
            "-h" | "--help" => {
                println!("mockplex [--port N] [--bind ADDR] [--advertise HOST] [--synthetic N] [--no-sonic] [--manual-approve] [--quiet] [--bad-part ID[:KIND]] [--bad-transcode ID[:KIND]] [--sticky-transcode-sessions] [--strict-sessions] [--ytm-expired] [--ytm-psidts-ttl SECS] [--ytm-psidts-grace SECS] [--ytm-rotate-redirect] [--ytm-rotate-elsewhere-every SECS] [--ytm-bad-video ID] [--ytm-no-140 ID] [--ytm-dead-client NAME] | --releases DIR [--port N] [--bind ADDR]");
                return;
            }
            other => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
    if let Some(dir) = releases {
        let bind = if cfg.bind.is_empty() { "127.0.0.1".to_string() } else { cfg.bind.clone() };
        let url = mockplex::releases::serve(dir.clone(), &bind, cfg.port, cfg.verbose).expect("failed to start the release server");
        println!("mockplex release server for {} on {url}", dir.display());
        loop {
            std::thread::park();
        }
    }
    let server = MockServer::start(cfg).expect("failed to start mock server");
    println!("mockplex listening on {}  (user token: {}, server token: {})", server.url, mockplex::USER_TOKEN, mockplex::SERVER_TOKEN);
    // The cookie is not printed: logs of mock runs must stay free of cookie values.
    println!("mock YouTube Music: --ytm-url {}  (cookie: mockplex::ytm::COOKIE)", server.url);
    if let Some(ttl) = server.with_ytm(|y| y.psidts_ttl) {
        println!("mock YouTube Music session: 3PSIDTS lives {} s unless rotated", ttl.as_secs());
    }
    if let Some(every) = rotate_elsewhere {
        loop {
            std::thread::sleep(every);
            server.ytm_rotate_elsewhere();
            println!("mock YouTube Music: the browser rotated the session elsewhere");
        }
    }
    loop {
        std::thread::park();
    }
}
