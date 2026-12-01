//! Optional control client for a locally installed Spotify Soloist process.
//!
//! Soloist renders Spotify audio itself. This module only controls that local
//! player and observes its metadata/events; it does not expose a Kazzu
//! [`crate::StreamDescriptor`] and cannot feed Soloist audio into Kazzu's own
//! decoder/output pipeline. Spotify catalog search remains the responsibility
//! of the app's YouTube Music catalog integration.
//!
//! The Soloist WebSocket API has no client authentication, TLS, or origin
//! checks. For that reason, this client only accepts a loopback socket address.
//! The Soloist `--api-key` is for configuring the external Soloist process; it
//! is not a WebSocket credential and is intentionally neither stored nor sent
//! by this client.

use std::net::SocketAddr;

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

use crate::{BackendError, Result};

/// Address of the WebSocket API enabled by `soloist --ws`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoloistConfig {
    address: SocketAddr,
}

impl SoloistConfig {
    /// Create a config for a local Soloist WebSocket listener.
    ///
    /// Soloist has no WebSocket authentication, so remote addresses are
    /// rejected even if the caller trusts that host.
    pub fn new(address: SocketAddr) -> Result<Self> {
        if !address.ip().is_loopback() {
            return Err(BackendError::Provider(
                "Spotify Soloist control must use a loopback address".into(),
            ));
        }
        if address.port() == 0 {
            return Err(BackendError::Provider(
                "Spotify Soloist WebSocket port must be resolved before connecting".into(),
            ));
        }
        Ok(Self { address })
    }

    pub fn address(self) -> SocketAddr {
        self.address
    }
}

/// A JSON entity carried by Soloist playback and queue events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoloistEntity {
    #[serde(default)]
    pub uri: String,
    #[serde(default)]
    pub entity_type: String,
    #[serde(default)]
    pub decorations: EntityDecorations,
    #[serde(default)]
    pub parent: Option<Box<RelatedEntity>>,
    #[serde(default)]
    pub creators: Vec<RelatedEntity>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityDecorations {
    #[serde(default)]
    pub identity: Option<EntityIdentity>,
    #[serde(default)]
    pub visual_identity: Option<VisualIdentity>,
    #[serde(default)]
    pub playback: Option<EntityPlayback>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityIdentity {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisualIdentity {
    #[serde(default)]
    pub cover: Vec<CoverImage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverImage {
    pub url: String,
    #[serde(default)]
    pub size: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityPlayback {
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub content_ratings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelatedEntity {
    pub entity: Box<SoloistEntity>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackPosition {
    #[serde(default)]
    pub position_ms: u64,
    #[serde(default)]
    pub timestamp_ms: u64,
    #[serde(default = "default_speed")]
    pub speed: f64,
}

fn default_speed() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueEntry {
    #[serde(default)]
    pub uid: String,
    #[serde(default)]
    pub source: String,
    pub item: SoloistEntity,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaybackOptions {
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat: Option<String>,
    #[serde(default)]
    pub playback_speed: Option<f64>,
    #[serde(default)]
    pub modes: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlaybackState {
    pub status: PlaybackStatus,
    #[serde(default)]
    pub item: Option<SoloistEntity>,
    #[serde(default)]
    pub context: Option<SoloistEntity>,
    #[serde(default)]
    pub position: Option<PlaybackPosition>,
    #[serde(default)]
    pub volume: Option<u8>,
    #[serde(default)]
    pub is_active: bool,
    #[serde(default)]
    pub options: PlaybackOptions,
    #[serde(default)]
    pub available_actions: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaybackStatus {
    Idle,
    Playing,
    Paused,
    Buffering,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueState {
    #[serde(default)]
    pub previous: Vec<QueueEntry>,
    #[serde(default)]
    pub upcoming: Vec<QueueEntry>,
}

/// Typed observations from the documented Soloist WebSocket API.
#[derive(Debug, Clone, PartialEq)]
pub enum SoloistEvent {
    AuthState {
        logged_in: bool,
        is_active: bool,
        device_name: Option<String>,
    },
    PlaybackState(Box<PlaybackState>),
    TrackChanged {
        item: Option<SoloistEntity>,
    },
    PlaybackChanged {
        status: PlaybackStatus,
    },
    PositionSync {
        position: PlaybackPosition,
    },
    QueueChanged(QueueState),
    VolumeChanged {
        volume: u8,
    },
    DeviceChanged {
        is_active: bool,
        device_name: Option<String>,
    },
    ContextChanged {
        context: Option<SoloistEntity>,
    },
    OptionsChanged {
        options: PlaybackOptions,
    },
    CommandResult {
        command: String,
    },
    Error {
        message: String,
    },
    Other {
        event_type: String,
        payload: Value,
    },
}

impl SoloistEvent {
    fn parse(value: Value) -> Result<Self> {
        let event_type = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| BackendError::Provider("Soloist event has no type".into()))?;
        let parsed = match event_type {
            "auth_state" => Self::AuthState {
                logged_in: field(&value, "logged_in")?,
                is_active: field(&value, "is_active").unwrap_or(false),
                device_name: optional_field(&value, "device_name"),
            },
            "playback_state" => Self::PlaybackState(Box::new(from_value(value)?)),
            "track_changed" => Self::TrackChanged {
                item: optional_field(&value, "item"),
            },
            "playback_changed" => Self::PlaybackChanged {
                status: field(&value, "status")?,
            },
            "position_sync" => Self::PositionSync {
                position: field(&value, "position")?,
            },
            "queue_changed" => Self::QueueChanged(from_value(value)?),
            "volume_changed" => Self::VolumeChanged {
                volume: field(&value, "volume")?,
            },
            "device_changed" => Self::DeviceChanged {
                is_active: field(&value, "is_active")?,
                device_name: optional_field(&value, "device_name"),
            },
            "context_changed" => Self::ContextChanged {
                context: optional_field(&value, "context"),
            },
            "options_changed" => Self::OptionsChanged {
                options: field(&value, "options")?,
            },
            "command_result" => Self::CommandResult {
                command: field(&value, "command")?,
            },
            "error" => Self::Error {
                message: field(&value, "message")?,
            },
            _ => Self::Other {
                event_type: event_type.to_owned(),
                payload: value,
            },
        };
        Ok(parsed)
    }
}

fn field<T: for<'de> Deserialize<'de>>(value: &Value, name: &str) -> Result<T> {
    serde_json::from_value(
        value
            .get(name)
            .cloned()
            .ok_or_else(|| BackendError::Provider(format!("Soloist event missing {name}")))?,
    )
    .map_err(|error| BackendError::Provider(format!("invalid Soloist {name}: {error}")))
}

fn optional_field<T: for<'de> Deserialize<'de>>(value: &Value, name: &str) -> Option<T> {
    value
        .get(name)
        .filter(|value| !value.is_null())
        .cloned()
        .and_then(|value| serde_json::from_value(value).ok())
}

fn from_value<T: for<'de> Deserialize<'de>>(value: Value) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|error| BackendError::Provider(format!("invalid Soloist event: {error}")))
}

/// An active WebSocket session with a local Spotify Soloist process.
pub struct SoloistConnection {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
}

impl SoloistConnection {
    /// Connect to a local Soloist process already started with `--ws`.
    pub async fn connect(config: SoloistConfig) -> Result<Self> {
        let url = format!("ws://{}", config.address);
        let (socket, _) = connect_async(url)
            .await
            .map_err(|error| BackendError::Unavailable(format!("Spotify Soloist: {error}")))?;
        Ok(Self { socket })
    }

    /// Read and decode the next Soloist event. Ping/pong frames are handled
    /// while waiting; a closed socket is reported as unavailable.
    pub async fn next_event(&mut self) -> Result<SoloistEvent> {
        loop {
            match self.socket.next().await {
                Some(Ok(Message::Text(text))) => {
                    let value: Value = serde_json::from_str(text.as_ref()).map_err(|error| {
                        BackendError::Provider(format!("invalid Soloist JSON event: {error}"))
                    })?;
                    return SoloistEvent::parse(value);
                }
                Some(Ok(Message::Ping(data))) => self
                    .socket
                    .send(Message::Pong(data))
                    .await
                    .map_err(ws_error)?,
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) | None => {
                    return Err(BackendError::Unavailable(
                        "Spotify Soloist WebSocket closed".into(),
                    ));
                }
                Some(Ok(_)) => {}
                Some(Err(error)) => return Err(ws_error(error)),
            }
        }
    }

    pub async fn get_auth_state(&mut self) -> Result<()> {
        self.command("get_auth_state", Value::Null).await
    }

    pub async fn get_state(&mut self) -> Result<()> {
        self.command("get_state", Value::Null).await
    }

    pub async fn get_queue(&mut self, limit: Option<usize>) -> Result<()> {
        if let Some(limit) = limit {
            self.command("get_queue", json!({ "limit": limit })).await
        } else {
            self.command("get_queue", Value::Null).await
        }
    }

    pub async fn play(&mut self, uri: Option<&str>) -> Result<()> {
        let fields = match uri {
            Some(uri) => {
                validate_spotify_uri(uri, &["track", "album", "playlist", "episode"])?;
                json!({ "uri": uri })
            }
            None => Value::Null,
        };
        self.command("play", fields).await
    }

    pub async fn pause(&mut self) -> Result<()> {
        self.command("pause", Value::Null).await
    }

    pub async fn skip_next(&mut self) -> Result<()> {
        self.command("skip_next", Value::Null).await
    }

    pub async fn skip_previous(&mut self) -> Result<()> {
        self.command("skip_prev", Value::Null).await
    }

    pub async fn seek(&mut self, position_ms: u64) -> Result<()> {
        self.command("seek", json!({ "position_ms": position_ms }))
            .await
    }

    pub async fn set_volume(&mut self, volume: u8) -> Result<()> {
        if volume > 100 {
            return Err(BackendError::Provider(
                "Spotify Soloist volume must be in 0..=100".into(),
            ));
        }
        self.command("set_volume", json!({ "volume": volume }))
            .await
    }

    pub async fn set_shuffle(&mut self, enabled: bool) -> Result<()> {
        self.command("set_shuffle", json!({ "enabled": enabled }))
            .await
    }

    pub async fn add_to_queue(&mut self, track_uri: &str) -> Result<()> {
        validate_spotify_uri(track_uri, &["track"])?;
        self.command("add_to_queue", json!({ "uri": track_uri }))
            .await
    }

    pub async fn activate(&mut self) -> Result<()> {
        self.command("activate", Value::Null).await
    }

    pub async fn deactivate(&mut self) -> Result<()> {
        self.command("deactivate", Value::Null).await
    }

    async fn command(&mut self, command: &str, fields: Value) -> Result<()> {
        let mut message = json!({ "type": "command", "command": command });
        if let (Some(target), Some(fields)) = (message.as_object_mut(), fields.as_object()) {
            target.extend(fields.clone());
        }
        self.socket
            .send(Message::Text(message.to_string().into()))
            .await
            .map_err(ws_error)
    }
}

fn validate_spotify_uri(uri: &str, accepted_types: &[&str]) -> Result<()> {
    let mut pieces = uri.split(':');
    let valid = pieces.next() == Some("spotify")
        && pieces
            .next()
            .is_some_and(|entity_type| accepted_types.contains(&entity_type))
        && pieces.next().is_some_and(|id| {
            !id.is_empty() && id.len() <= 128 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
        && pieces.next().is_none();
    if !valid {
        return Err(BackendError::Provider(
            "invalid Spotify URI for this command".into(),
        ));
    }
    Ok(())
}

fn ws_error(error: tokio_tungstenite::tungstenite::Error) -> BackendError {
    BackendError::Unavailable(format!("Spotify Soloist WebSocket: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_tungstenite::accept_async;

    #[test]
    fn config_refuses_non_loopback_and_ephemeral_port() {
        let remote = "192.0.2.1:9090".parse().unwrap();
        assert!(SoloistConfig::new(remote).is_err());
        let unspecified_port = "127.0.0.1:0".parse().unwrap();
        assert!(SoloistConfig::new(unspecified_port).is_err());
    }

    #[test]
    fn uri_validator_accepts_only_expected_spotify_entity_types() {
        assert!(validate_spotify_uri("spotify:track:6rqhFgbbKwnb9MLmUQDhG6", &["track"]).is_ok());
        assert!(validate_spotify_uri("spotify:playlist:abc", &["track"]).is_err());
        assert!(validate_spotify_uri("https://spotify.example/track/id", &["track"]).is_err());
        assert!(validate_spotify_uri("spotify:track:bad/id", &["track"]).is_err());
    }

    #[test]
    fn parses_playback_event_and_metadata() {
        let event = SoloistEvent::parse(json!({
            "type": "playback_state",
            "status": "playing",
            "item": {
                "uri": "spotify:track:abc123",
                "entity_type": "track",
                "decorations": {
                    "identity": { "name": "Track Name" },
                    "visual_identity": { "cover": [{ "url": "https://img.test/c.jpg", "size": "large" }] },
                    "playback": { "duration_ms": 185000, "content_ratings": [] }
                }
            },
            "position": { "position_ms": 23000, "timestamp_ms": 1747654321000u64, "speed": 1.0 },
            "volume": 55,
            "is_active": true,
            "options": { "shuffle": false, "repeat": "off" },
            "available_actions": { "pause": {} }
        }))
        .unwrap();
        let SoloistEvent::PlaybackState(state) = event else {
            panic!("expected playback state");
        };
        assert_eq!(state.status, PlaybackStatus::Playing);
        assert_eq!(
            state
                .item
                .unwrap()
                .decorations
                .identity
                .unwrap()
                .name
                .as_deref(),
            Some("Track Name")
        );
        assert_eq!(state.position.unwrap().position_ms, 23000);
        assert!(state.available_actions.contains_key("pause"));
    }

    #[tokio::test]
    async fn local_websocket_receives_state_and_emits_control_command() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            socket
                .send(Message::Text(
                    json!({ "type": "auth_state", "logged_in": true, "is_active": true, "device_name": "Local" })
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
            let command = socket.next().await.unwrap().unwrap().into_text().unwrap();
            let command: Value = serde_json::from_str(command.as_ref()).unwrap();
            assert_eq!(command, json!({ "type": "command", "command": "pause" }));
            socket
                .send(Message::Text(
                    json!({ "type": "command_result", "command": "pause" })
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
        });

        let config = SoloistConfig::new(address).unwrap();
        let mut client = SoloistConnection::connect(config).await.unwrap();
        assert!(matches!(
            client.next_event().await.unwrap(),
            SoloistEvent::AuthState {
                logged_in: true,
                ..
            }
        ));
        client.pause().await.unwrap();
        assert!(
            matches!(client.next_event().await.unwrap(), SoloistEvent::CommandResult { command } if command == "pause")
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn refuses_invalid_control_arguments_before_sending() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = accept_async(stream).await.unwrap();
            let message = tokio::time::timeout(std::time::Duration::from_secs(1), socket.next())
                .await
                .expect("client should close after rejecting arguments");
            assert!(matches!(
                message,
                None | Some(Ok(Message::Close(_))) | Some(Err(_))
            ));
        });
        let mut client = SoloistConnection::connect(SoloistConfig::new(address).unwrap())
            .await
            .unwrap();
        assert!(client.set_volume(101).await.is_err());
        assert!(client.add_to_queue("spotify:album:abc").await.is_err());
        drop(client);
        server.await.unwrap();
    }
}
