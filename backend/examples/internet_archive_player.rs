use std::{
    error::Error,
    io::{self, Write},
    thread,
    time::Duration,
};

use kazzu_backend::{
    AudioPlayer, AudioQuality, BilibiliProvider, PlaybackStatus, Provider, ProviderId,
    ProviderRegistry, SearchQuery, SearchResults, StreamDescriptor,
};
use tokio::runtime::Builder;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1).peekable();
    let runtime = Builder::new_current_thread().enable_all().build()?;
    if args.peek().is_some_and(|arg| arg == "--bilibili") {
        args.next();
        let id = args
            .next()
            .ok_or("provide a numeric Bilibili audio ID")?
            .parse::<u64>()?;
        if args.next().is_some() {
            return Err("provide exactly one Bilibili audio ID".into());
        }
        let provider = BilibiliProvider::new()?;
        let metadata = runtime.block_on(provider.audio_metadata(id))?;
        println!("Selected: {}", metadata.track.title);
        let stream = runtime.block_on(provider.resolve(&metadata.track, AudioQuality::Original))?;
        return play(&stream);
    }

    let multi_provider = args.peek().is_some_and(|arg| arg == "--public-streams");
    if multi_provider {
        args.next();
    }
    let query = args.collect::<Vec<_>>().join(" ");
    if query.trim().is_empty() {
        return Err("usage: cargo run --manifest-path backend/Cargo.toml --example internet_archive_player -- [--public-streams] <search terms> | --bilibili <audio id>".into());
    }
    let registry = if multi_provider {
        ProviderRegistry::with_public_streams()?
    } else {
        ProviderRegistry::with_internet_archive()?
    };
    let query = SearchQuery::new(query);
    let source_ids: &[ProviderId] = if multi_provider {
        &[ProviderId::InternetArchive, ProviderId::NetEase]
    } else {
        &[ProviderId::InternetArchive]
    };
    let mut results = SearchResults::default();
    for id in source_ids {
        let provider = registry.provider(*id).ok_or("source was not registered")?;
        match runtime.block_on(provider.search(&query)) {
            Ok(mut found) => results.tracks.append(&mut found.tracks),
            Err(error) => eprintln!("{id:?}: {error}"),
        }
    }
    if results.tracks.is_empty() {
        return Err("no track results were found".into());
    }

    println!("Select a recording:");
    for (index, track) in results.tracks.iter().enumerate() {
        let artists = if track.artists.is_empty() {
            "Unknown artist".to_owned()
        } else {
            track.artists.join(", ")
        };
        println!(
            "{index}: {} — {} [{:?}{}]",
            track.title,
            artists,
            track.provider,
            track
                .license_url
                .as_ref()
                .map_or(String::new(), |url| format!(", {url}"))
        );
    }
    let mut selection = String::new();
    let stream = loop {
        print!("Track number (or Ctrl+C to quit): ");
        io::stdout().flush()?;
        selection.clear();
        if io::stdin().read_line(&mut selection)? == 0 {
            return Ok(());
        }
        let Ok(index) = selection.trim().parse::<usize>() else {
            eprintln!("Enter a number from the list.");
            continue;
        };
        let Some(track) = results.tracks.get(index) else {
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

    play(&stream)
}

fn play(stream: &StreamDescriptor) -> Result<(), Box<dyn Error>> {
    println!("Starting stream. Ctrl+C stops playback.");
    let player = AudioPlayer::open(stream)?;
    if let Some(quality) = &stream.advertised_quality {
        println!("Source: {quality}");
    }
    loop {
        match player.status() {
            PlaybackStatus::Finished => break,
            PlaybackStatus::Failed => {
                return Err(player
                    .error()
                    .unwrap_or_else(|| "audio playback failed".into())
                    .into());
            }
            _ => {}
        }
        print!("\rPlaying: {}s", player.position().as_secs());
        io::stdout().flush()?;
        thread::sleep(Duration::from_millis(250));
    }
    println!(
        "\nPlayback finished at {}s.",
        player.position().as_secs_f64()
    );
    Ok(())
}
