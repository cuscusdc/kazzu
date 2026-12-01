//! Conservative matching: uncertain recordings must never be merged automatically.
use crate::Track;

fn normalized(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn edition_suffix(value: &str) -> Option<String> {
    let suffix = if let Some((_, suffix)) = value.rsplit_once('(') {
        suffix.strip_suffix(')')?
    } else if let Some((_, suffix)) = value.rsplit_once('[') {
        suffix.strip_suffix(']')?
    } else {
        return None;
    };
    let normalized = normalized(suffix);
    let tokens = normalized
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    let has = |wanted: &str| tokens.contains(&wanted);
    (has("live")
        || has("remaster")
        || has("remastered")
        || has("acoustic")
        || has("demo")
        || has("mono")
        || has("stereo")
        || has("instrumental")
        || has("karaoke")
        || has("edit")
        || tokens.windows(2).any(|pair| pair == ["radio", "edit"]))
    .then_some(normalized)
}

fn isrc_conflicts(a: &Track, b: &Track) -> bool {
    if edition_suffix(&a.title) != edition_suffix(&b.title)
        && (edition_suffix(&a.title).is_some() || edition_suffix(&b.title).is_some())
    {
        return true;
    }
    if let (Some(left), Some(right)) = (a.duration, b.duration)
        && left.abs_diff(right) > std::time::Duration::from_secs(2)
    {
        return true;
    }
    false
}

/// Determines whether two provider results can safely represent the same recording.
/// A shared ISRC is strong evidence unless an explicit edition or duration conflicts.
/// Without shared ISRC, title, complete artist list, album and duration must agree.
pub fn same_recording(a: &Track, b: &Track) -> bool {
    let left_isrc = a
        .isrc
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let right_isrc = b
        .isrc
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let (Some(left), Some(right)) = (left_isrc, right_isrc) {
        if !left.eq_ignore_ascii_case(right) {
            return false;
        }
        return !isrc_conflicts(a, b);
    }
    if normalized(&a.title).is_empty() || normalized(&a.title) != normalized(&b.title) {
        return false;
    }
    if a.artists.is_empty() || a.artists.len() != b.artists.len() {
        return false;
    }
    let mut left: Vec<_> = a.artists.iter().map(|s| normalized(s)).collect();
    let mut right: Vec<_> = b.artists.iter().map(|s| normalized(s)).collect();
    if left.iter().any(String::is_empty) || right.iter().any(String::is_empty) {
        return false;
    }
    left.sort_unstable();
    right.sort_unstable();
    if left != right {
        return false;
    }
    match (&a.album, &b.album, a.duration, b.duration) {
        (Some(x), Some(y), Some(dx), Some(dy)) => {
            !normalized(x).is_empty()
                && normalized(x) == normalized(y)
                && dx.abs_diff(dy) <= std::time::Duration::from_secs(2)
        }
        _ => false,
    }
}

/// Verifies a provider-declared direct link from a YouTube Music item. Some
/// source APIs use the same video ID, which is stronger than incomplete
/// catalogue metadata but still must not contradict title, artists, edition,
/// ISRC, or duration.
pub(crate) fn direct_mapping_matches(catalog: &Track, source: &Track) -> bool {
    if same_recording(catalog, source) {
        return true;
    }
    if catalog.provider != crate::ProviderId::YouTubeMusic
        || catalog.id != source.id
        || normalized(&catalog.title).is_empty()
        || normalized(&catalog.title) != normalized(&source.title)
    {
        return false;
    }
    if catalog.artists.is_empty() || catalog.artists.len() != source.artists.len() {
        return false;
    }
    let mut left: Vec<_> = catalog
        .artists
        .iter()
        .map(|name| normalized(name))
        .collect();
    let mut right: Vec<_> = source.artists.iter().map(|name| normalized(name)).collect();
    if left.iter().any(String::is_empty) || right.iter().any(String::is_empty) {
        return false;
    }
    left.sort_unstable();
    right.sort_unstable();
    if left != right {
        return false;
    }
    if edition_suffix(&catalog.title) != edition_suffix(&source.title)
        && (edition_suffix(&catalog.title).is_some() || edition_suffix(&source.title).is_some())
    {
        return false;
    }
    if let (Some(left), Some(right)) = (
        catalog
            .isrc
            .as_deref()
            .filter(|value| !value.trim().is_empty()),
        source
            .isrc
            .as_deref()
            .filter(|value| !value.trim().is_empty()),
    ) && !left.eq_ignore_ascii_case(right)
    {
        return false;
    }
    if let (Some(left), Some(right)) = (catalog.duration, source.duration)
        && left.abs_diff(right) > std::time::Duration::from_secs(2)
    {
        return false;
    }
    true
}

/// Group equivalent tracks without discarding their provider-specific identifiers.
pub fn group_equivalent_tracks(tracks: Vec<Track>) -> Vec<Vec<Track>> {
    let mut groups: Vec<Vec<Track>> = Vec::new();
    for track in tracks {
        if let Some(group) = groups.iter_mut().find(|group| {
            group
                .iter()
                .all(|existing| same_recording(existing, &track))
        }) {
            group.push(track);
        } else {
            groups.push(vec![track]);
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ProviderId;
    use std::time::Duration;
    fn track(title: &str) -> Track {
        Track {
            provider: ProviderId::NetEase,
            id: "1".into(),
            title: title.into(),
            artists: vec!["Artist".into()],
            album: Some("Album".into()),
            isrc: None,
            duration: Some(Duration::from_secs(200)),
            format: None,
            license_url: None,
        }
    }
    #[test]
    fn avoids_different_versions_and_missing_evidence() {
        let a = track("Song");
        assert!(same_recording(&a, &track(" song ")));
        assert!(!same_recording(&a, &track("Song (Live)")));
        let mut b = track("Song");
        b.album = None;
        assert!(!same_recording(&a, &b));
        b.album = Some("Album".into());
        b.duration = Some(Duration::from_secs(203));
        assert!(!same_recording(&a, &b));
    }
    #[test]
    fn isrc_takes_precedence_and_conflicts_do_not_match() {
        let mut a = track("Song");
        let mut b = track("Other title");
        a.isrc = Some("USABC1234567".into());
        b.isrc = Some("usabc1234567".into());
        assert!(same_recording(&a, &b));
        b.isrc = Some("USABC1234568".into());
        b.title = "Song".into();
        assert!(!same_recording(&a, &b));
    }
    #[test]
    fn matching_isrc_rejects_explicit_edition_and_duration_conflicts() {
        let mut a = track("Song");
        let mut b = track("Song (Live)");
        a.isrc = Some("USABC1234567".into());
        b.isrc = a.isrc.clone();
        assert!(!same_recording(&a, &b));
        b.title = "Song (2019 Remaster)".into();
        a.title = "Song (2009 Remaster)".into();
        assert!(!same_recording(&a, &b));
        b.title = "Song".into();
        a.title = "Song".into();
        b.duration = Some(Duration::from_secs(205));
        assert!(!same_recording(&a, &b));
    }

    #[test]
    fn title_difference_without_isrc_is_not_enough_to_match() {
        let mut a = track("Song");
        let mut b = track("Wrong song");
        a.duration = Some(Duration::from_secs(200));
        b.duration = a.duration;
        assert!(!same_recording(&a, &b));
    }

    #[test]
    fn only_delimited_edition_suffixes_are_considered() {
        let mut a = track("Song (Deliver)");
        let mut b = track("Canción");
        a.isrc = Some("USABC1234567".into());
        b.isrc = a.isrc.clone();
        assert!(same_recording(&a, &b));
        b.title = "Canción (2019 Remaster)".into();
        assert!(!same_recording(&a, &b));
    }

    #[test]
    fn conflicting_nonempty_isrcs_never_match() {
        let mut a = track("Song");
        let mut b = track("Song");
        a.isrc = Some("USABC1234567".into());
        b.isrc = Some("USABC1234568".into());
        assert!(!same_recording(&a, &b));
    }

    #[test]
    fn grouping_retains_all_sources() {
        let tracks = vec![track("Song"), track("song"), track("Song (Live)")];
        let groups = group_equivalent_tracks(tracks);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].len(), 2);
    }

    #[test]
    fn direct_video_id_mapping_still_rejects_metadata_conflicts() {
        let mut catalog = track("Song");
        catalog.provider = ProviderId::YouTubeMusic;
        catalog.id = "video-id".into();
        catalog.album = None;
        catalog.duration = None;
        let mut source = catalog.clone();
        source.provider = ProviderId::MuzoData;
        assert!(direct_mapping_matches(&catalog, &source));

        source.title = "Song (Live)".into();
        assert!(!direct_mapping_matches(&catalog, &source));
        source.title = "Song".into();
        source.artists = vec!["Another Artist".into()];
        assert!(!direct_mapping_matches(&catalog, &source));
        source.artists = catalog.artists.clone();
        source.id = "different-id".into();
        assert!(!direct_mapping_matches(&catalog, &source));
    }
}
