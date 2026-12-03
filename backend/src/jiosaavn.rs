//! Experimental audio source using the public JioSaavn catalogue API.
//!
//! The app's visible catalogue remains YouTube Music. This adapter is only
//! queried internally after a selected YouTube Music track needs a playback
//! source, delivering progressive AAC/M4A streams up to 320 kbps.

use std::time::Duration;

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use reqwest::{StatusCode, Url, header};
use serde::Deserialize;

use crate::{
    AudioFormat, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track,
};

const DEFAULT_BASE: &str = "https://www.jiosaavn.com/api.php";
const MEDIA_KEY: [u8; 8] = *b"38346591";
const MAX_RESULTS: usize = 20;
const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";

#[derive(Clone)]
pub struct JioSaavnProvider {
    client: reqwest::Client,
    base: Url,
}

#[derive(Deserialize)]
struct SearchReply {
    #[serde(default)]
    results: Vec<SongItem>,
}

#[derive(Deserialize)]
struct SongItem {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    more_info: Option<MoreInfo>,
}

#[derive(Deserialize)]
struct MoreInfo {
    #[serde(default)]
    album: Option<String>,
    #[serde(default)]
    duration: Option<StringOrNumber>,
    #[serde(default)]
    encrypted_media_url: Option<String>,
    #[serde(default, rename = "320kbps")]
    has_320kbps: Option<StringOrBool>,
    #[serde(default, rename = "artistMap")]
    artist_map: Option<ArtistMap>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StringOrNumber {
    Text(String),
    Number(u64),
}

impl StringOrNumber {
    fn as_secs(&self) -> Option<u64> {
        match self {
            Self::Text(s) => s.trim().parse().ok(),
            Self::Number(n) => Some(*n),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StringOrBool {
    Text(String),
    Bool(bool),
}

impl StringOrBool {
    fn is_true(&self) -> bool {
        match self {
            Self::Text(s) => s.trim().eq_ignore_ascii_case("true"),
            Self::Bool(b) => *b,
        }
    }
}

#[derive(Deserialize)]
struct ArtistMap {
    #[serde(default)]
    primary_artists: Vec<ArtistEntry>,
}

#[derive(Deserialize)]
struct ArtistEntry {
    #[serde(default)]
    name: Option<String>,
}

impl SongItem {
    fn into_track(self) -> Option<(Track, String, bool)> {
        let id = self
            .id
            .map(|s| s.trim().to_owned())
            .filter(|s| valid_id(s))?;
        let title = unescape_html(self.title.as_deref()?).trim().to_owned();
        if title.is_empty() {
            return None;
        }
        let more = self.more_info?;
        let encrypted = more
            .encrypted_media_url
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())?;

        let artists: Vec<String> = more
            .artist_map
            .map(|m| {
                m.primary_artists
                    .into_iter()
                    .filter_map(|a| a.name)
                    .map(|n| unescape_html(&n))
                    .filter(|n| !n.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if artists.is_empty() {
            return None;
        }

        let album = more
            .album
            .map(|a| unescape_html(&a))
            .filter(|a| !a.is_empty());
        let duration = more
            .duration
            .and_then(|d| d.as_secs())
            .filter(|&s| s > 0 && s <= 24 * 60 * 60)
            .map(Duration::from_secs);
        let has_320 = more.has_320kbps.as_ref().is_some_and(StringOrBool::is_true);

        let track = Track {
            provider: ProviderId::JioSaavn,
            id,
            title,
            artists,
            album,
            isrc: None,
            duration,
            format: Some(AudioFormat {
                codec: "aac".into(),
                sample_rate_hz: Some(44_100),
                bit_depth: None,
                channels: Some(2),
                bitrate_kbps: Some(if has_320 { 320 } else { 160 }),
            }),
            license_url: None,
        };
        Some((track, encrypted, has_320))
    }
}

impl JioSaavnProvider {
    pub fn new() -> Result<Self> {
        Self::with_base(DEFAULT_BASE)
    }

    pub(crate) fn with_base(base: &str) -> Result<Self> {
        let base = Url::parse(base)
            .map_err(|_| BackendError::InvalidUrl("invalid JioSaavn base URL".into()))?;
        let loopback_http = cfg!(test)
            && base.scheme() == "http"
            && base
                .host_str()
                .is_some_and(|host| host == "127.0.0.1" || host == "localhost" || host == "[::1]");
        if (base.scheme() != "https" && !loopback_http)
            || base.host_str().is_none()
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
        {
            return Err(BackendError::InvalidUrl(
                "JioSaavn endpoint must be HTTPS without URL credentials".into(),
            ));
        }

        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .read_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(8))
            .user_agent(USER_AGENT)
            .build()?;
        Ok(Self { client, base })
    }

    async fn fetch_songs(&self, query: &str, limit: usize) -> Result<Vec<(Track, String, bool)>> {
        let count = limit.clamp(1, MAX_RESULTS).to_string();
        let response = self
            .client
            .get(self.base.clone())
            .header(header::ACCEPT, "application/json")
            .header(header::COOKIE, "explicit_content=1")
            .query(&[
                ("__call", "search.getResults"),
                ("_format", "json"),
                ("_marker", "0"),
                ("api_version", "4"),
                ("ctx", "android"),
                ("p", "1"),
                ("n", count.as_str()),
                ("q", query),
            ])
            .send()
            .await
            .map_err(|error| BackendError::Network(error.without_url()))?;

        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            return Err(BackendError::RateLimited(
                "JioSaavn rate limited the request".into(),
            ));
        }
        let response = response.error_for_status().map_err(|error| {
            BackendError::Unavailable(format!("JioSaavn search failed: {}", error.without_url()))
        })?;
        if response
            .content_length()
            .is_some_and(|length| length > MAX_JSON_BYTES as u64)
        {
            return Err(BackendError::Unavailable(
                "JioSaavn response exceeded the size limit".into(),
            ));
        }

        let mut stream = response.bytes_stream();
        let mut body = Vec::with_capacity(8 * 1024);
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|error| BackendError::Network(error.without_url()))?;
            if body.len().saturating_add(chunk.len()) > MAX_JSON_BYTES {
                return Err(BackendError::Unavailable(
                    "JioSaavn response exceeded the size limit".into(),
                ));
            }
            body.extend_from_slice(&chunk);
        }

        let reply: SearchReply = serde_json::from_slice(&body).map_err(|error| {
            BackendError::Unavailable(format!("invalid JioSaavn JSON response: {error}"))
        })?;

        Ok(reply
            .results
            .into_iter()
            .filter_map(SongItem::into_track)
            .take(limit)
            .collect())
    }

    async fn probe_ok(&self, url: &Url) -> bool {
        self.client
            .get(url.clone())
            .header(header::RANGE, "bytes=0-1")
            .send()
            .await
            .is_ok_and(|res| {
                res.status().is_success() || res.status() == StatusCode::PARTIAL_CONTENT
            })
    }

    async fn upgrade_bitrate(&self, raw_url: &str, want_320: bool) -> (String, u32) {
        let Some((upgraded, current_kbps)) =
            rewrite_rendition(raw_url, if want_320 { 320 } else { 160 })
        else {
            return (raw_url.to_owned(), 160);
        };
        if upgraded == raw_url {
            return (upgraded, current_kbps);
        }
        if let Ok(parsed) = Url::parse(&upgraded)
            && self.probe_ok(&parsed).await
        {
            return (upgraded, if want_320 { 320 } else { 160 });
        }
        (raw_url.to_owned(), current_kbps)
    }
}

#[async_trait]
impl Provider for JioSaavnProvider {
    fn id(&self) -> ProviderId {
        ProviderId::JioSaavn
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: true,
            streaming: true,
            requires_authentication: false,
            requires_subscription: false,
            experimental: true,
        }
    }

    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        let text = query.text.trim();
        let limit = query.limit.min(MAX_RESULTS);
        if text.is_empty() || limit == 0 {
            return Ok(SearchResults::default());
        }
        let items = self.fetch_songs(text, limit).await?;
        Ok(SearchResults {
            tracks: items.into_iter().map(|(track, _, _)| track).collect(),
            ..Default::default()
        })
    }

    async fn resolve(&self, track: &Track, quality: AudioQuality) -> Result<StreamDescriptor> {
        if track.provider != ProviderId::JioSaavn || !valid_id(&track.id) {
            return Err(BackendError::Provider(
                "JioSaavn only resolves JioSaavn tracks".into(),
            ));
        }

        let query = match track.artists.first() {
            Some(artist) if !artist.trim().is_empty() => format!("{} {}", track.title, artist),
            _ => track.title.clone(),
        };
        let items = self.fetch_songs(&query, 10).await?;
        let (_, encrypted, has_320) = items
            .into_iter()
            .find(|(candidate, _, _)| candidate.id == track.id)
            .ok_or_else(|| {
                BackendError::Unavailable(format!(
                    "JioSaavn track '{}' no longer available",
                    track.id
                ))
            })?;

        let decrypted = decrypt_media_url(&encrypted).ok_or_else(|| {
            BackendError::Unavailable("failed to decrypt JioSaavn media URL".into())
        })?;
        let want_320 = has_320 && !matches!(quality, AudioQuality::Low);
        let (final_url, kbps) = self.upgrade_bitrate(&decrypted, want_320).await;

        let parsed = Url::parse(&final_url).map_err(|_| {
            BackendError::InvalidUrl("JioSaavn returned an invalid stream URL".into())
        })?;
        let loopback_http = cfg!(test)
            && parsed.scheme() == "http"
            && parsed
                .host_str()
                .is_some_and(|h| h == "127.0.0.1" || h == "localhost" || h == "[::1]");
        if parsed.scheme() != "https" && !loopback_http {
            return Err(BackendError::InvalidUrl(
                "JioSaavn stream URL must use HTTPS".into(),
            ));
        }

        Ok(StreamDescriptor {
            url: final_url,
            headers: vec![("User-Agent".into(), USER_AGENT.into())],
            advertised_quality: Some(format!("AAC {kbps} kbps")),
            format: Some(AudioFormat {
                codec: "aac".into(),
                sample_rate_hz: Some(44_100),
                bit_depth: None,
                channels: Some(2),
                bitrate_kbps: Some(kbps),
            }),
            content_length_bytes: None,
        })
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn unescape_html(text: &str) -> String {
    text.replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .trim()
        .to_owned()
}

fn rewrite_rendition(url: &str, target_kbps: u32) -> Option<(String, u32)> {
    for kbps in [12u32, 48, 96, 160, 320] {
        for ext in ["mp4", "m4a", "aac", "mp3"] {
            let needle = format!("_{kbps}.{ext}");
            if let Some(pos) = url.find(&needle) {
                let end = pos + needle.len();
                let next = url.as_bytes().get(end).copied();
                if matches!(next, None | Some(b'?') | Some(b'#')) {
                    let mut out = String::with_capacity(url.len() + 2);
                    out.push_str(&url[..pos]);
                    out.push_str(&format!("_{target_kbps}.{ext}"));
                    out.push_str(&url[end..]);
                    return Some((out, kbps));
                }
            }
        }
    }
    None
}

// ============================================================================
// Pure-Rust DES-ECB decryption for JioSaavn's fixed media URL key ("38346591")
// ============================================================================

pub(crate) fn decrypt_media_url(encrypted_b64: &str) -> Option<String> {
    let cleaned: String = encrypted_b64
        .trim()
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let cipher = STANDARD.decode(cleaned.as_bytes()).ok()?;
    if cipher.is_empty() || !cipher.len().is_multiple_of(8) {
        return None;
    }

    let subkeys = des_subkeys(&MEDIA_KEY);
    let mut plain = Vec::with_capacity(cipher.len());
    for &block in cipher.as_chunks::<8>().0 {
        let b = u64::from_be_bytes(block);
        let dec = des_block(b, &subkeys, true);
        plain.extend_from_slice(&dec.to_be_bytes());
    }

    // Remove PKCS#5 padding
    let pad = *plain.last()? as usize;
    if pad == 0 || pad > 8 || pad > plain.len() {
        return None;
    }
    if !plain[plain.len() - pad..]
        .iter()
        .all(|&b| b as usize == pad)
    {
        return None;
    }
    plain.truncate(plain.len() - pad);

    let url = String::from_utf8(plain).ok()?.trim().to_owned();
    (url.starts_with("https://") || url.starts_with("http://")).then_some(url)
}

#[rustfmt::skip]
const IP: [u8; 64] = [
    58,50,42,34,26,18,10,2, 60,52,44,36,28,20,12,4,
    62,54,46,38,30,22,14,6, 64,56,48,40,32,24,16,8,
    57,49,41,33,25,17, 9,1, 59,51,43,35,27,19,11,3,
    61,53,45,37,29,21,13,5, 63,55,47,39,31,23,15,7,
];

#[rustfmt::skip]
const FP: [u8; 64] = [
    40,8,48,16,56,24,64,32, 39,7,47,15,55,23,63,31,
    38,6,46,14,54,22,62,30, 37,5,45,13,53,21,61,29,
    36,4,44,12,52,20,60,28, 35,3,43,11,51,19,59,27,
    34,2,42,10,50,18,58,26, 33,1,41, 9,49,17,57,25,
];

#[rustfmt::skip]
const E: [u8; 48] = [
    32, 1, 2, 3, 4, 5,  4, 5, 6, 7, 8, 9,
     8, 9,10,11,12,13, 12,13,14,15,16,17,
    16,17,18,19,20,21, 20,21,22,23,24,25,
    24,25,26,27,28,29, 28,29,30,31,32, 1,
];

#[rustfmt::skip]
const P: [u8; 32] = [
    16, 7,20,21,29,12,28,17,  1,15,23,26, 5,18,31,10,
     2, 8,24,14,32,27, 3, 9, 19,13,30, 6,22,11, 4,25,
];

#[rustfmt::skip]
const PC1: [u8; 56] = [
    57,49,41,33,25,17, 9,  1,58,50,42,34,26,18,
    10, 2,59,51,43,35,27, 19,11, 3,60,52,44,36,
    63,55,47,39,31,23,15,  7,62,54,46,38,30,22,
    14, 6,61,53,45,37,29, 21,13, 5,28,20,12, 4,
];

#[rustfmt::skip]
const PC2: [u8; 48] = [
    14,17,11,24, 1, 5,  3,28,15, 6,21,10,
    23,19,12, 4,26, 8, 16, 7,27,20,13, 2,
    41,52,31,37,47,55, 30,40,51,45,33,48,
    44,49,39,56,34,53, 46,42,50,36,29,32,
];

const SHIFTS: [u8; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

#[rustfmt::skip]
const SBOX: [[u8; 64]; 8] = [
    [14,4,13,1,2,15,11,8,3,10,6,12,5,9,0,7, 0,15,7,4,14,2,13,1,10,6,12,11,9,5,3,8, 4,1,14,8,13,6,2,11,15,12,9,7,3,10,5,0, 15,12,8,2,4,9,1,7,5,11,3,14,10,0,6,13],
    [15,1,8,14,6,11,3,4,9,7,2,13,12,0,5,10, 3,13,4,7,15,2,8,14,12,0,1,10,6,9,11,5, 0,14,7,11,10,4,13,1,5,8,12,6,9,3,2,15, 13,8,10,1,3,15,4,2,11,6,7,12,0,5,14,9],
    [10,0,9,14,6,3,15,5,1,13,12,7,11,4,2,8, 13,7,0,9,3,4,6,10,2,8,5,14,12,11,15,1, 13,6,4,9,8,15,3,0,11,1,2,12,5,10,14,7, 1,10,13,0,6,9,8,7,4,15,14,3,11,5,2,12],
    [7,13,14,3,0,6,9,10,1,2,8,5,11,12,4,15, 13,8,11,5,6,15,0,3,4,7,2,12,1,10,14,9, 10,6,9,0,12,11,7,13,15,1,3,14,5,2,8,4, 3,15,0,6,10,1,13,8,9,4,5,11,12,7,2,14],
    [2,12,4,1,7,10,11,6,8,5,3,15,13,0,14,9, 14,11,2,12,4,7,13,1,5,0,15,10,3,9,8,6, 4,2,1,11,10,13,7,8,15,9,12,5,6,3,0,14, 11,8,12,7,1,14,2,13,6,15,0,9,10,4,5,3],
    [12,1,10,15,9,2,6,8,0,13,3,4,14,7,5,11, 10,15,4,2,7,12,9,5,6,1,13,14,0,11,3,8, 9,14,15,5,2,8,12,3,7,0,4,10,1,13,11,6, 4,3,2,12,9,5,15,10,11,14,1,7,6,0,8,13],
    [4,11,2,14,15,0,8,13,3,12,9,7,5,10,6,1, 13,0,11,7,4,9,1,10,14,3,5,12,2,15,8,6, 1,4,11,13,12,3,7,14,10,15,6,8,0,5,9,2, 6,11,13,8,1,4,10,7,9,5,0,15,14,2,3,12],
    [13,2,8,4,6,15,11,1,10,9,3,14,5,0,12,7, 1,15,13,8,10,3,7,4,12,5,6,11,0,14,9,2, 7,11,4,1,9,12,14,2,0,6,10,13,15,3,5,8, 2,1,14,7,4,10,8,13,15,12,9,0,3,5,6,11],
];

fn permute(input: u64, table: &[u8], in_bits: usize) -> u64 {
    let mut out = 0u64;
    for &pos in table {
        let bit = (input >> (in_bits - pos as usize)) & 1;
        out = (out << 1) | bit;
    }
    out
}

fn des_subkeys(key: &[u8; 8]) -> [u64; 16] {
    let k64 = u64::from_be_bytes(*key);
    let k56 = permute(k64, &PC1, 64);
    let mut c = ((k56 >> 28) & 0x0fff_ffff) as u32;
    let mut d = (k56 & 0x0fff_ffff) as u32;
    let mut subkeys = [0u64; 16];
    for i in 0..16 {
        let s = SHIFTS[i] as u32;
        c = ((c << s) | (c >> (28 - s))) & 0x0fff_ffff;
        d = ((d << s) | (d >> (28 - s))) & 0x0fff_ffff;
        let cd = (u64::from(c) << 28) | u64::from(d);
        subkeys[i] = permute(cd, &PC2, 56);
    }
    subkeys
}

fn feistel(r: u32, subkey: u64) -> u32 {
    let expanded = permute(u64::from(r), &E, 32) ^ subkey;
    let mut s_out = 0u32;
    for (box_idx, table) in SBOX.iter().enumerate() {
        let shift = (7 - box_idx) * 6;
        let chunk = ((expanded >> shift) & 0x3f) as usize;
        let row = ((chunk & 0x20) >> 4) | (chunk & 0x01);
        let col = (chunk >> 1) & 0x0f;
        let val = u32::from(table[row * 16 + col]);
        s_out = (s_out << 4) | val;
    }
    permute(u64::from(s_out), &P, 32) as u32
}

fn des_block(block: u64, subkeys: &[u64; 16], decrypt: bool) -> u64 {
    let ip = permute(block, &IP, 64);
    let mut l = (ip >> 32) as u32;
    let mut r = ip as u32;
    for i in 0..16 {
        let k = if decrypt { subkeys[15 - i] } else { subkeys[i] };
        let next_r = l ^ feistel(r, k);
        l = r;
        r = next_r;
    }
    let pre_fp = (u64::from(r) << 32) | u64::from(l);
    permute(pre_fp, &FP, 64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Router, routing::get};
    use tokio::net::TcpListener;

    fn encrypt_media_url(plain: &str) -> String {
        let subkeys = des_subkeys(&MEDIA_KEY);
        let bytes = plain.as_bytes();
        let pad = 8 - (bytes.len() % 8);
        let mut padded = bytes.to_vec();
        padded.extend(std::iter::repeat_n(pad as u8, pad));
        let mut out = Vec::with_capacity(padded.len());
        for &block in padded.as_chunks::<8>().0 {
            let b = u64::from_be_bytes(block);
            out.extend_from_slice(&des_block(b, &subkeys, false).to_be_bytes());
        }
        STANDARD.encode(&out)
    }

    #[test]
    fn des_roundtrips_jiosaavn_media_url() {
        let url = "https://aac.saavncdn.com/123/abc_96.mp4";
        let encrypted = encrypt_media_url(url);
        assert_eq!(decrypt_media_url(&encrypted).as_deref(), Some(url));
    }

    #[test]
    fn rewrites_bitrate_rendition_keeping_query() {
        assert_eq!(
            rewrite_rendition("https://aac.saavncdn.com/1/a_96.mp4?token=1", 320),
            Some(("https://aac.saavncdn.com/1/a_320.mp4?token=1".into(), 96))
        );
    }

    #[tokio::test]
    async fn searches_and_resolves_320kbps_stream_from_loopback() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let stream_url = format!("http://{addr}/cdn/song_96.mp4");
        let encrypted = encrypt_media_url(&stream_url);

        let app = Router::new()
            .route(
                "/api.php",
                get({
                    let encrypted = encrypted.clone();
                    move || async move {
                        axum::Json(serde_json::json!({
                            "results": [{
                                "id": "saavn_1",
                                "title": "Tum Hi Ho &quot;Live&quot;",
                                "more_info": {
                                    "album": "Aashiqui 2",
                                    "duration": "262",
                                    "encrypted_media_url": encrypted,
                                    "320kbps": "true",
                                    "artistMap": {
                                        "primary_artists": [{"name": "Arijit Singh"}]
                                    }
                                }
                            }]
                        }))
                    }
                }),
            )
            .route(
                "/cdn/song_320.mp4",
                get(|| async {
                    (
                        StatusCode::PARTIAL_CONTENT,
                        [(header::CONTENT_RANGE, "bytes 0-1/1000")],
                        vec![0u8, 1u8],
                    )
                }),
            );

        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let provider = JioSaavnProvider::with_base(&format!("http://{addr}/api.php")).unwrap();
        let results = provider
            .search(&SearchQuery::new("Tum Hi Ho"))
            .await
            .unwrap();
        assert_eq!(results.tracks.len(), 1);
        let track = &results.tracks[0];
        assert_eq!(track.provider, ProviderId::JioSaavn);
        assert_eq!(track.title, "Tum Hi Ho \"Live\"");
        assert_eq!(track.artists, vec!["Arijit Singh"]);

        let stream = provider.resolve(track, AudioQuality::High).await.unwrap();
        assert_eq!(stream.url, format!("http://{addr}/cdn/song_320.mp4"));
        assert_eq!(stream.advertised_quality.as_deref(), Some("AAC 320 kbps"));
        assert_eq!(stream.format.unwrap().bitrate_kbps, Some(320));

        server.abort();
    }
}
