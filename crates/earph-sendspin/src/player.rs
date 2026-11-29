// ABOUTME: Defines the supported PCM player wire formats after authenticated reassembly.
// ABOUTME: Leaves connection admission, clock ownership, and output effects to their owners.
use crate::{
    PlayerAudioFrame, ProtocolError, decode_player_audio_body,
    message::{Complete, Envelope, ReceiveStamp},
    timing::MAX_TIME_US,
};
use serde_json::{Value, json};
use std::fmt;

pub mod timeline;
pub use timeline::*;

pub const ROLE: &str = "player@v1";
pub const ARTWORK_ROLE: &str = "artwork@v1";

/// Paired playback roles, in hello preference order. Upstream controls require an explicit request.
pub fn supported_roles(controller: bool) -> &'static [&'static str] {
    if controller {
        &[
            ROLE,
            crate::controller::ROLE,
            crate::metadata::ROLE,
            ARTWORK_ROLE,
        ]
    } else {
        &[ROLE, crate::metadata::ROLE, ARTWORK_ROLE]
    }
}

pub const MAX_CHUNK_FRAMES: usize = 7200;
pub const MAX_CHUNK_WIRE_BYTES: usize = 13 + MAX_CHUNK_FRAMES * 6;
pub const MAX_OUTSTANDING_WIRE_BYTES: usize = 1048576;
pub const MAX_DECODED_FRAMES: usize = 262144;
pub const MAX_CHUNKS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerError {
    Malformed,
    NumericRange,
    Header(ProtocolError),
    UnsupportedFormat,
    IncompleteFrame,
    ChunkDuration,
    LocalBudget,
    BindingMismatch,
    InactiveStream,
    Overlap,
    CounterOverflow,
    UnknownChunk,
    ArrivalOrder,
    OutputDelayChanged,
    ServerTimeOrder,
}
impl fmt::Display for PlayerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sendspin player {self:?}")
    }
}
impl std::error::Error for PlayerError {}

/// Stereo little-endian PCM at 48 kHz. Each stream start declares its sample width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamFormat(u8);
impl StreamFormat {
    pub const PCM: Self = Self(16);
    pub const PCM24: Self = Self(24);

    pub const fn bytes_per_frame(self) -> usize {
        self.0 as usize / 8 * 2
    }
    pub fn to_value(self) -> Value {
        json!({"codec":"pcm","sample_rate":48000,"channels":2,"bit_depth":self.0})
    }
    fn parse(value: &Value) -> Result<Self, PlayerError> {
        let object = value.as_object().ok_or(PlayerError::Malformed)?;
        for field in ["codec", "sample_rate", "channels", "bit_depth"] {
            if !object.contains_key(field) {
                return Err(PlayerError::Malformed);
            }
        }
        if object.get("codec").and_then(Value::as_str) != Some("pcm")
            || object.get("sample_rate").and_then(Value::as_u64) != Some(48000)
            || object.get("channels").and_then(Value::as_u64) != Some(2)
            || object.contains_key("codec_header")
        {
            return Err(PlayerError::UnsupportedFormat);
        }
        match object.get("bit_depth").and_then(Value::as_u64) {
            Some(16) => Ok(Self::PCM),
            Some(24) => Ok(Self::PCM24),
            _ => Err(PlayerError::UnsupportedFormat),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerSupport {
    buffer_capacity: usize,
    only_format: Option<StreamFormat>,
}
impl PlayerSupport {
    pub fn new(buffer_capacity: usize) -> Result<Self, PlayerError> {
        if buffer_capacity == 0 || buffer_capacity > MAX_OUTSTANDING_WIRE_BYTES {
            return Err(PlayerError::LocalBudget);
        }
        Ok(Self {
            buffer_capacity,
            only_format: Some(StreamFormat::PCM),
        })
    }
    pub fn buffer_capacity(self) -> usize {
        self.buffer_capacity
    }
    /// Advertises the extra format only for a consumer that can render packed 24-bit PCM.
    pub fn with_pcm24(mut self) -> Self {
        self.only_format = None;
        self
    }
    /// Pins an immutable hello to the representation that its selected filter can process.
    pub fn only(mut self, format: StreamFormat) -> Self {
        self.only_format = Some(format);
        self
    }
    /// The first entry of the hello is the format prepared while awaiting the server.
    pub fn preferred_format(self) -> StreamFormat {
        self.only_format.unwrap_or(StreamFormat::PCM)
    }
    pub fn supports(self, format: StreamFormat) -> bool {
        self.only_format.is_none_or(|only| only == format)
    }
    pub fn to_value(self) -> Value {
        let formats: Vec<_> = [StreamFormat::PCM, StreamFormat::PCM24]
            .into_iter()
            .filter(|format| self.supports(*format))
            .map(StreamFormat::to_value)
            .collect();
        json!({"supported_formats":formats,"buffer_capacity":self.buffer_capacity})
    }
}
/// A player volume from 0 to 100. The specification defines it as perceived loudness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Volume(u8);
impl Volume {
    pub const FULL: Self = Self(100);
    pub fn new(value: u8) -> Result<Self, PlayerError> {
        if value > 100 {
            return Err(PlayerError::NumericRange);
        }
        Ok(Self(value))
    }
    pub fn get(self) -> u8 {
        self.0
    }
    /// The gain for samples, from the curve that the specification gives: `(volume / 100)^1.5`.
    /// 100 is exactly 1.0 and 0 is exactly 0.0, so no volume amplifies.
    pub fn amplitude(self) -> f64 {
        (f64::from(self.0) / 100.0).powf(1.5)
    }
}
/// A command that the server sends to a player that offered it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerCommand {
    Volume(Volume),
    Mute(bool),
}
impl PlayerCommand {
    /// Reads the player object of a `server/command`. Call it only after the player offered both commands.
    /// `None` is another message, a command without a player object, or a command that this player never offers.
    /// A value outside its fixed range is an error: the specification then closes the connection.
    pub fn decode(complete: &Complete) -> Result<Option<Self>, PlayerError> {
        if complete.id != 0 {
            return Ok(None);
        }
        let envelope = Envelope::parse(&complete.body).map_err(|_| PlayerError::Malformed)?;
        if envelope.kind != "server/command" {
            return Ok(None);
        }
        let Some(player) = envelope.payload.get("player") else {
            return Ok(None);
        };
        let field = |name| player.as_object().and_then(|object| object.get(name));
        let command = field("command").and_then(Value::as_str);
        Ok(match command.ok_or(PlayerError::Malformed)? {
            "volume" => {
                let volume = field("volume").and_then(Value::as_i64);
                let volume = u8::try_from(volume.ok_or(PlayerError::Malformed)?);
                let volume = volume.map_err(|_| PlayerError::NumericRange)?;
                Some(Self::Volume(Volume::new(volume)?))
            }
            "mute" => {
                let mute = field("mute").and_then(Value::as_bool);
                Some(Self::Mute(mute.ok_or(PlayerError::Malformed)?))
            }
            _ => None,
        })
    }
}
/// Largest minimum buffer the player can declare to the server.
pub const MAX_MIN_BUFFER_MS: u32 = 5000;

/// Numeric player state only. Engine must independently establish availability and authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerState {
    output_delay_ms: u32,
    required_lead_time_ms: u64,
    min_buffer_ms: u32,
    /// Present for a player that offers the volume and mute commands.
    volume: Option<(Volume, bool)>,
}
impl PlayerState {
    pub fn new(
        output_delay_ms: u32,
        required_lead_time_ms: u64,
        min_buffer_ms: u32,
    ) -> Result<Self, PlayerError> {
        if output_delay_ms > 5000
            || min_buffer_ms > MAX_MIN_BUFFER_MS
            || required_lead_time_ms > MAX_TIME_US as u64
        {
            return Err(PlayerError::NumericRange);
        }
        Ok(Self {
            output_delay_ms,
            required_lead_time_ms,
            min_buffer_ms,
            volume: None,
        })
    }
    /// Offers the volume and mute commands and reports both values, as the specification requires together.
    pub fn with_volume(self, volume: Volume, muted: bool) -> Self {
        Self {
            volume: Some((volume, muted)),
            ..self
        }
    }
    /// True when this state offers the volume and mute commands.
    pub fn offers_commands(self) -> bool {
        self.volume.is_some()
    }
    pub fn to_value(self) -> Value {
        let mut state = json!({"output_delay_ms":self.output_delay_ms,"required_lead_time_ms":self.required_lead_time_ms,"min_buffer_ms":self.min_buffer_ms,"supported_commands":[]});
        if let Some((volume, muted)) = self.volume {
            state["volume"] = json!(volume.get());
            state["muted"] = json!(muted);
            state["supported_commands"] = json!(["volume", "mute"]);
        }
        state
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerEvent<'a> {
    Start {
        server_transmitted_us: i64,
        format: StreamFormat,
        arrival: ReceiveStamp,
    },
    Audio {
        frame: PlayerAudioFrame<'a>,
        arrival: ReceiveStamp,
    },
    Clear {
        server_transmitted_us: i64,
        from_timestamp_us: Option<i64>,
        arrival: ReceiveStamp,
    },
    End {
        arrival: ReceiveStamp,
    },
}
impl<'a> PlayerEvent<'a> {
    /// `participating` means both active player role and playback activity, never availability.
    pub fn decode(
        complete: &'a Complete,
        participating: bool,
    ) -> Result<Option<Self>, PlayerError> {
        Self::decode_for_stream(complete, participating, StreamFormat::PCM)
    }
    /// Audio carries no format header. Validate its geometry against the accepted stream start.
    pub fn decode_for_stream(
        complete: &'a Complete,
        participating: bool,
        active_format: StreamFormat,
    ) -> Result<Option<Self>, PlayerError> {
        let arrival = complete.arrival;
        if complete.id == 4 {
            if !participating {
                return Ok(None);
            }
            let frame = decode_player_audio_body(4, &complete.body, MAX_CHUNK_WIRE_BYTES)
                .map_err(PlayerError::Header)?;
            validate_audio_for_format(frame, active_format)?;
            return Ok(Some(Self::Audio { frame, arrival }));
        }
        if complete.id != 0 {
            return Ok(None);
        }
        let envelope = Envelope::parse(&complete.body).map_err(|_| PlayerError::Malformed)?;
        let payload = &envelope.payload;
        Ok(match envelope.kind.as_str() {
            "stream/start" => {
                let server_transmitted_us = timestamp(
                    payload
                        .get("server_transmitted")
                        .ok_or(PlayerError::Malformed)?,
                )?;
                if !participating {
                    return Ok(None);
                }
                payload
                    .get("player")
                    .map(|value| {
                        StreamFormat::parse(value).map(|format| Self::Start {
                            server_transmitted_us,
                            format,
                            arrival,
                        })
                    })
                    .transpose()?
            }
            "stream/clear" => {
                let server_transmitted_us = timestamp(
                    payload
                        .get("server_transmitted")
                        .ok_or(PlayerError::Malformed)?,
                )?;
                let from_timestamp_us = payload.get("from_timestamp").map(timestamp).transpose()?;
                let targeted = targets_player(payload)?;
                (participating && targeted).then_some(Self::Clear {
                    server_transmitted_us,
                    from_timestamp_us,
                    arrival,
                })
            }
            "stream/end" => {
                (targets_player(payload)? && participating).then_some(Self::End { arrival })
            }
            // `PlayerCommand::decode` reads a `server/command`, once the player offered commands.
            _ => None,
        })
    }
    pub fn arrival(self) -> ReceiveStamp {
        match self {
            Self::Start { arrival, .. }
            | Self::Audio { arrival, .. }
            | Self::Clear { arrival, .. }
            | Self::End { arrival } => arrival,
        }
    }
}
fn targets_player(payload: &Value) -> Result<bool, PlayerError> {
    let Some(roles) = payload.get("roles") else {
        return Ok(true);
    };
    let roles = roles
        .as_array()
        .filter(|roles| !roles.is_empty())
        .ok_or(PlayerError::Malformed)?;
    let mut targeted = false;
    for role in roles {
        targeted |= role.as_str().ok_or(PlayerError::Malformed)? == "player";
    }
    Ok(targeted)
}
fn timestamp(value: &Value) -> Result<i64, PlayerError> {
    let value = value.as_i64().ok_or(PlayerError::Malformed)?;
    check_timestamp(value)?;
    Ok(value)
}
fn check_timestamp(value: i64) -> Result<(), PlayerError> {
    if !(-MAX_TIME_US..=MAX_TIME_US).contains(&value) {
        return Err(PlayerError::NumericRange);
    }
    Ok(())
}
fn validate_audio_for_format(
    frame: PlayerAudioFrame<'_>,
    format: StreamFormat,
) -> Result<usize, PlayerError> {
    check_timestamp(frame.server_timestamp_us)?;
    let stride = format.bytes_per_frame();
    if !frame.payload.len().is_multiple_of(stride) {
        return Err(PlayerError::IncompleteFrame);
    }
    let frames = frame.payload.len() / stride;
    if frames > MAX_CHUNK_FRAMES {
        return Err(PlayerError::ChunkDuration);
    }
    Ok(frames)
}
