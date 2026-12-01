//! Text catalogue search; optionally try to decode a selected recording to EOF.
use kazzu_backend::{
    AudioQuality, MuzoDataProvider, ProviderRegistry, QobuzMirrorProvider, SearchQuery,
    YouTubeMusicProvider, decode_stream,
};
use rodio::Source;
use std::{error::Error, sync::Arc, time::Duration};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1).peekable();
    let selection: Option<usize> = if args.peek().is_some_and(|arg| arg == "--verify") {
        args.next();
        let number: usize = args
            .next()
            .ok_or("missing 1-based result number")?
            .parse()?;
        Some(number.checked_sub(1).ok_or("result numbers start at 1")?)
    } else {
        None
    };
    let text = args.collect::<Vec<_>>().join(" ");
    if text.trim().is_empty() {
        return Err("usage: catalog [--verify NUMBER] <artist or song title>".into());
    }
    let mut registry = if selection.is_some() {
        let mut registry = ProviderRegistry::with_public_streams()?;
        if let Ok(url) = std::env::var("KAZZU_TIDAL_GATEWAY_URL") {
            registry.register_tidal_hifi_gateway(&url)?;
        }
        if let Ok(key) = std::env::var("MUZO_DATA_API_KEY") {
            registry.register(Arc::new(MuzoDataProvider::new(key)?));
        }
        match (
            std::env::var("KAZZU_QOBUZ_MIRROR_URL").ok(),
            std::env::var("KAZZU_QOBUZ_MIRROR_KEY").ok(),
        ) {
            (Some(base), Some(key)) => {
                registry.register(Arc::new(QobuzMirrorProvider::new(&base, &key)?));
            }
            (None, None) => {}
            _ => return Err("set both KAZZU_QOBUZ_MIRROR_URL and KAZZU_QOBUZ_MIRROR_KEY".into()),
        }
        registry
    } else {
        ProviderRegistry::new()
    };
    registry.register(Arc::new(YouTubeMusicProvider::new().await?));
    let report = registry.search(&SearchQuery::new(text)).await;
    for failure in &report.failures {
        eprintln!("{:?}: {}", failure.provider, failure.message);
    }
    if report.results.tracks.is_empty() && !report.failures.is_empty() {
        return Err("the catalogue could not return track results".into());
    }
    println!("{} track(s)", report.results.tracks.len());
    for (index, track) in report.results.tracks.iter().enumerate() {
        println!(
            "{}. {} — {}",
            index + 1,
            track.artists.join(", "),
            track.title
        );
    }
    if let Some(index) = selection {
        let track = report
            .results
            .tracks
            .get(index)
            .ok_or("result number out of range")?;
        let expected = track.duration.ok_or("catalogue duration is unknown")?;
        let lookup = registry.sources_for(track).await;
        for failure in lookup.failures {
            eprintln!("{:?}: {}", failure.provider, failure.message);
        }
        for candidate in lookup.sources {
            let source = candidate.provider;
            let result = registry
                .resolve_with_fallback(
                    track,
                    std::slice::from_ref(&candidate),
                    AudioQuality::Original,
                )
                .await;
            let Ok(stream) = result else {
                continue;
            };
            let actual = tokio::task::spawn_blocking(move || {
                let decoder = decode_stream(&stream)?;
                let rate =
                    u64::from(decoder.sample_rate().get()) * u64::from(decoder.channels().get());
                let samples = decoder.fold(0u64, |total, _| total + 1);
                Ok::<_, kazzu_backend::BackendError>(Duration::from_secs_f64(
                    samples as f64 / rate as f64,
                ))
            })
            .await?;
            match actual {
                Ok(duration)
                    if !duration.is_zero()
                        && duration.abs_diff(expected) <= Duration::from_secs(2) =>
                {
                    println!(
                        "Decoded {:?} via {source:?} through EOF ({duration:?}).",
                        track.title
                    );
                    return Ok(());
                }
                Ok(duration) => {
                    eprintln!("{source:?}: decoded {duration:?}, expected {expected:?}")
                }
                Err(error) => eprintln!("{source:?}: {error}"),
            }
        }
        return Err("no configured source decoded the complete selected recording".into());
    }
    Ok(())
}
