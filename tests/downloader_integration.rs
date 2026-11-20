//! End-to-end verification of the download engine against a **real local HTTP
//! server** (no mocks): resume via `Range`, `206`/`416` handling, servers that
//! ignore `Range`, truncated streams, HTTP errors, and cancellation.
//!
//! This is the behaviour that caused the original app's "partial (0/…)" restart
//! loop, so it is verified against an actual socket rather than a stub.

use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tordownloader_pro::downloader::{
    CancelFlag, CdnAllowlist, DownloadOutcome, DownloadRequest, Downloader,
};

/// How the fixture server answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Honours `Range` with `206`; `416` beyond EOF.
    Range,
    /// Always `200` with the full body (ignores `Range`).
    IgnoreRange,
    /// Declares more bytes than it sends, then closes (truncated stream).
    Truncated,
    /// Always `404`.
    NotFound,
    /// Sends the body slowly so cancellation can be observed.
    Slow,
    /// Answers `200` with an empty body (expired link / CDN error page).
    Empty,
}

struct Fixture {
    addr: SocketAddr,
    body_len: usize,
    range_requests: Arc<AtomicUsize>,
    _handle: std::thread::JoinHandle<()>,
}

fn body() -> Vec<u8> {
    (0..2048u32).map(|i| (i % 251) as u8).collect()
}

fn start_fixture(mode: Mode) -> Fixture {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture server");
    let addr = listener.local_addr().expect("addr");
    let payload = body();
    let body_len = payload.len();
    let range_requests = Arc::new(AtomicUsize::new(0));
    let counter = range_requests.clone();

    let handle = std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let payload = payload.clone();
            let counter = counter.clone();
            std::thread::spawn(move || {
                let _ = serve(stream, &payload, mode, &counter);
            });
        }
    });

    Fixture {
        addr,
        body_len,
        range_requests,
        _handle: handle,
    }
}

fn serve(
    mut stream: TcpStream,
    payload: &[u8],
    mode: Mode,
    range_requests: &AtomicUsize,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line)?;
    let mut range_start: Option<usize> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("range: bytes=")
            && let Some(start) = rest.split('-').next()
        {
            range_start = start.trim().parse::<usize>().ok();
        }
    }

    if mode == Mode::Empty {
        let response = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        stream.write_all(response.as_bytes())?;
        stream.flush()?;
        return Ok(());
    }

    if mode == Mode::Empty {
        return Ok(());
    }

    match mode {
        Mode::Empty => {}
        Mode::NotFound => {
            stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
            return Ok(());
        }
        Mode::Truncated => {
            // Declares 512 more bytes than it will send.
            let declared = payload.len() + 512;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
            )?;
            stream.write_all(payload)?;
            stream.flush()?;
            return Ok(());
        }
        Mode::IgnoreRange => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            )?;
            stream.write_all(payload)?;
            stream.flush()?;
            return Ok(());
        }
        Mode::Slow => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            )?;
            for chunk in payload.chunks(64) {
                stream.write_all(chunk)?;
                stream.flush()?;
                std::thread::sleep(Duration::from_millis(25));
            }
            return Ok(());
        }
        Mode::Range => {}
    }

    // Range mode.
    match range_start {
        Some(start) if start >= payload.len() => {
            write!(
                stream,
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                payload.len()
            )?;
        }
        Some(start) => {
            range_requests.fetch_add(1, Ordering::SeqCst);
            let slice = &payload[start..];
            write!(
                stream,
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nConnection: close\r\n\r\n",
                slice.len(),
                start,
                payload.len() - 1,
                payload.len()
            )?;
            stream.write_all(slice)?;
        }
        None => {
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            )?;
            stream.write_all(payload)?;
        }
    }
    stream.flush()?;
    Ok(())
}

fn downloader_for(_fixture: &Fixture) -> Downloader {
    Downloader::with_allowlist(
        tordownloader_pro::http::build_client_no_proxy().expect("client"),
        // Host names are matched without the port.
        CdnAllowlist::with_host("127.0.0.1", false),
    )
}

fn url(fixture: &Fixture) -> String {
    format!("http://127.0.0.1:{}/file.mkv", fixture.addr.port())
}

fn partial_of(dest: &Path) -> PathBuf {
    let mut os = dest.to_path_buf().into_os_string();
    os.push(".part");
    PathBuf::from(os)
}

#[tokio::test]
async fn an_empty_body_is_a_failure_not_a_zero_byte_file() {
    let fixture = start_fixture(Mode::Empty);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("ubuntu.iso");
    let downloader = downloader_for(&fixture);

    // Unknown expected size (0) is what the debrid API reports for some files.
    let request = DownloadRequest::new(url(&fixture), &dest, 0);
    let outcome = downloader
        .download(&request, &CancelFlag::new(), |_| {})
        .await
        .expect("download");

    match outcome {
        DownloadOutcome::Failed { error, .. } => {
            assert!(error.contains("ningún byte"), "unexpected message: {error}");
        }
        other => panic!("empty body must fail, got {other:?}"),
    }
    assert!(!dest.exists(), "no 0-byte final file may be left behind");
}

#[tokio::test]
async fn creates_missing_destination_folders_before_writing() {
    // The Jellyfin layout puts files in `Title (Year)/Season NN/`, which does not
    // exist yet on a fresh library. Opening `<dest>.part` in that missing folder
    // used to fail with "os error 3", leaving the transfer queued with an error.
    let fixture = start_fixture(Mode::Range);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir
        .path()
        .join("Show Title (2024)")
        .join("Season 01")
        .join("episode.mkv");
    assert!(
        !dest.parent().unwrap().exists(),
        "precondition: folder missing"
    );

    let downloader = downloader_for(&fixture);
    let request = DownloadRequest::new(url(&fixture), &dest, fixture.body_len as u64);
    let outcome = downloader
        .download(&request, &CancelFlag::new(), |_| {})
        .await
        .expect("download");

    assert_eq!(
        outcome,
        DownloadOutcome::Completed {
            bytes: fixture.body_len as u64
        }
    );
    assert_eq!(std::fs::read(&dest).unwrap(), body());
}

#[tokio::test]
async fn fresh_download_writes_verified_file_and_cleans_partial() {
    let fixture = start_fixture(Mode::Range);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("movie.mkv");
    let downloader = downloader_for(&fixture);

    let request = DownloadRequest::new(url(&fixture), &dest, fixture.body_len as u64);
    let outcome = downloader
        .download(&request, &CancelFlag::new(), |_| {})
        .await
        .expect("download");

    assert_eq!(
        outcome,
        DownloadOutcome::Completed {
            bytes: fixture.body_len as u64
        }
    );
    assert_eq!(std::fs::read(&dest).unwrap(), body());
    assert!(
        !partial_of(&dest).exists(),
        "the .part file must be renamed away"
    );
}

#[tokio::test]
async fn resumes_from_partial_with_range_and_keeps_prefix() {
    let fixture = start_fixture(Mode::Range);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("movie.mkv");
    let partial = partial_of(&dest);
    let keep = 900usize;
    std::fs::write(&partial, &body()[..keep]).unwrap();

    let downloader = downloader_for(&fixture);
    let request = DownloadRequest::new(url(&fixture), &dest, fixture.body_len as u64);
    let outcome = downloader
        .download(&request, &CancelFlag::new(), |_| {})
        .await
        .expect("download");

    assert_eq!(
        outcome,
        DownloadOutcome::Completed {
            bytes: fixture.body_len as u64
        }
    );
    assert_eq!(
        fixture.range_requests.load(Ordering::SeqCst),
        1,
        "the server must have received exactly one ranged request"
    );
    assert_eq!(
        std::fs::read(&dest).unwrap(),
        body(),
        "resumed bytes must be the exact original"
    );
}

#[tokio::test]
async fn server_ignoring_range_reports_range_ignored_and_keeps_partial() {
    let fixture = start_fixture(Mode::IgnoreRange);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("movie.mkv");
    let partial = partial_of(&dest);
    let keep = 700usize;
    std::fs::write(&partial, &body()[..keep]).unwrap();

    let downloader = downloader_for(&fixture);
    let request = DownloadRequest::new(url(&fixture), &dest, fixture.body_len as u64);
    let outcome = downloader
        .download(&request, &CancelFlag::new(), |_| {})
        .await
        .expect("download");

    assert_eq!(
        outcome,
        DownloadOutcome::RangeIgnored {
            bytes_on_disk: keep as u64
        }
    );
    assert_eq!(
        std::fs::metadata(&partial).unwrap().len(),
        keep as u64,
        "an ignored Range must never truncate the partial file"
    );
    assert!(!dest.exists());
}

#[tokio::test]
async fn http_416_on_resume_treats_partial_as_complete() {
    let fixture = start_fixture(Mode::Range);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("movie.mkv");
    let partial = partial_of(&dest);
    // Partial already holds the whole file: the Range request starts at EOF → 416.
    std::fs::write(&partial, body()).unwrap();

    let downloader = downloader_for(&fixture);
    let request = DownloadRequest::new(url(&fixture), &dest, fixture.body_len as u64);
    let outcome = downloader
        .download(&request, &CancelFlag::new(), |_| {})
        .await
        .expect("download");

    assert_eq!(
        outcome,
        DownloadOutcome::Completed {
            bytes: fixture.body_len as u64
        }
    );
    assert_eq!(std::fs::read(&dest).unwrap(), body());
}

#[tokio::test]
async fn already_complete_destination_is_not_downloaded_again() {
    let fixture = start_fixture(Mode::Range);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("movie.mkv");
    std::fs::write(&dest, body()).unwrap();

    let downloader = downloader_for(&fixture);
    let request = DownloadRequest::new(url(&fixture), &dest, fixture.body_len as u64);
    let outcome = downloader
        .download(&request, &CancelFlag::new(), |_| {})
        .await
        .expect("download");

    assert_eq!(
        outcome,
        DownloadOutcome::Completed {
            bytes: fixture.body_len as u64
        }
    );
    assert_eq!(
        fixture.range_requests.load(Ordering::SeqCst),
        0,
        "no request should be made for an already complete file"
    );
}

#[tokio::test]
async fn truncated_stream_fails_and_keeps_partial_for_resume() {
    let fixture = start_fixture(Mode::Truncated);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("movie.mkv");

    let downloader = downloader_for(&fixture);
    // The CDN promises `declared` bytes (body + 512) but the stream dies early,
    // which is exactly the failure mode that used to look like a "partial" file.
    let declared = (fixture.body_len + 512) as u64;
    let request = DownloadRequest::new(url(&fixture), &dest, declared);
    let outcome = downloader
        .download(&request, &CancelFlag::new(), |_| {})
        .await
        .expect("download");

    match outcome {
        DownloadOutcome::Failed {
            error,
            bytes_on_disk,
        } => {
            assert!(error.contains("truncada"), "unexpected message: {error}");
            assert_eq!(bytes_on_disk, fixture.body_len as u64);
        }
        other => panic!("a truncated stream must fail, got {other:?}"),
    }
    assert!(!dest.exists(), "no final file may be produced");
    assert!(
        partial_of(&dest).exists(),
        "the partial must be kept so a retry can resume"
    );
}

#[tokio::test]
async fn http_error_is_reported_with_status() {
    let fixture = start_fixture(Mode::NotFound);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("movie.mkv");

    let downloader = downloader_for(&fixture);
    let request = DownloadRequest::new(url(&fixture), &dest, 100);
    let outcome = downloader
        .download(&request, &CancelFlag::new(), |_| {})
        .await
        .expect("download");

    match outcome {
        DownloadOutcome::Failed { error, .. } => {
            assert!(
                error.contains("404"),
                "message must name the status: {error}"
            );
        }
        other => panic!("404 must fail, got {other:?}"),
    }
}

#[tokio::test]
async fn cancellation_keeps_partial_bytes() {
    let fixture = start_fixture(Mode::Slow);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("movie.mkv");

    let downloader = downloader_for(&fixture);
    let cancel = CancelFlag::new();
    let request = DownloadRequest::new(url(&fixture), &dest, fixture.body_len as u64);

    let cancel_task = {
        let flag = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            flag.cancel();
        })
    };

    let outcome = downloader
        .download(&request, &cancel, |_| {})
        .await
        .expect("download");
    let _ = cancel_task.await;

    match outcome {
        DownloadOutcome::Cancelled { bytes_on_disk } => {
            assert!(
                bytes_on_disk > 0,
                "some bytes should have arrived before cancelling"
            );
        }
        other => panic!("expected cancellation, got {other:?}"),
    }
    assert!(!dest.exists());
    assert!(
        partial_of(&dest).exists(),
        "partial kept for a later resume"
    );
}

#[tokio::test]
async fn progress_is_reported_monotonically() {
    let fixture = start_fixture(Mode::Slow);
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("movie.mkv");
    let seen = Arc::new(Mutex::new(Vec::<u64>::new()));

    let downloader = downloader_for(&fixture);
    let request = DownloadRequest::new(url(&fixture), &dest, fixture.body_len as u64);
    let collected = seen.clone();
    // The 1s throttle means a 2 KiB slow body reports the final snapshot.
    let outcome = downloader
        .download(&request, &CancelFlag::new(), move |progress| {
            collected.lock().unwrap().push(progress.bytes_done);
        })
        .await
        .expect("download");

    assert!(matches!(outcome, DownloadOutcome::Completed { .. }));
    let bytes = seen.lock().unwrap();
    assert!(
        !bytes.is_empty(),
        "at least one progress snapshot must be reported"
    );
    let mut previous = 0;
    for value in bytes.iter() {
        assert!(*value >= previous, "progress must never go backwards");
        previous = *value;
    }
    assert_eq!(*bytes.last().unwrap(), fixture.body_len as u64);
}
