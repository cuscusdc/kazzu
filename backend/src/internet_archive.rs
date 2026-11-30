//! Internet Archive adapter for items that explicitly declare an open license.
//! Search and metadata endpoints are the documented IA APIs; streams use the
//! original file listed in the item's metadata, without transcoding.

use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::{
    AudioFormat, AudioQuality, BackendError, Provider, ProviderCapabilities, ProviderId, Result,
    SearchQuery, SearchResults, StreamDescriptor, Track,
};

const SEARCH_ENDPOINT: &str = "https://archive.org/advancedsearch.php";
const SEARCH_PAGE_SIZE: usize = 50;
const MAX_SEARCH_PAGES: usize = 5;

#[derive(Clone)]
pub struct InternetArchiveProvider {
    client: reqwest::Client,
    search_endpoint: String,
    metadata_base: String,
    download_base: String,
}

impl InternetArchiveProvider {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .user_agent(concat!(
                "Kazzu/",
                env!("CARGO_PKG_VERSION"),
                " (music search)"
            ))
            .build()?;
        Ok(Self {
            client,
            search_endpoint: SEARCH_ENDPOINT.into(),
            metadata_base: "https://archive.org/metadata".into(),
            download_base: "https://archive.org/download".into(),
        })
    }

    #[cfg(test)]
    fn with_endpoints(
        search_endpoint: String,
        metadata_base: String,
        download_base: String,
    ) -> Self {
        Self {
            client: reqwest::Client::new(),
            search_endpoint,
            metadata_base,
            download_base,
        }
    }

    async fn metadata(&self, identifier: &str) -> Result<ItemMetadata> {
        if !safe_identifier(identifier) {
            return Err(BackendError::Provider(
                "invalid Internet Archive identifier".into(),
            ));
        }
        self.client
            .get(format!(
                "{}/{identifier}",
                self.metadata_base.trim_end_matches('/')
            ))
            .send()
            .await?
            .error_for_status()?
            .json::<ItemMetadata>()
            .await
            .map_err(Into::into)
    }
}

#[async_trait]
impl Provider for InternetArchiveProvider {
    fn id(&self) -> ProviderId {
        ProviderId::InternetArchive
    }

    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            search: true,
            streaming: true,
            requires_authentication: false,
            requires_subscription: false,
            experimental: false,
        }
    }

    async fn search(&self, query: &SearchQuery) -> Result<SearchResults> {
        let text = query.text.trim();
        if text.is_empty() {
            return Ok(SearchResults::default());
        }
        let terms = text
            .split_whitespace()
            .map(lucene_quote)
            .collect::<Vec<_>>()
            .join(" AND ");
        let q = format!("mediatype:audio AND (title:({terms}) OR creator:({terms}))");
        let limit = query.limit.clamp(1, SEARCH_PAGE_SIZE);
        let mut results = SearchResults::default();
        for page in 1..=MAX_SEARCH_PAGES {
            let rows = SEARCH_PAGE_SIZE.to_string();
            let page_number = page.to_string();
            let response: AdvancedSearchResponse = self
                .client
                .get(&self.search_endpoint)
                .query(&[
                    ("q", q.as_str()),
                    ("fl[]", "identifier"),
                    ("fl[]", "title"),
                    ("fl[]", "creator"),
                    ("fl[]", "licenseurl"),
                    ("fl[]", "mediatype"),
                    ("fl[]", "runtime"),
                    ("rows", rows.as_str()),
                    ("page", page_number.as_str()),
                    ("output", "json"),
                ])
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            let total = response.response.num_found;
            let docs = response.response.docs;
            let page_len = docs.len();
            for item in docs {
                if item.mediatype.as_deref() != Some("audio")
                    || !open_license(item.licenseurl.as_deref().unwrap_or_default())
                {
                    continue;
                }
                let (Some(identifier), Some(title)) = (item.identifier, item.title) else {
                    continue;
                };
                if !safe_identifier(&identifier) {
                    continue;
                }
                let artists = item
                    .creator
                    .into_iter()
                    .flatten()
                    .flat_map(split_creators)
                    .collect();
                let duration = item.runtime.as_ref().and_then(parse_runtime_value);
                results.tracks.push(Track {
                    provider: ProviderId::InternetArchive,
                    id: identifier,
                    title,
                    artists,
                    album: None,
                    isrc: None,
                    duration,
                    format: None,
                    license_url: item.licenseurl,
                });
                if results.tracks.len() == limit {
                    break;
                }
            }
            if results.tracks.len() == limit
                || page_len < SEARCH_PAGE_SIZE
                || page * SEARCH_PAGE_SIZE >= total
            {
                break;
            }
        }
        Ok(results)
    }

    async fn resolve(&self, track: &Track, _quality: AudioQuality) -> Result<StreamDescriptor> {
        if track.provider != ProviderId::InternetArchive {
            return Err(BackendError::Provider(
                "track belongs to another provider".into(),
            ));
        }
        let metadata = self.metadata(&track.id).await?;
        let license = metadata
            .metadata
            .licenseurl
            .as_deref()
            .or(track.license_url.as_deref())
            .unwrap_or_default();
        if !open_license(license) {
            return Err(BackendError::Unavailable(
                "item has no recognized open license".into(),
            ));
        }
        let mut candidates: Vec<_> = metadata
            .files
            .into_iter()
            .filter(|file| file.source.as_deref() == Some("original"))
            .filter(|file| audio_format(&file.name).is_some())
            .filter(|file| file.private.as_deref() != Some("true"))
            .collect();
        candidates.sort_by_key(|file| quality_rank(&file.name));
        let file = candidates
            .into_iter()
            .next()
            .ok_or_else(|| BackendError::Unavailable("no playable original audio file".into()))?;
        let encoded_id = urlencoding_encode(&track.id);
        let encoded_name = urlencoding_encode(&file.name);
        Ok(StreamDescriptor {
            url: format!(
                "{}/{encoded_id}/{encoded_name}",
                self.download_base.trim_end_matches('/')
            ),
            headers: Vec::new(),
            format: audio_format(&file.name),
            advertised_quality: Some(format!("Internet Archive original; license: {license}")),
            content_length_bytes: file.size.as_deref().and_then(|size| size.parse().ok()),
        })
    }
}

#[derive(Deserialize)]
struct AdvancedSearchResponse {
    response: SearchResponse,
}
#[derive(Deserialize)]
struct SearchResponse {
    docs: Vec<SearchItem>,
    #[serde(default, rename = "numFound")]
    num_found: usize,
}
#[derive(Deserialize)]
struct SearchItem {
    identifier: Option<String>,
    title: Option<String>,
    #[serde(default, deserialize_with = "string_or_list")]
    creator: Option<Vec<String>>,
    licenseurl: Option<String>,
    mediatype: Option<String>,
    runtime: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct ItemMetadata {
    metadata: ItemMetadataRecord,
    #[serde(default)]
    files: Vec<ItemFile>,
}
#[derive(Deserialize)]
struct ItemMetadataRecord {
    licenseurl: Option<String>,
}
#[derive(Deserialize)]
struct ItemFile {
    name: String,
    source: Option<String>,
    private: Option<String>,
    size: Option<String>,
}

fn string_or_list<'de, D>(deserializer: D) -> std::result::Result<Option<Vec<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.map(|value| match value {
        serde_json::Value::String(text) => vec![text],
        serde_json::Value::Array(items) => items
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }))
}

fn split_creators(value: String) -> Vec<String> {
    value
        .split(';')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn safe_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn lucene_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Restrict playback to standard licenses that allow redistribution/use;
/// NC/ND licenses and unknown declarations remain unavailable by design.
fn open_license(value: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(value) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") || url.host_str() != Some("creativecommons.org") {
        return false;
    }
    let segments = url
        .path_segments()
        .map(|segments| {
            segments
                .filter(|segment| !segment.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    match segments.as_slice() {
        ["publicdomain", "zero", "1.0"] | ["publicdomain", "mark", "1.0"] => true,
        ["licenses", license, version] if matches!(*license, "by" | "by-sa") => {
            matches!(*version, "1.0" | "2.0" | "2.5" | "3.0" | "4.0")
        }
        _ => false,
    }
}

fn parse_runtime(value: &str) -> Option<Duration> {
    let seconds: f64 = value.trim().parse().ok()?;
    (seconds.is_finite() && (0.0..86_400.0).contains(&seconds))
        .then(|| Duration::from_secs_f64(seconds))
}

fn parse_runtime_value(value: &serde_json::Value) -> Option<Duration> {
    if let Some(text) = value.as_str() {
        return parse_runtime(text);
    }
    parse_runtime(&value.as_f64()?.to_string())
}

fn audio_format(filename: &str) -> Option<AudioFormat> {
    let ext = filename.rsplit_once('.')?.1.to_ascii_lowercase();
    let codec = match ext.as_str() {
        "flac" => "flac",
        "wav" | "wave" => "pcm",
        "aiff" | "aif" => "pcm",
        "m4a" | "aac" => "aac",
        "ogg" => "vorbis",
        "mp3" => "mp3",
        _ => return None,
    };
    Some(AudioFormat {
        codec: codec.into(),
        sample_rate_hz: None,
        bit_depth: None,
        channels: None,
        bitrate_kbps: None,
    })
}

fn quality_rank(filename: &str) -> u8 {
    match filename
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("flac" | "wav" | "wave" | "aiff" | "aif") => 0,
        Some("m4a" | "aac" | "ogg") => 1,
        Some("mp3") => 2,
        _ => 3,
    }
}

fn urlencoding_encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Json, Router,
        body::Body,
        extract::{Path, State},
        http::StatusCode,
        response::Response,
        routing::get,
    };
    use futures_util::StreamExt;
    use std::io::Cursor;

    async fn search_response() -> Json<serde_json::Value> {
        Json(serde_json::json!({"response":{"docs":[
            {"identifier":"open-song","title":"Open song","creator":["Artist One","Artist Two"],"licenseurl":"https://creativecommons.org/licenses/by/4.0/","mediatype":"audio","runtime":"123.5"},
            {"identifier":"unclear-song","title":"Unclear song","creator":"Unknown","mediatype":"audio"},
            {"identifier":"book","title":"Not audio","mediatype":"texts","licenseurl":"https://creativecommons.org/licenses/by/4.0/"}
        ]}}))
    }

    async fn metadata(Path(identifier): Path<String>) -> Json<serde_json::Value> {
        assert_eq!(identifier, "open-song");
        Json(serde_json::json!({
            "metadata":{"licenseurl":"https://creativecommons.org/licenses/by/4.0/"},
            "files":[
                {"name":"cover.jpg","source":"original"},
                {"name":"audio.mp3","source":"derivative"},
                {"name":"original song.flac","source":"original","private":"false"}
            ]
        }))
    }

    fn audio_fixture() -> bytes::Bytes {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 44_100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut cursor = Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(&mut cursor, spec).unwrap();
        for _ in 0..512 {
            writer.write_sample(8192_i16).unwrap();
        }
        writer.finalize().unwrap();
        bytes::Bytes::from(cursor.into_inner())
    }

    async fn audio_file(
        State(audio): State<bytes::Bytes>,
        Path((_identifier, _filename)): Path<(String, String)>,
    ) -> Response {
        Response::builder()
            .status(StatusCode::OK)
            .header("content-length", audio.len())
            .body(Body::from(audio))
            .unwrap()
    }

    async fn test_provider() -> (InternetArchiveProvider, tokio::task::JoinHandle<()>, String) {
        let audio = audio_fixture();
        let app = Router::new()
            .route("/search", get(search_response))
            .route("/metadata/{identifier}", get(metadata))
            .route("/download/{identifier}/{filename}", get(audio_file))
            .with_state(audio);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let base = format!("http://{addr}");
        (
            InternetArchiveProvider::with_endpoints(
                format!("{base}/search"),
                format!("{base}/metadata"),
                format!("{base}/download"),
            ),
            server,
            base,
        )
    }

    #[tokio::test]
    async fn search_filters_unlicensed_and_non_audio_items() {
        let (provider, server, _) = test_provider().await;
        let results = provider
            .search(&SearchQuery::new("Open song"))
            .await
            .unwrap();
        assert_eq!(results.tracks.len(), 1);
        let track = &results.tracks[0];
        assert_eq!(track.id, "open-song");
        assert_eq!(track.artists, ["Artist One", "Artist Two"]);
        assert_eq!(track.duration, Some(Duration::from_millis(123_500)));
        assert!(
            track
                .license_url
                .as_deref()
                .unwrap()
                .contains("licenses/by/")
        );
        server.abort();
    }

    #[tokio::test]
    async fn resolves_only_original_audio_with_declared_open_license() {
        let (provider, server, base) = test_provider().await;
        let track = Track {
            provider: ProviderId::InternetArchive,
            id: "open-song".into(),
            title: "Open song".into(),
            artists: vec!["Artist One".into()],
            album: None,
            isrc: None,
            duration: None,
            format: None,
            license_url: Some("https://creativecommons.org/licenses/by/4.0/".into()),
        };
        let stream = provider
            .resolve(&track, AudioQuality::Original)
            .await
            .unwrap();
        assert_eq!(
            stream.url,
            format!("{base}/download/open-song/original%20song.flac")
        );
        assert_eq!(stream.format.unwrap().codec, "flac");
        server.abort();
    }

    #[tokio::test]
    #[ignore = "live check uses Internet Archive's public API"]
    async fn live_internet_archive_search() {
        let provider = InternetArchiveProvider::new().unwrap();
        let results = provider
            .search(&SearchQuery::new("Moby Dick"))
            .await
            .unwrap();
        assert!(
            !results.tracks.is_empty(),
            "expected at least one open-licensed audio result"
        );
        assert!(
            results
                .tracks
                .iter()
                .all(|track| track.license_url.as_deref().is_some_and(open_license))
        );
        let client = crate::StreamingClient::new().unwrap();
        let mut decoded_playable_result = false;
        for track in &results.tracks {
            let Ok(descriptor) = provider.resolve(track, AudioQuality::Original).await else {
                continue;
            };
            let Ok(mut audio) = client.open(&descriptor, None).await else {
                continue;
            };
            let Some(Ok(first_chunk)) = audio.next().await else {
                continue;
            };
            if first_chunk.is_empty() {
                continue;
            }
            let decoded = tokio::task::spawn_blocking(move || {
                crate::decode_stream(&descriptor)
                    .map(|decoder| decoder.take(256).collect::<Vec<_>>())
                    .unwrap_or_default()
            })
            .await
            .unwrap();
            if decoded.len() == 256 {
                decoded_playable_result = true;
                break;
            }
        }
        assert!(
            decoded_playable_result,
            "expected at least one live result to resolve, stream and decode"
        );
    }

    #[tokio::test]
    async fn end_to_end_search_resolve_and_stream() {
        let (provider, server, _) = test_provider().await;
        let results = provider
            .search(&SearchQuery::new("Open song"))
            .await
            .unwrap();
        let track = results.tracks.first().unwrap();
        let descriptor = provider
            .resolve(track, AudioQuality::Original)
            .await
            .unwrap();
        let client = crate::StreamingClient::new().unwrap();
        let mut body = client.open(&descriptor, None).await.unwrap();
        let mut streamed = Vec::new();
        while let Some(chunk) = body.next().await {
            streamed.extend_from_slice(&chunk.unwrap());
        }
        assert_eq!(streamed.as_slice(), audio_fixture().as_ref());

        let decoded = tokio::task::spawn_blocking(move || {
            crate::decode_stream(&descriptor)
                .map(|decoder| decoder.take(16).collect::<Vec<_>>())
                .map_err(|error| error.to_string())
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(decoded.len(), 16);
        assert!(decoded.iter().all(|sample| (*sample - 0.25).abs() < 0.01));
        server.abort();
    }

    #[test]
    fn only_recognized_open_licenses_are_playable() {
        assert!(open_license("https://creativecommons.org/licenses/by/4.0/"));
        assert!(open_license(
            "https://creativecommons.org/publicdomain/zero/1.0/"
        ));
        assert!(!open_license(
            "https://creativecommons.org/licenses/by-nc/4.0/"
        ));
        assert!(!open_license(
            "https://evil.example/creativecommons.org/licenses/by/4.0/"
        ));
        assert!(open_license("http://creativecommons.org/licenses/by/4.0/"));
        assert!(!open_license(""));
    }

    #[test]
    fn rejects_path_injection_and_encodes_file_names() {
        assert!(!safe_identifier("../private"));
        assert!(safe_identifier("demo_item-01"));
        assert_eq!(urlencoding_encode("live set.flac"), "live%20set.flac");
    }

    #[test]
    fn parses_runtime_and_detects_audio_formats() {
        assert_eq!(parse_runtime("123.5"), Some(Duration::from_millis(123_500)));
        assert_eq!(parse_runtime("NaN"), None);
        assert_eq!(audio_format("track.FLAC").unwrap().codec, "flac");
        assert!(audio_format("cover.jpg").is_none());
    }
}
