//! Regression proof for re-adding a magnet that is already on the account, and for
//! the transfers that sat at "pending" with no explanation.
//!
//! Ignored by default (it talks to the real TorBox account). The magnet is read
//! from `TDP_TEST_MAGNET` rather than committed: an info hash identifies a specific
//! download, so it does not belong in the repository.
//!
//! ```powershell
//! $env:TDP_TEST_MAGNET = 'magnet:?xt=urn:btih:...'
//! cargo test --test add_existing_live -- --ignored --nocapture
//! ```

use std::sync::Arc;

use tordownloader_pro::app::{AddRequest, AddTarget, AppService};
use tordownloader_pro::db::{Db, DbHandle, TransferStatus};
use tordownloader_pro::debrid::BaseUrls;
use tordownloader_pro::paths;
use tordownloader_pro::secrets::{KeyringStore, SecretStore};

fn service() -> Arc<AppService> {
    let db = Db::open(&paths::database_path()).expect("open the real database");
    let settings = db.load_settings().expect("settings");
    let store: Arc<dyn SecretStore> = Arc::new(KeyringStore::new());
    AppService::start(DbHandle::new(db), settings, store, BaseUrls::default()).expect("service")
}

/// A magnet that is already on the account is rejected by TorBox with
/// `400 DIFF_ISSUE / "Download already queued."`. That used to surface as
/// "No se pudo añadir", even though the add is perfectly valid.
#[tokio::test]
#[ignore]
async fn re_adding_an_existing_magnet_is_accepted() {
    let magnet = std::env::var("TDP_TEST_MAGNET")
        .expect("set TDP_TEST_MAGNET to a magnet already present on the account");
    let service = service();

    let outcome = service
        .add(AddRequest {
            target: AddTarget::Magnet(magnet),
            kind: String::new(),
            season: None,
            episode: None,
        })
        .await
        .expect("a magnet already on the account must not fail the add");

    println!("outcome: {outcome:#?}");
    assert!(
        !outcome.name.is_empty() && outcome.name != AppService::PENDING_NAME,
        "the provider's own name must be kept, not blanked to the placeholder"
    );
    assert!(outcome.duplicate, "the row already existed and is reused");
}

/// Every unfinished transfer must say why it is waiting: the provider's own state
/// (`stalled (no seeds)`, `waiting in the debrid queue`, …) or a real error.
#[tokio::test]
#[ignore]
async fn unfinished_rows_always_carry_an_explanation() {
    let service = service();
    service.refresh().await.expect("refresh");

    for row in service.transfers().await.expect("transfers") {
        println!(
            "#{} status={:?} state={:?} error={:?} name={:?}",
            row.id, row.status, row.provider_state, row.error, row.name
        );
        let unfinished = !matches!(
            row.status,
            TransferStatus::Done | TransferStatus::Cancelled | TransferStatus::Failed
        );
        if unfinished {
            assert!(
                row.provider_state.is_some() || row.error.is_some(),
                "#{} is {status:?} with no state or error: the UI cannot say why nothing happens",
                row.id,
                status = row.status
            );
        }
    }
}
