//! Live check that the provider poll advances already-added transfers.
//!
//! This is the exact path the UI timer now uses (`refresh`), run against the real
//! credential store and the real database.
//!
//! Ignored by default. Run with:
//! `cargo test --test downloads_start_live -- --ignored --nocapture`

use std::sync::Arc;

use tordownloader_pro::app::AppService;
use tordownloader_pro::db::{Db, DbHandle, TransferStatus};
use tordownloader_pro::debrid::BaseUrls;
use tordownloader_pro::paths;
use tordownloader_pro::secrets::{KeyringStore, SecretStore};

#[tokio::test]
#[ignore]
async fn pending_transfers_advance_on_a_provider_refresh() {
    let db = Db::open(&paths::database_path()).expect("open the real database");
    let settings = db.load_settings().expect("settings");
    println!(
        "roots: series={:?} movies={:?} generic={:?}",
        settings.series_folder, settings.movies_folder, settings.destination_folder
    );
    println!(
        "effective roots: series={:?} movies={:?}",
        settings.effective_roots().series_folder,
        settings.effective_roots().movies_folder
    );

    let store: Arc<dyn SecretStore> = Arc::new(KeyringStore::new());
    let service = AppService::start(DbHandle::new(db), settings, store, BaseUrls::default())
        .expect("service start");

    let before = service.transfers().await.expect("transfers");
    println!("--- before ---");
    for row in &before {
        println!(
            "#{} {:?} name={:?} bytes={} error={:?}",
            row.id, row.status, row.name, row.bytes_total, row.error
        );
    }

    match service.refresh().await {
        Ok(changed) => println!("refresh changed {changed} transfer(s)"),
        Err(error) => println!("refresh error: {error}"),
    }

    let after = service.transfers().await.expect("transfers");
    println!("--- after ---");
    for row in &after {
        println!(
            "#{} {:?} name={:?} bytes={}/{} done={} folder={:?} file={:?} error={:?}",
            row.id,
            row.status,
            row.name,
            row.bytes_done,
            row.bytes_total,
            row.bytes_done,
            row.dest_folder,
            row.file_name,
            row.error
        );
    }

    let advanced = after
        .iter()
        .any(|row| row.status != TransferStatus::Pending || row.error.is_some());
    assert!(
        advanced,
        "no transfer moved past pending — the poll is still not advancing them"
    );
    assert!(
        after.iter().all(|row| row.name != "Pendiente…"),
        "placeholder names were not replaced by the provider name"
    );
}
