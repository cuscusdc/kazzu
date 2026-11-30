use std::{
    error::Error,
    io::{self, Write},
    thread,
    time::Duration,
};

use kazzu_backend::{AudioPlayer, AudioQuality, PlaybackStatus, ProviderRegistry, SearchQuery};
use tokio::runtime::Builder;

fn main() -> Result<(), Box<dyn Error>> {
    let query = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    if query.trim().is_empty() {
        return Err("usage: cargo run --manifest-path backend/Cargo.toml --example internet_archive_player -- <search terms>".into());
    }

    let runtime = Builder::new_current_thread().enable_all().build()?;
    let registry = ProviderRegistry::with_internet_archive()?;
    let report = runtime.block_on(registry.search(&SearchQuery::new(query)));
    for failure in report.failures {
        eprintln!("{:?}: {}", failure.provider, failure.message);
    }
    if report.results.tracks.is_empty() {
        return Err("no results with a recognized open license were found".into());
    }

    println!("Select an Internet Archive recording:");
    for (index, track) in report.results.tracks.iter().enumerate() {
        let artists = if track.artists.is_empty() {
            "Unknown artist".to_owned()
        } else {
            track.artists.join(", ")
        };
        println!(
            "{index}: {} — {} [{}]",
            track.title,
            artists,
            track
                .license_url
                .as_deref()
                .unwrap_or("license unavailable")
        );
    }
    let mut selection = String::new();
    let stream = loop {
        print!("Track number (or Ctrl+C to quit): ");
        io::stdout().flush()?;
        selection.clear();
        io::stdin().read_line(&mut selection)?;
        let Ok(index) = selection.trim().parse::<usize>() else {
            eprintln!("Enter a number from the list.");
            continue;
        };
        let Some(track) = report.results.tracks.get(index) else {
            eprintln!("That number is outside the result list.");
            continue;
        };
        let Some(provider) = registry.provider(track.provider) else {
            eprintln!("Selected provider is no longer registered.");
            continue;
        };
        match runtime.block_on(provider.resolve(track, AudioQuality::Original)) {
            Ok(stream) => break stream,
            Err(error) => eprintln!("That recording cannot be played: {error}. Choose another."),
        }
    };

    println!("Starting original stream; Ctrl+C stops playback.");
    let player = AudioPlayer::open(&stream)?;
    while player.status() != PlaybackStatus::Finished {
        print!("\rPlaying: {}s", player.position().as_secs());
        io::stdout().flush()?;
        thread::sleep(Duration::from_millis(250));
    }
    println!("\nPlayback finished.");
    Ok(())
}
