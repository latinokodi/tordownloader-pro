//! End-to-end title search using the real stored TMDB key (Windows Credential
//! Manager) — the exact path the Buscar box takes.
//!
//! Ignored by default. Run with:
//! `cargo test --test title_search_live -- --ignored --nocapture`

use tordownloader_pro::secrets::{KEY_TMDB, KeyringStore, SecretStore};

#[tokio::test]
#[ignore]
async fn title_search_without_type_or_episode() {
    let store = KeyringStore::new();
    let key = store
        .get(KEY_TMDB)
        .expect("credential store")
        .expect("TMDB key not configured");
    let http = tordownloader_pro::http::build_client_no_proxy().expect("http client");

    for title in ["Visionquest", "La casa del dragón"] {
        let results = tordownloader_pro::sources::search_by_title(
            &http,
            &key,
            &tordownloader_pro::debrid::BaseUrls::default().tmdb_api,
            title,
            None, // no type selector, exactly like the Electron build
            None,
            None,
        )
        .await;
        match results {
            Ok(hits) => {
                let sources: std::collections::BTreeSet<_> =
                    hits.iter().map(|hit| hit.indexer.clone()).collect();
                println!("«{title}» -> {} results, sources={sources:?}", hits.len());
                for hit in hits.iter().take(3) {
                    println!("   [{}] {} seeds={:?}", hit.indexer, hit.title, hit.seeders);
                }
                assert!(
                    sources.contains("Cometa") || sources.contains("Torrentio"),
                    "no known source answered for {title}"
                );
            }
            Err(error) => println!("«{title}» -> ERROR {error}"),
        }
    }
}
