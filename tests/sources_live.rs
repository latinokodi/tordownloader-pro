//! Live probe of the two sources, using the crate's own clients.
//!
//! Ignored by default (needs network). Run with:
//! `cargo test --test sources_live -- --ignored --nocapture`

use tordownloader_pro::layout::MediaKind;

#[tokio::test]
#[ignore]
async fn both_sources_answer_for_a_known_episode() {
    let http = tordownloader_pro::http::build_client_no_proxy().expect("http client");
    let imdb = "tt11198330";

    let comet = tordownloader_pro::comet::CometClient::production(http.clone())
        .streams(MediaKind::Series, imdb, Some(1), Some(1))
        .await;
    match &comet {
        Ok(streams) => println!("comet: ok, {} streams", streams.len()),
        Err(error) => println!("comet: ERROR {error}"),
    }

    let plain = tordownloader_pro::torrentio::TorrentioClient::production(http.clone())
        .streams(MediaKind::Series, imdb, Some(1), Some(1))
        .await;
    match &plain {
        Ok(streams) => println!("torrentio (plain): ok, {} streams", streams.len()),
        Err(error) => println!("torrentio (plain): ERROR {error}"),
    }

    let cine = tordownloader_pro::torrentio::TorrentioClient::new(
        http.clone(),
        tordownloader_pro::torrentio::DEFAULT_BASE,
        "providers=cinecalidad",
    )
    .streams(MediaKind::Series, imdb, Some(1), Some(1))
    .await;
    match &cine {
        Ok(streams) => println!("torrentio (cinecalidad): ok, {} streams", streams.len()),
        Err(error) => println!("torrentio (cinecalidad): ERROR {error}"),
    }

    let merged = tordownloader_pro::sources::search_by_imdb(
        &http,
        imdb,
        MediaKind::Series,
        Some(1),
        Some(1),
    )
    .await;
    println!("merged: {} results", merged.len());
    for hit in merged.iter().take(5) {
        println!(
            "  [{}] {} seeds={:?} size={:?} magnet={}",
            hit.indexer,
            hit.title,
            hit.seeders,
            hit.size_bytes,
            hit.magnet.is_some()
        );
    }
    let sources: std::collections::BTreeSet<_> = merged.iter().map(|h| h.indexer.clone()).collect();
    println!("sources present: {sources:?}");

    assert!(
        merged.iter().any(|hit| hit.indexer == "Cometa"),
        "comet missing"
    );
    assert!(
        merged.iter().any(|hit| hit.indexer == "Torrentio"),
        "torrentio missing — this is the bug the user reported"
    );
}

#[tokio::test]
#[ignore]
async fn both_sources_answer_for_a_title_without_episode_context() {
    // This is exactly what the Buscar box sends before the user narrows to an
    // episode: series + no season/episode.
    let http = tordownloader_pro::http::build_client_no_proxy().expect("http client");
    let merged = tordownloader_pro::sources::search_by_imdb(
        &http,
        "tt11198330",
        MediaKind::Series,
        None,
        None,
    )
    .await;
    println!("merged (no episode): {} results", merged.len());
    let sources: std::collections::BTreeSet<_> = merged.iter().map(|h| h.indexer.clone()).collect();
    println!("sources present: {sources:?}");
    assert!(sources.contains("Cometa"), "comet missing");
    assert!(
        sources.contains("Torrentio"),
        "torrentio missing for title-only search"
    );
}
