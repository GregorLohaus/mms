//! Opening what tracks record and monitor: an input device through cpal, and the system's sound
//! (what every other program plays) where the system lets mms have it.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};

use super::input::{self, Feed, Reader};

/// An input device as it is open.
pub struct Opened {
    pub name: String,
    pub channels: u16,
}

/// The input devices of `host`, by name. PipeWire lists each output among them too, which records what it
/// plays, and what other programs record; neither is an input to choose.
pub fn input_devices(host: cpal::HostId) -> Vec<String> {
    let Ok(host) = cpal::host_from_id(host) else { return Vec::new() };
    let pipewire = is(&host, "pipewire");
    let source = |d: &cpal::Device| !pipewire || (!d.supports_output() && node(d).is_some_and(|n| n != "input_default") && d.to_string() != "unknown");
    host.input_devices().map(|devices| devices.filter(source).map(|d| d.to_string()).collect()).unwrap_or_default()
}

fn is(host: &cpal::Host, name: &str) -> bool {
    host.id().to_string() == name
}

/// What the host calls a device within itself: on PipeWire and PulseAudio the name of its node.
fn node(device: &cpal::Device) -> Option<String> {
    device.id().ok().map(|id| id.id().to_owned())
}

/// The inputs of the same audio interface as `output`, where it has them. PipeWire and PulseAudio have
/// those apart, of the same card: `alsa_input.<card>.<profile>` beside `alsa_output.<card>.<profile>`.
/// PipeWire's outputs say they have inputs too, but they record what the output plays.
fn own_inputs(host: &cpal::Host, output: cpal::Device) -> Option<cpal::Device> {
    if !is(host, "pipewire") && !is(host, "pulseaudio") {
        return output.supports_input().then_some(output);
    }
    let card = |d: &cpal::Device, prefix: &str| node(d)?.strip_prefix(prefix)?.rsplit_once('.').map(|(card, _)| card.to_owned());
    let card_of_output = card(&output, "alsa_output.")?;
    host.input_devices().ok()?.find(|d| card(d, "alsa_input.").is_some_and(|c| c == card_of_output))
}

/// Whether only one device of `host` can be used at a time, in and out: as with ASIO, whose other devices
/// can't even be asked for while one plays.
pub fn one_at_a_time(host: Option<cpal::HostId>) -> bool {
    #[cfg(all(windows, feature = "asio"))]
    return host == Some(cpal::HostId::Asio);
    #[cfg(not(all(windows, feature = "asio")))]
    {
        let _ = host;
        false
    }
}

fn host(id: Option<cpal::HostId>) -> Result<cpal::Host, String> {
    match id {
        Some(id) => cpal::host_from_id(id).map_err(|e| e.to_string()),
        None => Ok(cpal::default_host()),
    }
}

/// The input device to use: the one asked for by name, else the output device's own inputs when
/// it has them (an audio interface), else the system's default input.
fn choose(host: &cpal::Host, wanted: Option<&str>, output: Option<&str>) -> Result<cpal::Device, String> {
    if let Some(name) = wanted {
        return host.input_devices().map_err(|e| e.to_string())?.find(|d| d.to_string() == name).ok_or_else(|| format!("Input device \"{name}\" not found"));
    }
    let output = match output {
        Some(name) => host.output_devices().ok().and_then(|mut all| all.find(|d| d.to_string() == name)),
        None => host.default_output_device(),
    };
    if let Some(device) = output.and_then(|o| own_inputs(host, o)) {
        return Ok(device);
    }
    host.default_input_device().ok_or_else(|| "No input device".into())
}

/// The input device that would be used and how many channels it has, without opening it.
pub fn probe(host_id: Option<cpal::HostId>, wanted: Option<&str>, output: Option<&str>) -> Result<(String, u16), String> {
    let host = host(host_id)?;
    let device = choose(&host, wanted, output)?;
    let channels = device.default_input_config().map_err(|e| e.to_string())?.channels();
    Ok((device.to_string(), channels))
}

/// Opens the input device for an output running at `rate`: at that rate when it can, with as many
/// channels as it has.
pub fn open_device(host_id: Option<cpal::HostId>, wanted: Option<&str>, output: Option<&str>, rate: u32) -> Result<(cpal::Stream, Reader, Opened), String> {
    let host = host(host_id)?;
    let device = choose(&host, wanted, output)?;
    let configs: Vec<cpal::SupportedStreamConfigRange> = device.supported_input_configs().map(|c| c.collect()).unwrap_or_default();
    let rank = |c: &cpal::SupportedStreamConfigRange| (c.sample_format() == SampleFormat::F32, c.channels());
    let at_rate = configs.iter().filter(|c| c.min_sample_rate() <= rate && c.max_sample_rate() >= rate).max_by_key(|c| rank(c));
    let supported = match at_rate {
        Some(c) => c.with_sample_rate(rate),
        None => device.default_input_config().map_err(|e| e.to_string())?,
    };
    let format = supported.sample_format();
    let config = supported.config();
    let channels = (config.channels as usize).min(input::MOST_CHANNELS);
    let (feed, reader) = input::ring(channels, config.sample_rate, rate);
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, &config, feed),
        SampleFormat::F64 => build::<f64>(&device, &config, feed),
        SampleFormat::I16 => build::<i16>(&device, &config, feed),
        SampleFormat::I32 => build::<i32>(&device, &config, feed),
        SampleFormat::I24 => build::<cpal::I24>(&device, &config, feed),
        SampleFormat::U16 => build::<u16>(&device, &config, feed),
        SampleFormat::U8 => build::<u8>(&device, &config, feed),
        other => return Err(format!("Unsupported input sample format {other}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, reader, Opened { name: device.to_string(), channels: channels as u16 }))
}

fn build<T: SizedSample>(device: &cpal::Device, config: &cpal::StreamConfig, mut feed: Feed) -> Result<cpal::Stream, String>
where
    f32: FromSample<T>,
{
    let width = config.channels as usize;
    let taken = feed.channels;
    device
        .build_input_stream::<T, _, _>(
            *config,
            move |data: &[T], info| {
                let at = info.timestamp();
                let delay = at.callback.duration_since(at.capture);
                feed.push(data.len() / width.max(1), delay, |f, c| if c < taken { f32::from_sample(data[f * width + c.min(width - 1)]) } else { 0.0 });
            },
            |_| {},
            Some(std::time::Duration::from_secs(3)),
        )
        .map_err(|e| explain(&e))
}

/// What `error` says of a device, in words that help where Windows only gives a number.
pub fn explain(error: &cpal::Error) -> String {
    let said = error.to_string();
    // AUDCLNT_E_DEVICE_IN_USE
    if said.contains("-2004287478") {
        return "Another program has this device to itself, or an ASIO driver such as ASIO4ALL has: nothing else can play on it or be recorded from it meanwhile".into();
    }
    said
}

/// Why an open input may have brought only silence, and what to do about it.
pub fn silence_hint(system: bool) -> &'static str {
    match (system, cfg!(target_os = "macos")) {
        (true, true) => {
            "Only silence so far. If something is playing, mms isn't allowed to record it: allow it under System Settings → Privacy & Security → Screen & System Audio Recording (System Audio Recording Only). Started from a terminal, mms can't be asked and hears silence: run the app."
        }
        (true, false) => "Only silence so far: nothing is playing, or the system doesn't let mms record what it plays.",
        (false, true) => "Only silence so far. mms may not be allowed the microphone: System Settings → Privacy & Security → Microphone.",
        (false, false) => "Only silence so far: the device is muted, or the system doesn't let mms record it.",
    }
}

/// The system's sound, open: kept until it is dropped.
pub struct System {
    _inner: Box<dyn std::any::Any>,
}

/// Whether the system's sound can be had here, and why not.
pub fn system_available(host_id: Option<cpal::HostId>) -> Result<(), String> {
    system::available(host_id)
}

/// Opens the system's sound (every program's but mms's own, where the system can leave it out)
/// for an output at `rate`.
pub fn open_system(host_id: Option<cpal::HostId>, rate: u32) -> Result<(System, Reader), String> {
    let (inner, reader) = system::open(host_id, rate)?;
    Ok((System { _inner: inner }, reader))
}

#[cfg(target_os = "macos")]
mod system {
    pub use super::super::system_mac::{available, open};
}

/// On Windows the default output device recorded back (WASAPI loopback). It holds mms's own sound
/// as well: leaving one program out needs a process loopback, which cpal doesn't open. Whatever mms plays
/// through, it is WASAPI's: ASIO goes past what the system plays.
///
/// While nothing plays, a loopback brings nothing at all, not even silence, and a recording would have a
/// hole there, where it ends. So silence is played to the same device for as long as it is open.
#[cfg(windows)]
mod system {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    use super::super::input::Reader;

    pub fn available(_: Option<cpal::HostId>) -> Result<(), String> {
        super::host(Some(cpal::HostId::Wasapi))?.default_output_device().map(|_| ()).ok_or_else(|| "No output device to record".into())
    }

    pub fn open(_: Option<cpal::HostId>, rate: u32) -> Result<(Box<dyn std::any::Any>, Reader), String> {
        let host = super::host(Some(cpal::HostId::Wasapi))?;
        let device = host.default_output_device().ok_or("No output device to record")?;
        let supported = device.default_output_config().map_err(|e| super::explain(&e))?;
        let config = supported.config();
        let (feed, reader) = super::input::ring(2, config.sample_rate, rate);
        let (silence, stream) = match supported.sample_format() {
            cpal::SampleFormat::F32 => (silence::<f32>(&device, &config)?, super::build::<f32>(&device, &config, feed)?),
            cpal::SampleFormat::I16 => (silence::<i16>(&device, &config)?, super::build::<i16>(&device, &config, feed)?),
            other => return Err(format!("Unsupported sample format {other}")),
        };
        silence.play().map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((Box::new((stream, silence)), reader))
    }

    fn silence<T: cpal::SizedSample>(device: &cpal::Device, config: &cpal::StreamConfig) -> Result<cpal::Stream, String> {
        device.build_output_stream::<T, _, _>(*config, |data, _| data.fill(T::EQUILIBRIUM), |_| {}, Some(std::time::Duration::from_secs(3))).map_err(|e| super::explain(&e))
    }
}

/// On Linux what the default output plays: PipeWire's default sink recorded, PulseAudio's monitor of the
/// default output. It holds mms's own sound as well, as on Windows.
#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    use super::super::input::Reader;
    use super::{is, node};

    fn monitor(host: &cpal::Host) -> Option<cpal::Device> {
        if is(host, "pipewire") {
            return host.devices().ok()?.find(|d| node(d).as_deref() == Some("sink_default"));
        }
        let output = host.default_output_device().and_then(|d| node(&d)).map(|n| format!("{n}.monitor"));
        let monitors = || host.input_devices().ok().into_iter().flatten().filter(|d| node(d).is_some_and(|n| n.ends_with(".monitor")) || d.to_string().starts_with("Monitor of"));
        monitors().find(|d| output.is_some() && node(d) == output).or_else(|| monitors().next())
    }

    pub fn available(host_id: Option<cpal::HostId>) -> Result<(), String> {
        monitor(&super::host(host_id)?).map(|_| ()).ok_or_else(|| "No monitor of an output among the inputs".into())
    }

    pub fn open(host_id: Option<cpal::HostId>, rate: u32) -> Result<(Box<dyn std::any::Any>, Reader), String> {
        let host = super::host(host_id)?;
        let device = monitor(&host).ok_or("No monitor of an output among the inputs")?;
        let supported = device.default_input_config().map_err(|e| e.to_string())?;
        let config = supported.config();
        let (feed, reader) = super::input::ring(2, config.sample_rate, rate);
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => super::build::<f32>(&device, &config, feed),
            cpal::SampleFormat::I16 => super::build::<i16>(&device, &config, feed),
            cpal::SampleFormat::I32 => super::build::<i32>(&device, &config, feed),
            other => return Err(format!("Unsupported sample format {other}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((Box::new(stream), reader))
    }
}
