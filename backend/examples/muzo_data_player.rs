//! Diagnostic player: search YouTube Music, then resolve playback sources.
use std::{
    error::Error,
    io::{self, Write},
    sync::Arc,
    thread,
    time::Duration,
};

use kazzu_backend::{
    AudioPlayer, AudioQuality, MuzoDataProvider, PlaybackStatus, Provider, ProviderRegistry,
    SearchQuery,
};
use tokio::runtime::Builder;

fn main() -> Result<(), Box<dyn Error>> {
    let key = std::env::var("MUZO_DATA_API_KEY")?;
    let query = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    if query.trim().is_empty() {
        return Err("usage: MUZO_DATA_API_KEY=... cargo run --manifest-path backend/Cargo.toml --release --example muzo_data_player -- 'artist title'".into());
    }

    let muzo: Arc<dyn Provider> = Arc::new(MuzoDataProvider::new(key)?);
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let registry = runtime.block_on(ProviderRegistry::with_youtube_music_and_sources([muzo]))?;
    let report = runtime.block_on(registry.search(&SearchQuery::new(query)));
    if report.results.tracks.is_empty() {
        for failure in report.failures {
            eprintln!("{:?}: {}", failure.provider, failure.message);
        }
        return Err("YouTube Music returned no tracks".into());
    }
    for (index, track) in report.results.tracks.iter().enumerate() {
        println!("{index}: {} — {}", track.title, track.artists.join(", "));
    }

    print!("Track number: ");
    io::stdout().flush()?;
    let mut input = String::new();
    if io::stdin().read_line(&mut input)? == 0 {
        return Ok(());
    }
    let catalog_track = report
        .results
        .tracks
        .get(input.trim().parse::<usize>()?)
        .ok_or("invalid track number")?;

    let lookup = runtime.block_on(registry.sources_for(catalog_track));
    if lookup.sources.is_empty() {
        for failure in lookup.failures {
            eprintln!("{:?}: {}", failure.provider, failure.message);
        }
        return Err("no matching playback source was found".into());
    }
    let descriptor = runtime.block_on(registry.resolve_with_fallback(
        catalog_track,
        &lookup.sources,
        AudioQuality::Lossless,
    ))?;
    println!(
        "Resolved source format: {:?}; provider quality label: {:?}",
        descriptor.format, descriptor.advertised_quality
    );
    let player = AudioPlayer::open(&descriptor)?;
    loop {
        match player.status() {
            PlaybackStatus::Finished => break,
            PlaybackStatus::Failed => {
                return Err(player
                    .error()
                    .unwrap_or_else(|| "playback failed".into())
                    .into());
            }
            _ => thread::sleep(Duration::from_millis(250)),
        }
    }
    Ok(())
}
