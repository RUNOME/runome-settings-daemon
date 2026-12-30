//! The volume of the speakers and whether the microphone listens.

use std::{
    ffi::CString,
    fs, io,
    io::BufReader,
    os::unix::net::UnixStream,
    sync::mpsc::{Receiver, Sender, channel},
    thread,
    time::Duration,
};

use pulseaudio::protocol::{
    self, AuthParams, AuthReply, ChannelVolume, Command, CommandReply, GetSinkInfo, GetSourceInfo, Prop, Props,
    ProtocolError, ServerInfo, SetClientNameReply, SetDeviceMuteParams, SetDeviceVolumeParams, SinkInfo, SourceInfo,
    SubscriptionMask, Volume,
};
use tracing::{debug, info, warn};

/// How long to wait before looking for the sound service again.
const RETRY_INTERVAL: Duration = Duration::from_secs(5);
/// The service refuses a cookie of another length, even when it does not check what is in it.
const COOKIE_BYTES: usize = 256;
const SPEAKER: &str = "@DEFAULT_SINK@";
const MICROPHONE: &str = "@DEFAULT_SOURCE@";
const MONITOR_ENDING: &[u8] = b".monitor";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    /// The volume from 0 to 1, or more when it is amplified.
    pub volume: f32,
    pub is_muted: bool,
}

impl Level {
    fn new(volume: &ChannelVolume, is_muted: bool) -> Self {
        Self {
            volume: loudest(volume) as f32 / Volume::NORM.as_u32() as f32,
            is_muted,
        }
    }

    pub fn is_silent(self) -> bool {
        self.is_muted || self.volume <= 0.0
    }

    pub fn symbol(self) -> &'static str {
        const LOW: f32 = 1.0 / 3.0;
        const MEDIUM: f32 = 2.0 / 3.0;
        match self.volume {
            _ if self.is_silent() => "audio-volume-muted-symbolic",
            volume if volume <= LOW => "audio-volume-low-symbolic",
            volume if volume <= MEDIUM => "audio-volume-medium-symbolic",
            _ => "audio-volume-high-symbolic",
        }
    }
}

/// Something that plays or records sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SoundDevice {
    name: CString,
    /// The name people know.
    pub label: String,
    pub is_used: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Output,
    Input,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoundState {
    pub speaker: Option<Level>,
    pub microphone: Option<Level>,
    pub outputs: Vec<SoundDevice>,
    pub inputs: Vec<SoundDevice>,
}

#[derive(Clone, Debug, PartialEq)]
enum Request {
    Volume(f32),
    MicrophoneVolume(f32),
    Use(Direction, CString),
    SpeakerMuted(bool),
    MicrophoneMuted(bool),
}

pub struct Sound {
    state: SoundState,
    states: Receiver<SoundState>,
    requests: Sender<Request>,
}

impl Sound {
    pub fn start(wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (sender, states) = channel();
        let (requests, received) = channel();
        thread::Builder::new()
            .name("sound watch".to_owned())
            .spawn(move || watch(&sender, &wake))?;
        thread::Builder::new()
            .name("sound".to_owned())
            .spawn(move || serve(&received))?;
        Ok(Self {
            state: SoundState::default(),
            states,
            requests,
        })
    }

    pub fn refresh(&mut self) {
        if let Some(state) = self.states.try_iter().last() {
            self.state = state;
        }
    }

    pub fn state(&self) -> &SoundState {
        &self.state
    }

    /// Changes the volume and makes the speakers audible.
    pub fn set_volume(&mut self, volume: f32) {
        let Some(speaker) = &mut self.state.speaker else {
            return;
        };
        let was_muted = std::mem::replace(&mut speaker.is_muted, false);
        speaker.volume = volume.clamp(0.0, 1.0);
        let volume = speaker.volume;
        self.send(Request::Volume(volume));
        if was_muted {
            self.send(Request::SpeakerMuted(false));
        }
    }

    /// Changes how loud the microphone records and makes it listen.
    pub fn set_microphone_volume(&mut self, volume: f32) {
        let Some(microphone) = &mut self.state.microphone else {
            return;
        };
        let was_muted = std::mem::replace(&mut microphone.is_muted, false);
        microphone.volume = volume.clamp(0.0, 1.0);
        let volume = microphone.volume;
        self.send(Request::MicrophoneVolume(volume));
        if was_muted {
            self.send(Request::MicrophoneMuted(false));
        }
    }

    /// Plays or records with another device from now on.
    pub fn use_device(&mut self, direction: Direction, device: &SoundDevice) {
        self.send(Request::Use(direction, device.name.clone()));
    }

    pub fn toggle_speaker(&mut self) {
        if let Some(speaker) = &mut self.state.speaker {
            speaker.is_muted = !speaker.is_muted;
            let is_muted = speaker.is_muted;
            self.send(Request::SpeakerMuted(is_muted));
        }
    }

    pub fn toggle_microphone(&mut self) {
        if let Some(microphone) = &mut self.state.microphone {
            microphone.is_muted = !microphone.is_muted;
            let is_muted = microphone.is_muted;
            self.send(Request::MicrophoneMuted(is_muted));
        }
    }

    fn send(&self, request: Request) {
        if self.requests.send(request).is_err() {
            warn!("The volume cannot be changed any more");
        }
    }
}

fn loudest(volume: &ChannelVolume) -> u32 {
    volume.channels().iter().map(Volume::as_u32).max().unwrap_or_default()
}

/// Changes the volume of every channel and keeps the balance between them.
fn scaled(old: &ChannelVolume, volume: f32) -> ChannelVolume {
    let target = volume * Volume::NORM.as_u32() as f32;
    let loudest = loudest(old) as f32;
    let mut new = ChannelVolume::empty();
    for channel in old.channels() {
        let share = if loudest > 0.0 {
            channel.as_u32() as f32 / loudest
        } else {
            1.0
        };
        new.push(Volume::from_u32_clamped((target * share).round() as u32));
    }
    new
}

/// A connection that asks one thing at a time.
struct Server {
    socket: BufReader<UnixStream>,
    version: u16,
    sequence: u32,
}

impl Server {
    fn connect() -> Result<Self, ProtocolError> {
        let missing = || io::Error::new(io::ErrorKind::NotFound, "no sound service runs");
        let path = pulseaudio::socket_path_from_env().ok_or_else(missing)?;
        let mut server = Self {
            socket: BufReader::new(UnixStream::connect(path)?),
            version: protocol::MAX_VERSION,
            sequence: 0,
        };
        let cookie = pulseaudio::cookie_path_from_env().and_then(|path| fs::read(path).ok());
        let reply: AuthReply = server.ask(&Command::Auth(AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie: cookie.unwrap_or_else(|| vec![0; COOKIE_BYTES]),
        }))?;
        server.version = reply.version.min(protocol::MAX_VERSION);
        let mut properties = Props::new();
        properties.set(Prop::ApplicationName, c"RUNOME");
        let _: SetClientNameReply = server.ask(&Command::SetClientName(properties))?;
        Ok(server)
    }

    fn send(&mut self, command: &Command) -> Result<(), ProtocolError> {
        self.sequence += 1;
        protocol::write_command_message(self.socket.get_mut(), self.sequence, command, self.version)
    }

    fn ask<R: CommandReply>(&mut self, command: &Command) -> Result<R, ProtocolError> {
        self.send(command)?;
        protocol::read_reply_message(&mut self.socket, self.version).map(|(_, reply)| reply)
    }

    fn order(&mut self, command: &Command) -> Result<(), ProtocolError> {
        self.send(command)?;
        protocol::read_ack_message(&mut self.socket).map(|_| ())
    }

    fn speaker(&mut self) -> Result<SinkInfo, ProtocolError> {
        self.ask(&Command::GetSinkInfo(GetSinkInfo {
            index: None,
            name: device(SPEAKER),
        }))
    }

    fn microphone(&mut self) -> Result<SourceInfo, ProtocolError> {
        self.ask(&Command::GetSourceInfo(GetSourceInfo {
            index: None,
            name: device(MICROPHONE),
        }))
    }

    fn state(&mut self) -> Result<SoundState, ProtocolError> {
        let speaker = optional(self.speaker())?;
        let microphone = optional(self.microphone())?;
        let info: ServerInfo = self.ask(&Command::GetServerInfo)?;
        let sinks: Vec<SinkInfo> = self.ask(&Command::GetSinkInfoList)?;
        let sources: Vec<SourceInfo> = self.ask(&Command::GetSourceInfoList)?;
        let outputs = sinks.into_iter().map(|sink| (sink.name, sink.description));
        // Every output can also be recorded, which is not what people look for here.
        let is_real = |source: &SourceInfo| !source.name.to_bytes().ends_with(MONITOR_ENDING);
        let inputs = sources
            .into_iter()
            .filter(is_real)
            .map(|source| (source.name, source.description));
        Ok(SoundState {
            outputs: devices(outputs, info.default_sink_name.as_ref()),
            inputs: devices(inputs, info.default_source_name.as_ref()),
            speaker: speaker.map(|speaker| Level::new(&speaker.cvolume, speaker.muted)),
            microphone: microphone.map(|microphone| Level::new(&microphone.cvolume, microphone.muted)),
        })
    }

    fn apply(&mut self, request: Request) -> Result<(), ProtocolError> {
        let muted = |name, is_muted| SetDeviceMuteParams {
            device_index: None,
            device_name: device(name),
            mute: is_muted,
        };
        let command = match request {
            Request::Volume(volume) => Command::SetSinkVolume(SetDeviceVolumeParams {
                device_index: None,
                device_name: device(SPEAKER),
                volume: scaled(&self.speaker()?.cvolume, volume),
            }),
            Request::MicrophoneVolume(volume) => Command::SetSourceVolume(SetDeviceVolumeParams {
                device_index: None,
                device_name: device(MICROPHONE),
                volume: scaled(&self.microphone()?.cvolume, volume),
            }),
            Request::Use(Direction::Output, name) => Command::SetDefaultSink(name),
            Request::Use(Direction::Input, name) => Command::SetDefaultSource(name),
            Request::SpeakerMuted(is_muted) => Command::SetSinkMute(muted(SPEAKER, is_muted)),
            Request::MicrophoneMuted(is_muted) => Command::SetSourceMute(muted(MICROPHONE, is_muted)),
        };
        self.order(&command)
    }
}

fn devices(found: impl Iterator<Item = (CString, Option<CString>)>, used: Option<&CString>) -> Vec<SoundDevice> {
    found
        .map(|(name, label)| SoundDevice {
            label: label.as_ref().unwrap_or(&name).to_string_lossy().into_owned(),
            is_used: used == Some(&name),
            name,
        })
        .collect()
}

fn device(name: &str) -> Option<CString> {
    CString::new(name).ok()
}

/// Turns the refusal of the service into nothing, which happens when there is no such device.
fn optional<T>(answer: Result<T, ProtocolError>) -> Result<Option<T>, ProtocolError> {
    match answer {
        Ok(value) => Ok(Some(value)),
        Err(ProtocolError::ServerError(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Reports every change until the connection breaks or nobody listens.
fn follow(states: &Sender<SoundState>, wake: &dyn Fn()) -> Result<(), ProtocolError> {
    let mut questions = Server::connect()?;
    let mut events = Server::connect()?;
    let watched = SubscriptionMask::SINK | SubscriptionMask::SOURCE | SubscriptionMask::SERVER;
    events.order(&Command::Subscribe(watched))?;
    info!("Following the sound service");
    let mut last = None;
    loop {
        let state = questions.state()?;
        if last.as_ref() != Some(&state) {
            last = Some(state.clone());
            if states.send(state).is_err() {
                return Ok(());
            }
            wake();
        }
        protocol::read_command_message(&mut events.socket, events.version)?;
    }
}

fn watch(states: &Sender<SoundState>, wake: &dyn Fn()) {
    while let Err(error) = follow(states, wake) {
        debug!(%error, "Waiting for the sound service");
        if states.send(SoundState::default()).is_err() {
            return;
        }
        thread::sleep(RETRY_INTERVAL);
    }
}

/// Drops volumes that a later one replaces, since moving a slider sends many.
fn without_old_volumes(requests: Vec<Request>) -> Vec<Request> {
    let is_volume = |request: &Request| matches!(request, Request::Volume(_));
    let is_microphone = |request: &Request| matches!(request, Request::MicrophoneVolume(_));
    let last = requests.iter().rposition(is_volume);
    let last_microphone = requests.iter().rposition(is_microphone);
    let is_old = |index: usize, request: &Request| {
        (is_volume(request) && Some(index) != last) || (is_microphone(request) && Some(index) != last_microphone)
    };
    let kept = requests.into_iter().enumerate();
    kept.filter(|(index, request)| !is_old(*index, request))
        .map(|(_, request)| request)
        .collect()
}

fn serve(requests: &Receiver<Request>) {
    let mut server = None;
    while let Ok(first) = requests.recv() {
        let waiting = std::iter::once(first).chain(requests.try_iter()).collect();
        for request in without_old_volumes(waiting) {
            let connected = server.take().map_or_else(Server::connect, Ok);
            let applied = connected.and_then(|mut connection| {
                connection.apply(request.clone())?;
                Ok(connection)
            });
            match applied {
                Ok(connection) => server = Some(connection),
                // The next request connects again.
                Err(error) => warn!(%error, ?request, "The sound service refused a change"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(channels: &[u32]) -> ChannelVolume {
        let mut volume = ChannelVolume::empty();
        for channel in channels {
            volume.push(Volume::from_u32_clamped(*channel));
        }
        volume
    }

    #[test]
    fn the_balance_stays() {
        let full = Volume::NORM.as_u32();
        let changed = scaled(&volume(&[full, full / 2]), 0.5);
        assert_eq!(changed, volume(&[full / 2, full / 4]));
        assert_eq!(scaled(&volume(&[0, 0]), 1.0), volume(&[full, full]));
    }

    #[test]
    fn only_the_last_volume_counts() {
        let requests = vec![Request::Volume(0.1), Request::SpeakerMuted(false), Request::Volume(0.3)];
        let expected = [Request::SpeakerMuted(false), Request::Volume(0.3)];
        assert_eq!(without_old_volumes(requests), expected);
    }

    #[test]
    fn a_muted_speaker_looks_silent() {
        let level = Level {
            volume: 0.9,
            is_muted: true,
        };
        assert_eq!(level.symbol(), "audio-volume-muted-symbolic");
        assert_eq!(
            Level {
                is_muted: false,
                ..level
            }
            .symbol(),
            "audio-volume-high-symbolic"
        );
    }
}
