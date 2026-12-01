//! Opt-in example. Only play IDs your integrator has explicitly authorized.
use std::{
    error::Error,
    io::{self, Write},
    thread,
    time::Duration,
};

use kazzu_backend::{
    AudioPlayer, AudioQuality, MuzoDataProvider, PlaybackStatus, Provider, SearchQuery,
};
use tokio::runtime::Builder;

fn main() -> Result<(), Box<dyn Error>> {
    let key = std::env::var("MUZO_DATA_API_KEY")?;
    let authorized = std::env::var("MUZO_DATA_AUTHORIZED_IDS")?
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    if authorized.is_empty() {
        return Err(
            "set MUZO_DATA_AUTHORIZED_IDS to exact IDs authorized by your integrator".into(),
        );
    }
    let query = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    if query.trim().is_empty() {
        return Err("usage: MUZO_DATA_API_KEY=... MUZO_DATA_AUTHORIZED_IDS=id cargo run --manifest-path backend/Cargo.toml --release --example muzo_data_player -- 'artist title'".into());
    }
    let provider = MuzoDataProvider::new(key, authorized)?;
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let results = runtime.block_on(provider.search(&SearchQuery::new(query)))?;
    let authorized_ids = std::env::var("MUZO_DATA_AUTHORIZED_IDS")?;
    let allowed = authorized_ids.split(',').map(str::trim).collect::<Vec<_>>();
    let tracks = results
        .tracks
        .iter()
        .filter(|track| allowed.contains(&track.id.as_str()))
        .collect::<Vec<_>>();
    if tracks.is_empty() {
        return Err("search returned no integrator-authorized recording IDs".into());
    }
    for (index, track) in tracks.iter().enumerate() {
        println!(
            "{index}: {} — {} [{}]",
            track.title,
            track.artists.join(", "),
            track.id
        );
    }
    print!("Track number: ");
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    let track = tracks
        .get(input.trim().parse::<usize>()?)
        .ok_or("invalid track number")?;
    let stream = runtime.block_on(provider.resolve(track, AudioQuality::Lossless))?;
    println!(
        "Decoded source format: {:?}; advertised tier: {:?}",
        stream.format, stream.advertised_quality
    );
    let player = AudioPlayer::open(&stream)?;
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
