//! Conservative matching: uncertain recordings must never be merged automatically.
use crate::Track;

fn normalized(value: &str) -> String {
    value
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Determines whether two provider results can safely represent the same recording.
/// Without a shared ISRC, title, complete artist list, album and duration must agree.
pub fn same_recording(a: &Track, b: &Track) -> bool {
    if let (Some(left), Some(right)) = (&a.isrc, &b.isrc) {
        let left = left.trim();
        let right = right.trim();
        if !left.is_empty() && !right.is_empty() {
            return left.eq_ignore_ascii_case(right);
        }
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
            provider: ProviderId::Deezer,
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
    fn grouping_retains_all_sources() {
        let tracks = vec![track("Song"), track("song"), track("Song (Live)")];
        let groups = group_equivalent_tracks(tracks);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].len(), 2);
    }
}
