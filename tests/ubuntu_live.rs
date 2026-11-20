//! Live smoke test with a real, well-known release: Ubuntu.
//!
//! Proves the whole chain the UI uses: title search -> sources (Comet, Torrentio
//! and the 23 native trackers) -> magnet -> debrid -> CDN download to disk.
//!
//! Ignored by default. Run with:
//! `cargo test --test ubuntu_live -- --ignored --nocapture`

use std::sync::Arc;
use std::time::Duration;

use tordownloader_pro::app::{AddRequest, AddTarget, AppService};
use tordownloader_pro::db::{Db, DbHandle, TransferStatus};
use tordownloader_pro::debrid::BaseUrls;
use tordownloader_pro::paths;
use tordownloader_pro::secrets::{KeyringStore, SecretStore};

fn service() -> Arc<AppService> {
    let db = Db::open(&paths::database_path()).expect("open the real database");
    let mut settings = db.load_settings().expect("settings");
    // An Ubuntu ISO is not a video: the user-facing toggle must be ON for it.
    settings.allow_any_file = true;
    db.save_settings(&settings).expect("save settings");
    let store: Arc<dyn SecretStore> = Arc::new(KeyringStore::new());
    AppService::start(DbHandle::new(db), settings, store, BaseUrls::default()).expect("service")
}

#[tokio::test]
#[ignore]
async fn ubuntu_search_returns_magnets() {
    let service = service();
    let results = service
        .search_sources("Ubuntu 24.04", None, None, None)
        .await
        .expect("search");

    let mut by_source: std::collections::BTreeMap<String, usize> = Default::default();
    for hit in &results {
        *by_source.entry(hit.indexer.clone()).or_default() += 1;
    }
    println!("{} results", results.len());
    println!("by source: {by_source:?}");
    for hit in results.iter().take(12) {
        println!(
            "  [{}] {} | {:?} MB | seeds={:?} | magnet={}",
            hit.indexer,
            hit.title,
            hit.size_bytes.map(|bytes| bytes / 1_048_576),
            hit.seeders,
            hit.magnet.is_some()
        );
    }
    assert!(!results.is_empty(), "no results for Ubuntu");
    assert!(
        results.iter().any(|hit| hit.magnet.is_some()),
        "no result carried a magnet, so nothing could be added"
    );
}

#[tokio::test]
#[ignore]
async fn ubuntu_download_completes() {
    let service = service();
    let results = service
        .search_sources("Ubuntu 24.04", None, None, None)
        .await
        .expect("search");

    // A real Ubuntu ISO, smallest first so the smoke test is time-bounded.
    let mut isos: Vec<_> = results
        .iter()
        .filter(|hit| hit.magnet.is_some())
        .filter(|hit| {
            let title = hit.title.to_ascii_lowercase();
            title.contains("ubuntu") && title.contains(".iso")
        })
        .collect();
    isos.sort_by_key(|hit| hit.size_bytes.unwrap_or(u64::MAX));
    println!("Ubuntu ISO candidates: {}", isos.len());
    for hit in isos.iter().take(8) {
        println!(
            "  [{}] {} ({:?} MB)",
            hit.indexer,
            hit.title,
            hit.size_bytes.map(|bytes| bytes / 1_048_576)
        );
    }
    let candidate = *isos.first().expect("an Ubuntu ISO magnet");
    println!(
        "chosen: [{}] {} ({:?} MB)",
        candidate.indexer,
        candidate.title,
        candidate.size_bytes.map(|bytes| bytes / 1_048_576)
    );

    let outcome = service
        .add(AddRequest {
            target: AddTarget::Magnet(candidate.magnet.clone().expect("magnet")),
            kind: "movie".to_string(),
            season: None,
            episode: None,
        })
        .await
        .expect("add");
    println!("added transfer #{} ({})", outcome.transfer_id, outcome.name);

    let target = outcome.transfer_id;
    // A previous run of this test may have left the row at Done with a 0-byte
    // file (the bug this test discovered); clear it and force a fresh attempt.
    let existing = service.transfers().await.unwrap_or_default();
    if let Some(row) = existing.iter().find(|row| row.id == target)
        && row.status == TransferStatus::Done
        && let (Some(root), Some(folder), Some(file)) = (
            row.dest_root.as_deref(),
            row.dest_folder.as_deref(),
            row.file_name.as_deref(),
        )
    {
        let stale = std::path::Path::new(root).join(folder).join(file);
        let _ = std::fs::remove_file(&stale);
        println!("removed stale target {}", stale.display());
    }
    service.retry(target).await.expect("retry");
    let mut last_printed = u64::MAX;
    for step in 1..=240 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let _ = service.refresh().await;
        let rows = service.transfers().await.expect("transfers");
        let row = rows.iter().find(|row| row.id == target).expect("row");
        if row.bytes_done != last_printed {
            last_printed = row.bytes_done;
            println!(
                "t+{:>3}s {:?} {}/{} bytes folder={:?} err={:?}",
                step * 2,
                row.status,
                row.bytes_done,
                row.bytes_total,
                row.dest_folder,
                row.error
            );
        }
        if row.status == TransferStatus::Done {
            let path = std::path::Path::new(row.dest_root.as_deref().unwrap_or_default())
                .join(row.dest_folder.as_deref().unwrap_or_default())
                .join(row.file_name.as_deref().unwrap_or_default());
            let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            println!("completed: {} ({} bytes)", path.display(), size);
            assert!(size > 0, "finished file is empty");
            return;
        }
        if row.error.is_some() {
            panic!("download failed: {:?}", row.error);
        }
    }
    panic!("Ubuntu download did not finish within 8 minutes");
}
