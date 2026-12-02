//! Provedores remotos como o app os enxerga: o trait [`Catalog`] e o registro [`Providers`].
//!
//! O `kazzu_core::Provider` só tem busca, stream, biblioteca e faixas; a UI do Kazzu também precisa de feed de
//! Início, Explorar, sugestões, página de artista, rádio e curtidas. [`Catalog`] é essa superfície, **síncrona**
//! (roda nas threads de trabalho, nunca na da UI) e pequena o bastante para ser substituída por um falso nos
//! testes (sem rede). [`YtmCatalog`] é a implementação do YouTube Music (`kazzu-ytm`), ativa por padrão.
//!
//! Nenhum método aqui é chamado sem uma ação do usuário ou a abertura do Início (nada de telemetria).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use kazzu_core::{Album, ProviderKind, StreamQuality, StreamSource, Track, TrackId};
use kazzu_ytm::{AlbumPage, ArtistPage, BrowseRef, Category, Config, Discover, Item, PlaylistPage, Radio, SearchFilter, Shelf, ShelfPage, Suggestions, YtMusic};

pub use kazzu_ytm::{ErrorKind, YtmError};

pub type CatResult<T> = Result<T, YtmError>;

/// Uma faixa pronta para o motor: fonte de áudio, faixa completada (duração/formato) e selo de qualidade.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub source: StreamSource,
    pub track: Track,
    /// "OPUS 160 kbps".
    pub quality_label: String,
}

/// O que a tela Explorar mostra.
#[derive(Debug, Clone, Default)]
pub struct ExploreFeed {
    pub new_releases: Vec<Shelf>,
    pub charts: Vec<Shelf>,
    pub categories: Vec<Category>,
}

pub(crate) fn install_resolver(
    engine: kazzu_audio::EngineBuilder,
    catalog: Arc<dyn Catalog>,
    quality: Arc<AtomicI32>,
) -> kazzu_audio::EngineBuilder {
    engine.resolve_streams(move |track| {
        let quality = crate::config::StreamQualityPref::from_index(quality.load(Ordering::Relaxed));
        catalog.resolve(track, quality.to_core()).map(|resolved| resolved.source).map_err(|error| {
            if error.is_retryable() || crate::ytm_vm::is_offline(error.kind()) {
                kazzu_core::Error::Network(error.to_string())
            } else {
                kazzu_core::Error::other(error.to_string())
            }
        })
    })
}

pub trait Catalog: Send + Sync {
    fn kind(&self) -> ProviderKind;

    /// Feed do Início já em cache (sem rede), se houver.
    fn peek_home(&self) -> Option<Vec<Shelf>>;
    fn discover(&self) -> CatResult<Discover>;
    fn explore(&self) -> CatResult<ExploreFeed>;
    fn browse(&self, target: &BrowseRef) -> CatResult<ShelfPage>;
    fn search(&self, text: &str, filter: Option<SearchFilter>, limit: usize) -> CatResult<Vec<Item>>;
    fn suggestions(&self, prefix: &str) -> CatResult<Suggestions>;
    fn album(&self, id: &str) -> CatResult<AlbumPage>;
    fn artist(&self, id: &str) -> CatResult<ArtistPage>;
    fn playlist(&self, id: &str) -> CatResult<PlaylistPage>;
    fn radio(&self, video_id: &str) -> CatResult<Radio>;
    fn lyrics(&self, _video_id: &str) -> CatResult<Option<kazzu_ytm::Lyrics>> { Ok(None) }
    fn radio_continuation(&self, radio: &Radio) -> CatResult<Radio>;

    /// Abre a faixa para o motor (pode demorar: rede). Nunca chamar na thread de UI.
    fn resolve(&self, track: &Track, quality: StreamQuality) -> CatResult<Resolved>;
    /// Esquece a URL guardada (expirou ou a rede mudou) para o próximo `resolve` pedir outra.
    fn invalidate(&self, track: &Track);

    // Biblioteca deste provedor, guardada no aparelho (sem conta).
    fn liked(&self) -> Vec<Track>;
    fn like(&self, track: &Track) -> CatResult<()>;
    fn unlike(&self, id: &TrackId) -> CatResult<bool>;
    fn saved_albums(&self) -> Vec<Album>;
    fn save_album(&self, album: &Album) -> CatResult<()>;
    fn remove_album(&self, id: &str) -> CatResult<bool>;
}

/// Registro dos provedores remotos ativos. O local (arquivos) é o `Store` da biblioteca, não passa por aqui.
#[derive(Clone, Default)]
pub struct Providers {
    remote: HashMap<ProviderKind, Arc<dyn Catalog>>,
    default_remote: Option<ProviderKind>,
}

impl Providers {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra um provedor; o primeiro registrado vira o padrão.
    pub fn with(mut self, catalog: Arc<dyn Catalog>) -> Self {
        let kind = catalog.kind();
        self.default_remote.get_or_insert(kind);
        self.remote.insert(kind, catalog);
        self
    }

    pub fn get(&self, kind: ProviderKind) -> Option<&Arc<dyn Catalog>> {
        self.remote.get(&kind)
    }

    /// O provedor remoto padrão (YouTube Music): já ativo, sem login.
    pub fn default_remote(&self) -> Option<&Arc<dyn Catalog>> {
        self.default_remote.and_then(|k| self.remote.get(&k))
    }
}

// ---------------------------------------------------------------------------------------------
// YouTube Music
// ---------------------------------------------------------------------------------------------

struct BackendResolver {
    rt: tokio::runtime::Runtime,
    registry: kazzu_backend::ProviderRegistry,
}

impl BackendResolver {
    fn open() -> std::result::Result<Self, String> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| format!("falha ao iniciar runtime do backend: {e}"))?;
        let registry = rt
            .block_on(async {
                let mut registry = kazzu_backend::ProviderRegistry::with_public_streams()?;
                if let Ok(url) = std::env::var("KAZZU_TIDAL_GATEWAY_URL")
                    && !url.trim().is_empty()
                {
                    registry.register_tidal_hifi_gateway(&url)?;
                }
                if let Ok(key) = std::env::var("MUZO_DATA_API_KEY")
                    && !key.trim().is_empty()
                {
                    registry.register(Arc::new(kazzu_backend::MuzoDataProvider::new(key)?));
                }
                if let (Ok(base), Ok(key)) = (
                    std::env::var("KAZZU_QOBUZ_MIRROR_URL"),
                    std::env::var("KAZZU_QOBUZ_MIRROR_KEY"),
                ) && !base.trim().is_empty()
                    && !key.trim().is_empty()
                {
                    registry.register(Arc::new(kazzu_backend::QobuzMirrorProvider::new(base, key)?));
                }
                Ok::<_, kazzu_backend::BackendError>(registry)
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { rt, registry })
    }

    fn resolve(&self, track: &Track, video_id: &str, quality: StreamQuality) -> CatResult<Resolved> {
        let backend_track = kazzu_backend::Track {
            provider: kazzu_backend::ProviderId::YouTubeMusic,
            id: video_id.to_owned(),
            title: track.title.clone(),
            artists: track.artists.iter().map(|a| a.name.clone()).collect(),
            album: track.album.as_ref().map(|a| a.title.clone()),
            isrc: None,
            duration: track.duration,
            format: None,
            license_url: None,
        };
        let backend_quality = match quality {
            StreamQuality::Original => kazzu_backend::AudioQuality::Original,
            StreamQuality::Lossless => kazzu_backend::AudioQuality::Lossless,
            StreamQuality::High => kazzu_backend::AudioQuality::High,
            StreamQuality::Low => kazzu_backend::AudioQuality::Low,
        };
        let (source_track, descriptor) = self.rt.block_on(async {
            let lookup = self.registry.sources_for(&backend_track).await;
            if lookup.sources.is_empty() {
                let detail = lookup
                    .failures
                    .into_iter()
                    .map(|f| format!("{:?}: {}", f.provider, f.message))
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(if detail.is_empty() {
                    YtmError::NotFound(
                        "nenhuma fonte equivalente encontrada nos provedores do backend".into(),
                    )
                } else {
                    YtmError::NotFound(format!(
                        "nenhuma fonte equivalente encontrada ({detail})"
                    ))
                });
            }
            let mut last_err = None;
            for candidate in &lookup.sources {
                match self
                    .registry
                    .resolve_with_fallback(
                        &backend_track,
                        std::slice::from_ref(candidate),
                        backend_quality.clone(),
                    )
                    .await
                {
                    Ok(desc) => return Ok((candidate.clone(), desc)),
                    Err(err) => last_err = Some(err),
                }
            }
            Err(YtmError::NotFound(
                last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "nenhuma fonte equivalente pôde ser resolvida".into()),
            ))
        })?;

        let format = descriptor.format.as_ref().map(map_audio_format);
        let mut out_track = track.clone();
        if let Some(fmt) = format.clone() {
            out_track.format = Some(fmt);
        }
        let fmt_label = format
            .as_ref()
            .map(crate::format::quality_label)
            .or_else(|| descriptor.advertised_quality.clone())
            .unwrap_or_default();
        let quality_label = if fmt_label.is_empty() {
            format!("{:?}", source_track.provider)
        } else {
            format!("{:?} · {fmt_label}", source_track.provider)
        };

        Ok(Resolved {
            source: StreamSource::Url {
                url: descriptor.url,
                headers: descriptor.headers,
                format,
            },
            track: out_track,
            quality_label,
        })
    }
}

fn map_audio_format(fmt: &kazzu_backend::AudioFormat) -> kazzu_core::AudioFormat {
    let codec = match fmt.codec.to_ascii_lowercase().as_str() {
        "flac" => kazzu_core::Codec::Flac,
        "alac" => kazzu_core::Codec::Alac,
        "pcm" | "wav" | "aiff" => kazzu_core::Codec::Pcm,
        "mp3" => kazzu_core::Codec::Mp3,
        "aac" | "m4a" | "mp4" => kazzu_core::Codec::Aac,
        "vorbis" | "ogg" => kazzu_core::Codec::Vorbis,
        "opus" => kazzu_core::Codec::Opus,
        other => kazzu_core::Codec::Other(other.to_owned()),
    };
    kazzu_core::AudioFormat {
        codec,
        sample_rate: fmt.sample_rate_hz,
        bit_depth: fmt.bit_depth,
        channels: fmt.channels,
        bitrate_kbps: fmt.bitrate_kbps,
    }
}

pub struct YtmCatalog {
    yt: YtMusic,
    backend: BackendResolver,
}

impl YtmCatalog {
    /// Cache de metadados e biblioteca (curtidas) ficam em `data_dir`; o idioma vem do sistema.
    pub fn open(data_dir: &Path) -> CatResult<Self> {
        let backend = BackendResolver::open().map_err(YtmError::NotFound)?;
        Ok(Self {
            yt: YtMusic::new(Config::with_data_dir(data_dir))?,
            backend,
        })
    }

    /// Keep the provider's persistent library separate from disposable metadata.
    pub fn open_with_cache(data_dir: &Path, cache_dir: &Path) -> CatResult<Self> {
        let mut config = Config::with_data_dir(data_dir);
        config.cache_dir = Some(cache_dir.join("ytm"));
        let backend = BackendResolver::open().map_err(YtmError::NotFound)?;
        Ok(Self {
            yt: YtMusic::new(config)?,
            backend,
        })
    }
}

impl Catalog for YtmCatalog {
    fn lyrics(&self, video_id: &str) -> CatResult<Option<kazzu_ytm::Lyrics>> {
        self.yt.client().lyrics(video_id)
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::YtMusic
    }

    fn peek_home(&self) -> Option<Vec<Shelf>> {
        self.yt.client().peek_home().map(|p| p.shelves)
    }

    fn discover(&self) -> CatResult<Discover> {
        self.yt.client().discover()
    }

    fn explore(&self) -> CatResult<ExploreFeed> {
        let c = self.yt.client();
        let releases = c.new_releases();
        let charts = c.charts(None);
        let categories = c.categories();
        if let (Err(e), Err(_), Err(_)) = (&releases, &charts, &categories) {
            return Err(e.clone());
        }
        Ok(ExploreFeed {
            new_releases: releases.map(|p| p.shelves).unwrap_or_default(),
            charts: charts.map(|p| p.shelves).unwrap_or_default(),
            categories: categories.unwrap_or_default(),
        })
    }

    fn browse(&self, target: &BrowseRef) -> CatResult<ShelfPage> {
        self.yt.client().browse(target)
    }

    fn search(&self, text: &str, filter: Option<SearchFilter>, limit: usize) -> CatResult<Vec<Item>> {
        self.yt.client().search_items(text, filter, limit)
    }

    fn suggestions(&self, prefix: &str) -> CatResult<Suggestions> {
        self.yt.client().suggestions(prefix)
    }

    fn album(&self, id: &str) -> CatResult<AlbumPage> {
        self.yt.client().album(id)
    }

    fn artist(&self, id: &str) -> CatResult<ArtistPage> {
        self.yt.client().artist(id)
    }

    fn playlist(&self, id: &str) -> CatResult<PlaylistPage> {
        self.yt.client().playlist(id)
    }

    fn radio(&self, video_id: &str) -> CatResult<Radio> {
        self.yt.client().radio(video_id)
    }

    fn radio_continuation(&self, radio: &Radio) -> CatResult<Radio> {
        self.yt.client().radio_continuation(radio)
    }

    fn resolve(&self, track: &Track, quality: StreamQuality) -> CatResult<Resolved> {
        let id = kazzu_ytm::video_id_of(track).map_err(|e| YtmError::NotFound(e.to_string()))?;
        if let Ok(resolved) = self.backend.resolve(track, id, quality) {
            return Ok(resolved);
        }
        let stream = self.yt.client().resolve(id, quality)?;
        let mut track = track.clone();
        stream.fill_track(&mut track);
        Ok(Resolved {
            source: stream.to_stream_source(),
            quality_label: crate::format::quality_label(&stream.format),
            track,
        })
    }

    fn invalidate(&self, track: &Track) {
        if let Ok(id) = kazzu_ytm::video_id_of(track) {
            self.yt.invalidate_stream(id);
        }
    }

    fn liked(&self) -> Vec<Track> {
        self.yt.library_store().liked()
    }

    fn like(&self, track: &Track) -> CatResult<()> {
        self.yt.library_store().like(track)
    }

    fn unlike(&self, id: &TrackId) -> CatResult<bool> {
        self.yt.library_store().unlike(id)
    }

    fn saved_albums(&self) -> Vec<Album> {
        self.yt.library_store().snapshot().albums
    }

    fn save_album(&self, album: &Album) -> CatResult<()> {
        self.yt.library_store().save_album(album)
    }

    fn remove_album(&self, id: &str) -> CatResult<bool> {
        self.yt.library_store().remove_album(&kazzu_core::AlbumId::new(id))
    }
}
