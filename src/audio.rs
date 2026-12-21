//! Local audio helpers: WAV encoding/decoding, resampling, text preparation, and miniaudio I/O.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use miniaudio::{Context, Device, DeviceConfig, DeviceType, Format};

pub const TTS_OUTPUT_RATE: u32 = 24_000;
pub const STT_INPUT_RATE: u32 = 16_000;
pub const MAX_RECORDING_SECONDS: u32 = 120;
pub const MAX_SPEECH_CHARS: usize = 3800;

/// Decode a PCM/float WAV file into mono f32 samples and its original sample rate.
pub fn decode_wav_to_mono(wav: &[u8]) -> Result<(Vec<f32>, u32), String> {
    let mut reader = hound::WavReader::new(Cursor::new(wav))
        .map_err(|err| format!("Could not decode WAV audio: {err}"))?;
    let spec = reader.spec();
    if spec.channels == 0 || spec.sample_rate == 0 {
        return Err("WAV audio has invalid channels or sample rate".into());
    }
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("Could not read WAV samples: {err}"))?,
        hound::SampleFormat::Int => {
            if spec.bits_per_sample <= 16 {
                let scale = 32768.0_f32;
                reader
                    .samples::<i16>()
                    .map(|sample| sample.map(|value| value as f32 / scale))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|err| format!("Could not read WAV samples: {err}"))?
            } else {
                let scale = (1_i64 << (spec.bits_per_sample.min(32) - 1)) as f32;
                reader
                    .samples::<i32>()
                    .map(|sample| sample.map(|value| value as f32 / scale))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|err| format!("Could not read WAV samples: {err}"))?
            }
        }
    };
    let channels = spec.channels as usize;
    let mono = if channels == 1 {
        interleaved
    } else {
        interleaved
            .chunks(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect()
    };
    Ok((mono, spec.sample_rate))
}

/// Encode mono f32 samples as 16-bit PCM WAV bytes.
pub fn encode_wav_mono(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>, String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(&mut cursor, spec)
            .map_err(|err| format!("Could not create WAV: {err}"))?;
        for &sample in samples {
            let clamped = sample.clamp(-1.0, 1.0);
            let value = (clamped * i16::MAX as f32).round() as i16;
            writer
                .write_sample(value)
                .map_err(|err| format!("Could not write WAV sample: {err}"))?;
        }
        writer
            .finalize()
            .map_err(|err| format!("Could not finish WAV: {err}"))?;
    }
    Ok(cursor.into_inner())
}

/// Linear-interpolation resampler for mono f32 audio.
pub fn resample_linear(samples: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    if samples.is_empty() || in_rate == 0 || out_rate == 0 {
        return Vec::new();
    }
    if in_rate == out_rate {
        return samples.to_vec();
    }
    let ratio = in_rate as f64 / out_rate as f64;
    let out_len = ((samples.len() as f64) / ratio).round().max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    for index in 0..out_len {
        let position = index as f64 * ratio;
        let left = position.floor() as usize;
        let frac = (position - left as f64) as f32;
        let a = samples.get(left).copied().unwrap_or(0.0);
        let b = samples.get(left + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac);
    }
    out
}

/// Interleave mono f32 samples into stereo frames for playback.
pub fn mono_to_stereo(samples: &[f32]) -> Vec<f32> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        out.push(sample);
        out.push(sample);
    }
    out
}

/// Convert mono f32 samples to little-endian PCM16 bytes (used by Realtime audio).
pub fn f32_to_pcm16_le(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * i16::MAX as f32).round() as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// Convert little-endian PCM16 bytes to mono f32 samples.
pub fn pcm16_le_to_f32(bytes: &[u8]) -> Vec<f32> {
    let (pairs, _) = bytes.as_chunks::<2>();
    pairs
        .iter()
        .map(|pair| i16::from_le_bytes(*pair) as f32 / 32768.0)
        .collect()
}

/// Convert Markdown-ish assistant text into plain speech text.
pub fn markdown_to_speech(source: &str) -> String {
    let mut out_lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    for raw_line in source.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        let line = if in_fence {
            raw_line.to_string()
        } else {
            strip_inline_markdown(trimmed)
        };
        let line = if in_fence {
            line
        } else {
            let mut cleaned = line.trim().to_string();
            while let Some(rest) = cleaned.strip_prefix('#') {
                cleaned = rest.trim_start().to_string();
            }
            if let Some(rest) = cleaned.strip_prefix('>') {
                cleaned = rest.trim_start().to_string();
            }
            for marker in ["- ", "* ", "+ "] {
                if let Some(rest) = cleaned.strip_prefix(marker) {
                    cleaned = rest.to_string();
                    break;
                }
            }
            cleaned
        };
        if !line.trim().is_empty() {
            out_lines.push(line.trim().to_string());
        }
    }
    let joined = out_lines.join("\n");
    joined
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" ,", ",")
        .replace(" .", ".")
        .trim()
        .to_string()
}

fn strip_inline_markdown(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '!' && i + 1 < chars.len() && chars[i + 1] == '[' {
            // Image syntax: keep alt text only.
            if let Some((alt, next)) = parse_bracket_link(&chars, i + 1) {
                out.push_str(&alt);
                i = next;
                continue;
            }
        }
        if chars[i] == '['
            && let Some((text, next)) = parse_bracket_link(&chars, i)
        {
            out.push_str(&text);
            i = next;
            continue;
        }
        if matches!(chars[i], '*' | '_' | '`' | '~') {
            i += 1;
            continue;
        }
        if chars[i] == '|' {
            out.push(' ');
            i += 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn parse_bracket_link(chars: &[char], start: usize) -> Option<(String, usize)> {
    if chars.get(start) != Some(&'[') {
        return None;
    }
    let mut end_text = None;
    for (index, &ch) in chars.iter().enumerate().skip(start + 1) {
        if ch == ']' {
            end_text = Some(index);
            break;
        }
    }
    let end_text = end_text?;
    if chars.get(end_text + 1) != Some(&'(') {
        return None;
    }
    let mut end_url = None;
    for (index, &ch) in chars.iter().enumerate().skip(end_text + 2) {
        if ch == ')' {
            end_url = Some(index);
            break;
        }
    }
    let end_url = end_url?;
    let text: String = chars[start + 1..end_text].iter().collect();
    Some((text, end_url + 1))
}

/// Split speech text into API-sized chunks (roughly sentence/word boundaries).
pub fn split_speech_chunks(text: &str, max_chars: usize) -> Vec<String> {
    let max_chars = max_chars.max(1);
    let mut chunks = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if word.chars().count() > max_chars {
            if !current.is_empty() {
                chunks.push(std::mem::take(&mut current));
            }
            let mut piece = String::new();
            for ch in word.chars() {
                if piece.chars().count() >= max_chars {
                    chunks.push(std::mem::take(&mut piece));
                }
                piece.push(ch);
            }
            if !piece.is_empty() {
                chunks.push(piece);
            }
            continue;
        }
        let needed = word.chars().count() + usize::from(!current.is_empty());
        if current.chars().count() + needed > max_chars && !current.is_empty() {
            chunks.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[derive(Default)]
struct PlaybackQueue {
    samples: Vec<f32>,
    cursor: usize,
    paused: bool,
    finished: bool,
    streaming: bool,
}

/// Active playback device fed from a shared mono 24 kHz f32 queue.
pub struct AudioPlayback {
    device: Device,
    state: Arc<Mutex<PlaybackQueue>>,
}

impl AudioPlayback {
    fn create(initial: Vec<f32>, streaming: bool) -> Result<Self, String> {
        let state = Arc::new(Mutex::new(PlaybackQueue {
            samples: initial,
            streaming,
            ..Default::default()
        }));
        let callback_state = Arc::clone(&state);
        let mut config = DeviceConfig::new(DeviceType::Playback);
        config.set_sample_rate(TTS_OUTPUT_RATE);
        config.playback_mut().set_format(Format::F32);
        config.playback_mut().set_channels(2);
        let mut device = Device::new(None, &config)
            .map_err(|err| format!("No audio output device available: {err:?}"))?;
        device.set_data_callback(move |_device, output, _input| {
            let out = output.as_samples_mut::<f32>();
            let mut queue = match callback_state.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            for frame in out.chunks_mut(2) {
                let sample = if !queue.paused && queue.cursor < queue.samples.len() {
                    let value = queue.samples[queue.cursor];
                    queue.cursor += 1;
                    if !queue.streaming && queue.cursor >= queue.samples.len() {
                        queue.finished = true;
                    }
                    value
                } else {
                    0.0
                };
                if let Some(first) = frame.first_mut() {
                    *first = sample;
                }
                if let Some(second) = frame.get_mut(1) {
                    *second = sample;
                }
            }
        });
        device
            .start()
            .map_err(|err| format!("Could not start audio playback: {err:?}"))?;
        Ok(Self { device, state })
    }

    /// Play a decoded mono f32 buffer at `sample_rate` once.
    pub fn play_mono(samples: Vec<f32>, sample_rate: u32) -> Result<Self, String> {
        let resampled = resample_linear(&samples, sample_rate, TTS_OUTPUT_RATE);
        Self::create(resampled, false)
    }

    /// Create an empty streaming playback queue for realtime audio deltas.
    pub fn streaming() -> Result<Self, String> {
        Self::create(Vec::new(), true)
    }

    pub fn push_mono(&self, samples: &[f32]) {
        let mut queue = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !queue.streaming && queue.finished {
            return;
        }
        if queue.cursor > 0 && (queue.cursor >= 8192 || queue.cursor * 2 >= queue.samples.len()) {
            let cursor = queue.cursor;
            queue.samples.drain(..cursor);
            queue.cursor = 0;
        }
        queue.samples.extend_from_slice(samples);
        if queue.streaming {
            queue.finished = false;
        }
    }

    pub fn push_pcm16_le(&self, bytes: &[u8]) {
        self.push_mono(&pcm16_le_to_f32(bytes));
    }

    pub fn pause(&self) {
        if let Ok(mut queue) = self.state.lock() {
            queue.paused = true;
        }
    }

    pub fn resume(&self) {
        if let Ok(mut queue) = self.state.lock() {
            queue.paused = false;
        }
    }

    pub fn is_paused(&self) -> bool {
        self.state.lock().map(|queue| queue.paused).unwrap_or(false)
    }

    pub fn clear(&self) {
        if let Ok(mut queue) = self.state.lock() {
            queue.samples.clear();
            queue.cursor = 0;
            if !queue.streaming {
                queue.finished = true;
            }
        }
    }

    /// Whether a one-shot playback has reached the end of its buffer.
    pub fn is_finished(&self) -> bool {
        self.state
            .lock()
            .map(|queue| !queue.streaming && queue.finished)
            .unwrap_or(true)
    }

    /// Whether streaming playback still has queued audio to play.
    pub fn has_pending(&self) -> bool {
        self.state
            .lock()
            .map(|queue| queue.cursor < queue.samples.len())
            .unwrap_or(false)
    }

    pub fn stop(self) {
        let _ = self.device.stop();
    }
}

/// Active capture device collecting mono f32 samples at the requested rate.
pub struct AudioRecorder {
    device: Device,
    samples: Arc<Mutex<Vec<f32>>>,
    level: Arc<Mutex<f32>>,
    sample_rate: u32,
}

impl AudioRecorder {
    pub fn start(sample_rate: u32, streaming: bool) -> Result<Self, String> {
        let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
        let level = Arc::new(Mutex::new(0.0_f32));
        let callback_samples = Arc::clone(&samples);
        let callback_level = Arc::clone(&level);
        let mut config = DeviceConfig::new(DeviceType::Capture);
        config.set_sample_rate(sample_rate);
        config.capture_mut().set_format(Format::F32);
        config.capture_mut().set_channels(1);
        let mut device = Device::new(None, &config)
            .map_err(|err| format!("No audio input device available: {err:?}"))?;
        device.set_data_callback(move |_device, _output, input| {
            let data = input.as_samples::<f32>();
            if data.is_empty() {
                return;
            }
            let mean_square = data.iter().map(|s| s * s).sum::<f32>() / data.len() as f32;
            let rms = mean_square.sqrt();
            if let Ok(mut current) = callback_level.lock() {
                *current = *current * 0.65 + rms * 0.35;
            }
            if let Ok(mut buffer) = callback_samples.lock() {
                if streaming {
                    // Streaming consumers drain frequently; cap to avoid unbounded growth.
                    if buffer.len() < sample_rate as usize * 5 {
                        buffer.extend_from_slice(data);
                    }
                } else {
                    let max_len = sample_rate as usize * MAX_RECORDING_SECONDS as usize * 2;
                    if buffer.len() < max_len {
                        let remaining = max_len - buffer.len();
                        let take = remaining.min(data.len());
                        buffer.extend_from_slice(&data[..take]);
                    }
                }
            }
        });
        device
            .start()
            .map_err(|err| format!("Could not start audio recording: {err:?}"))?;
        Ok(Self {
            device,
            samples,
            level,
            sample_rate,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn drain_samples(&self) -> Vec<f32> {
        match self.samples.lock() {
            Ok(mut buffer) => std::mem::take(&mut *buffer),
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        }
    }

    pub fn level(&self) -> f32 {
        self.level.lock().map(|value| *value).unwrap_or(0.0)
    }

    pub fn stop(self) -> Vec<f32> {
        let _ = self.device.stop();
        match self.samples.lock() {
            Ok(mut buffer) => std::mem::take(&mut *buffer),
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        }
    }
}

/// List default-system playback/capture device counts and names.
pub fn device_summary() -> Result<(Vec<String>, Vec<String>), String> {
    let context =
        Context::new(&[], None).map_err(|err| format!("Could not initialize audio: {err:?}"))?;
    let mut playback = Vec::new();
    let mut capture = Vec::new();
    context
        .with_devices(|playback_devices, capture_devices| {
            playback = playback_devices
                .iter()
                .map(|d| d.name().to_string())
                .collect();
            capture = capture_devices
                .iter()
                .map(|d| d.name().to_string())
                .collect();
        })
        .map_err(|err| format!("Could not enumerate audio devices: {err:?}"))?;
    Ok((playback, capture))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_roundtrip_and_resampling() {
        let samples: Vec<f32> = (0..1600)
            .map(|i| (i as f32 / 1600.0 * std::f32::consts::TAU).sin() * 0.5)
            .collect();
        let wav = encode_wav_mono(&samples, STT_INPUT_RATE).unwrap();
        let (decoded, rate) = decode_wav_to_mono(&wav).unwrap();
        assert_eq!(rate, STT_INPUT_RATE);
        assert_eq!(decoded.len(), samples.len());
        let max_err = decoded
            .iter()
            .zip(&samples)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0_f32, f32::max);
        assert!(max_err < 0.001, "max error {max_err}");
        let up = resample_linear(&decoded, STT_INPUT_RATE, TTS_OUTPUT_RATE);
        assert_eq!(up.len(), samples.len() * 3 / 2);
        assert_eq!(resample_linear(&decoded, 16000, 16000), decoded);
        assert!(resample_linear(&[], 16000, 24000).is_empty());
        let pcm = f32_to_pcm16_le(&[0.0, 0.5, -0.5]);
        assert_eq!(pcm.len(), 6);
        let back = pcm16_le_to_f32(&pcm);
        assert!((back[1] - 0.5).abs() < 0.001);
        let stereo = mono_to_stereo(&[0.25, -0.25]);
        assert_eq!(stereo, vec![0.25, 0.25, -0.25, -0.25]);
        assert!(decode_wav_to_mono(b"not a wav").is_err());
    }

    #[test]
    fn markdown_is_prepared_for_speech() {
        let source = "# Title\n\nHello **bold** [link](https://example.com) and `code`.\n\n- item one\n> quote\n\n```rust\nfn main() {}\n```\n\n![alt text](image.png)";
        let speech = markdown_to_speech(source);
        assert!(speech.contains("Title"));
        assert!(speech.contains("Hello bold link and code."));
        assert!(!speech.contains("**"));
        assert!(!speech.contains("https://"));
        assert!(speech.contains("item one"));
        assert!(speech.contains("quote"));
        assert!(speech.contains("fn main() {}"));
        assert!(speech.contains("alt text"));
        assert!(markdown_to_speech("   ").is_empty());
    }

    #[test]
    fn speech_chunks_respect_limits() {
        let chunks = split_speech_chunks("one two three four five six seven", 10);
        assert_eq!(chunks, vec!["one two", "three four", "five six", "seven"]);
        let long = "abcdefghijklmnop";
        let chunks = split_speech_chunks(long, 5);
        assert_eq!(chunks, vec!["abcde", "fghij", "klmno", "p"]);
        assert!(split_speech_chunks("", 10).is_empty());
    }

    #[test]
    #[ignore = "requires a local audio device; run manually to record hardware availability"]
    fn manual_audio_playback_and_capture_check() {
        let tone: Vec<f32> = (0..(TTS_OUTPUT_RATE / 8))
            .map(|i| {
                (i as f32 / TTS_OUTPUT_RATE as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.02
            })
            .collect();
        let player = AudioPlayback::play_mono(tone, TTS_OUTPUT_RATE).expect("playback device");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !player.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(player.is_finished(), "playback did not finish");
        player.stop();

        let recorder = AudioRecorder::start(STT_INPUT_RATE, false).expect("capture device");
        std::thread::sleep(std::time::Duration::from_millis(250));
        let level = recorder.level();
        let samples = recorder.stop();
        println!(
            "captured {} samples at {} Hz, level {:.4}",
            samples.len(),
            STT_INPUT_RATE,
            level
        );
        assert!(!samples.is_empty(), "capture produced no samples");
    }

    #[test]
    #[ignore = "requires a local audio device; run manually to record hardware availability"]
    fn manual_audio_device_check() {
        let (playback, capture) = device_summary().unwrap();
        println!("playback devices: {playback:?}");
        println!("capture devices: {capture:?}");
        assert!(!playback.is_empty(), "no playback devices found");
        assert!(!capture.is_empty(), "no capture devices found");
    }
}
