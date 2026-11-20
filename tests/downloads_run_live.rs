//! Live proof that a download actually starts: retry the stuck transfer, then
//! watch `bytes_done` grow against the real debrid CDN.
//!
//! Ignored by default. Run with:
//! `cargo test --test downloads_run_live -- --ignored --nocapture`

use std::sync::Arc;
use std::time::Duration;

use tordownloader_pro::app::AppService;
use tordownloader_pro::db::{Db, DbHandle, TransferStatus};
use tordownloader_pro::debrid::BaseUrls;
use tordownloader_pro::paths;
use tordownloader_pro::secrets::{KeyringStore, SecretStore};

#[tokio::test]
#[ignore]
async fn a_queued_transfer_starts_downloading() {
    let db = Db::open(&paths::database_path()).expect("open the real database");
    let settings = db.load_settings().expect("settings");
    let store: Arc<dyn SecretStore> = Arc::new(KeyringStore::new());
    let service = AppService::start(DbHandle::new(db), settings, store, BaseUrls::default())
        .expect("service start");

    // Advance whatever the provider already finished.
    let _ = service.refresh().await;
    let rows = service.transfers().await.expect("transfers");
    let target = rows
        .iter()
        .find(|row| row.status != TransferStatus::Done)
        .map(|row| row.id)
        .expect("a non-completed transfer to drive");
    println!("driving transfer #{target}");

    service.retry(target).await.expect("retry accepted");

    let mut saw_progress = false;
    for step in 1..=40 {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let rows = service.transfers().await.expect("transfers");
        let row = rows.iter().find(|row| row.id == target).expect("row");
        println!(
            "t+{:>2}s status={:?} bytes={}/{} folder={:?} file={:?} error={:?}",
            step * 2,
            row.status,
            row.bytes_done,
            row.bytes_total,
            row.dest_folder,
            row.file_name,
            row.error
        );
        if row.bytes_done > 0 {
            saw_progress = true;
        }
        if row.status == TransferStatus::Done || row.error.is_some() {
            break;
        }
    }

    assert!(
        saw_progress,
        "the download never wrote a byte — the transfer still does not start"
    );
    let rows = service.transfers().await.expect("transfers");
    let row = rows.iter().find(|row| row.id == target).expect("row");
    assert_eq!(
        row.status,
        TransferStatus::Done,
        "the transfer did not complete (status {:?}, error {:?})",
        row.status,
        row.error
    );
    let dest = std::path::Path::new(row.dest_root.as_deref().unwrap_or_default())
        .join(row.dest_folder.as_deref().unwrap_or_default())
        .join(row.file_name.as_deref().unwrap_or_default());
    println!(
        "completed file: {} ({} bytes)",
        dest.display(),
        std::fs::metadata(&dest).map(|m| m.len()).unwrap_or(0)
    );
    assert!(
        dest.exists(),
        "the finished file is not on disk: {}",
        dest.display()
    );
}
