//! WAV, reamostragem contínua para 16 kHz e captura do microfone (WASAPI, via cpal).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::engine::Msg;

pub const RATE: u32 = 16_000;

/// Lê um WAV (PCM 8/16/24/32 bits ou float 32/64) e devolve (amostras mono, taxa).
pub fn parse_wav(bytes: &[u8]) -> Result<(Vec<f32>, u32), String> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("não é um arquivo WAV".into());
    }
    let u16_at = |b: &[u8], i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
    let u32_at = |b: &[u8], i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    let (mut fmt, mut data) = (None, None);
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let len = u32_at(bytes, i + 4) as usize;
        let body = &bytes[i + 8..(i + 8).saturating_add(len).min(bytes.len())];
        match id {
            b"fmt " if body.len() >= 16 => {
                let mut tag = u16_at(body, 0);
                if tag == 0xFFFE && body.len() >= 26 {
                    tag = u16_at(body, 24); // WAVE_FORMAT_EXTENSIBLE: o formato real vem no GUID
                }
                fmt = Some((tag, u16_at(body, 2), u32_at(body, 4), u16_at(body, 14)));
            }
            b"data" => data = Some(body),
            _ => {}
        }
        i = (i + 8).saturating_add(len).saturating_add(len & 1);
    }
    let (tag, channels, rate, bits) = fmt.ok_or("WAV sem bloco \"fmt \"")?;
    let data = data.ok_or("WAV sem bloco \"data\"")?;
    if channels == 0 || !(4_000..=384_000).contains(&rate) {
        return Err(format!("WAV inválido: {channels} canais a {rate} Hz"));
    }
    let samples: Vec<f32> = match (tag, bits) {
        (1, 8) => data
            .iter()
            .map(|&b| (f32::from(b) - 128.0) / 128.0)
            .collect(),
        (1, 16) => data
            .as_chunks()
            .0
            .iter()
            .map(|&c| f32::from(i16::from_le_bytes(c)) / 32768.0)
            .collect(),
        (1, 24) => data
            .as_chunks()
            .0
            .iter()
            .map(|&[a, b, c]| (i32::from_le_bytes([0, a, b, c]) >> 8) as f32 / 8_388_608.0)
            .collect(),
        (1, 32) => data
            .as_chunks()
            .0
            .iter()
            .map(|&c| i32::from_le_bytes(c) as f32 / 2_147_483_648.0)
            .collect(),
        (3, 32) => data
            .as_chunks()
            .0
            .iter()
            .map(|&c| f32::from_le_bytes(c))
            .collect(),
        (3, 64) => data
            .as_chunks()
            .0
            .iter()
            .map(|&c| f64::from_le_bytes(c) as f32)
            .collect(),
        _ => {
            return Err(format!(
                "formato de WAV não suportado (tipo {tag}, {bits} bits)"
            ));
        }
    };
    Ok((downmix(&samples, channels as usize), rate))
}

pub fn downmix(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(channels)
        .map(|f| f.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Reamostrador sinc com janela, com estado: a saída não depende de como a entrada é fatiada.
pub struct Resampler {
    up: u64,
    down: u64,
    half: usize,
    taps: Vec<f32>, // `up` fases de 2*half pesos
    buf: Vec<f32>,  // entrada ainda necessária; começa em `base`
    base: i64,      // índice (na entrada) de buf[0]
    out: u64,       // próxima amostra de saída
    total: u64,     // amostras de entrada recebidas
}

impl Resampler {
    pub fn new(from: u32) -> Resampler {
        let gcd = |mut a: u64, mut b: u64| {
            while b != 0 {
                (a, b) = (b, a % b);
            }
            a
        };
        let g = gcd(u64::from(from), u64::from(RATE));
        let (up, down) = (u64::from(RATE) / g, u64::from(from) / g);
        let cutoff = (f64::from(RATE) / f64::from(from)).min(1.0);
        let half = (16.0 / cutoff).ceil() as usize;
        let mut taps = vec![0f32; up as usize * 2 * half];
        for (phase, row) in taps.chunks_exact_mut(2 * half).enumerate() {
            let frac = phase as f64 / up as f64;
            let weights: Vec<f64> = (0..2 * half)
                .map(|j| {
                    let dist = j as f64 - half as f64 + 1.0 - frac;
                    let x = std::f64::consts::PI * dist * cutoff;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                    let window = 0.5 + 0.5 * (std::f64::consts::PI * dist / half as f64).cos();
                    sinc * window.max(0.0)
                })
                .collect();
            let sum: f64 = weights.iter().sum();
            for (r, w) in row.iter_mut().zip(weights) {
                *r = (w / sum) as f32;
            }
        }
        Resampler {
            up,
            down,
            half,
            taps,
            // silêncio antes do começo, para a primeira janela
            buf: vec![0.0; half],
            base: -(half as i64),
            out: 0,
            total: 0,
        }
    }

    pub fn push(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if self.up == self.down {
            output.extend_from_slice(input);
            return;
        }
        self.total += input.len() as u64;
        self.buf.extend_from_slice(input);
        self.run(u64::MAX, output);
    }

    /// Completa a cauda com silêncio.
    pub fn finish(&mut self, output: &mut Vec<f32>) {
        if self.up == self.down {
            return;
        }
        let want = self.total * self.up / self.down;
        self.buf.extend(std::iter::repeat_n(0.0, self.half + 1));
        self.run(want, output);
    }

    fn run(&mut self, limit: u64, output: &mut Vec<f32>) {
        let width = 2 * self.half;
        while self.out < limit {
            let pos = self.out * self.down;
            let center = (pos / self.up) as i64;
            let start = (center - self.half as i64 + 1 - self.base) as usize;
            if start + width > self.buf.len() {
                break;
            }
            let row = &self.taps[(pos % self.up) as usize * width..][..width];
            output.push(
                self.buf[start..start + width]
                    .iter()
                    .zip(row)
                    .map(|(a, b)| a * b)
                    .sum(),
            );
            self.out += 1;
        }
        let center = (self.out * self.down / self.up) as i64;
        let drop = (center - self.half as i64 + 1 - self.base).clamp(0, self.buf.len() as i64);
        self.buf.drain(..drop as usize);
        self.base += drop;
    }
}

/// Nomes dos microfones ativos.
pub fn input_names() -> Vec<String> {
    cpal::default_host()
        .input_devices()
        .map(|devices| devices.filter_map(|d| device_name(&d)).collect())
        .unwrap_or_default()
}

fn device_name(device: &cpal::Device) -> Option<String> {
    Some(device.description().ok()?.name().to_string())
}

/// O que a captura avisa à interface.
pub enum CaptureError {
    Open(String),
    Lost(String),
}

/// Controle de uma gravação em andamento. O microfone só fica aberto enquanto a thread vive.
pub struct Capture {
    stop: Sender<()>,
}

impl Capture {
    /// `mic`: nome do dispositivo; vazio = padrão do Windows. Os blocos vão para `tx`, seguidos de
    /// `Msg::End` quando a captura para.
    pub fn start(
        id: u64,
        mic: String,
        tx: Sender<Msg>,
        level: Arc<AtomicU32>,
        on_error: impl Fn(CaptureError) + Send + Clone + 'static,
    ) -> Capture {
        let (stop, stopped) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = match std::env::var_os("DITADO_MIC_WAV") {
                Some(path) => from_file(id, path.as_ref(), &tx, &level, &stopped),
                None => from_device(id, &mic, &tx, &level, &stopped, on_error.clone()),
            };
            if let Err(e) = result {
                on_error(CaptureError::Open(e));
            }
            let _ = tx.send(Msg::End { id });
        });
        Capture { stop }
    }

    pub fn stop(self) {
        let _ = self.stop.send(());
    }
}

fn deliver(id: u64, rate: u32, samples: Vec<f32>, tx: &Sender<Msg>, level: &AtomicU32) {
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32).sqrt();
    level.store(rms.to_bits(), Ordering::Relaxed);
    let _ = tx.send(Msg::Audio { id, rate, samples });
}

/// Modo de teste: um WAV entregue em tempo real no lugar do microfone.
fn from_file(
    id: u64,
    path: &std::path::Path,
    tx: &Sender<Msg>,
    level: &AtomicU32,
    stopped: &Receiver<()>,
) -> Result<(), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (samples, rate) = parse_wav(&bytes)?;
    let chunk = rate as usize / 100;
    let start = Instant::now();
    for n in 0.. {
        let due = Duration::from_millis(10 * (n as u64 + 1));
        match stopped.recv_timeout(due.saturating_sub(start.elapsed())) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => break,
        }
        let from = (n * chunk).min(samples.len());
        let mut block = samples[from..(from + chunk).min(samples.len())].to_vec();
        block.resize(chunk, 0.0); // depois do fim, silêncio
        deliver(id, rate, block, tx, level);
    }
    Ok(())
}

fn from_device(
    id: u64,
    mic: &str,
    tx: &Sender<Msg>,
    level: &Arc<AtomicU32>,
    stopped: &Receiver<()>,
    on_error: impl Fn(CaptureError) + Send + 'static,
) -> Result<(), String> {
    let host = cpal::default_host();
    let chosen = (!mic.is_empty())
        .then(|| {
            host.input_devices()
                .ok()?
                .find(|d| device_name(d).as_deref() == Some(mic))
        })
        .flatten();
    // Se o microfone escolhido sumiu, usa o padrão.
    let device = chosen
        .or_else(|| host.default_input_device())
        .ok_or("nenhum microfone encontrado")?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let config = supported.config();
    let (rate, channels) = (config.sample_rate, config.channels as usize);
    let (tx, level) = (tx.clone(), level.clone());
    let failed = move |e: cpal::Error| {
        // troca de dispositivo padrão e falhas de prioridade não interrompem a captura
        if matches!(
            e.kind(),
            cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated
        ) {
            on_error(CaptureError::Lost(e.to_string()));
        }
    };
    macro_rules! stream {
        ($t:ty, $to_f32:expr) => {
            device.build_input_stream(
                config,
                move |data: &[$t], _: &_| {
                    let samples: Vec<f32> = data.iter().map(|&s| $to_f32(s)).collect();
                    deliver(id, rate, downmix(&samples, channels), &tx, &level);
                },
                failed,
                None,
            )
        };
    }
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => stream!(f32, |s| s),
        cpal::SampleFormat::I16 => stream!(i16, |s| f32::from(s) / 32768.0),
        cpal::SampleFormat::U16 => stream!(u16, |s| (f32::from(s) - 32768.0) / 32768.0),
        cpal::SampleFormat::I32 => stream!(i32, |s| s as f32 / 2_147_483_648.0),
        other => return Err(format!("formato de captura não suportado: {other}")),
    }
    .map_err(|e| e.to_string())?;
    stream.play().map_err(|e| e.to_string())?;
    let _ = stopped.recv();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(
        tag: u16,
        channels: u16,
        rate: u32,
        bits: u16,
        data: &[u8],
        extensible: bool,
    ) -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend(if extensible { 0xFFFEu16 } else { tag }.to_le_bytes());
        fmt.extend(channels.to_le_bytes());
        fmt.extend(rate.to_le_bytes());
        let block = channels * bits / 8;
        fmt.extend((rate * u32::from(block)).to_le_bytes());
        fmt.extend(block.to_le_bytes());
        fmt.extend(bits.to_le_bytes());
        if extensible {
            fmt.extend(22u16.to_le_bytes());
            fmt.extend(bits.to_le_bytes());
            fmt.extend(0u32.to_le_bytes());
            fmt.extend(tag.to_le_bytes());
            fmt.extend([0; 14]);
        }
        let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
        // um bloco desconhecido de tamanho ímpar antes, para testar o alinhamento
        out.extend(b"JUNK\x03\0\0\0abc\0");
        for (id, body) in [(&b"fmt "[..], &fmt[..]), (b"data", data)] {
            out.extend(id);
            out.extend((body.len() as u32).to_le_bytes());
            out.extend(body);
        }
        out
    }

    #[test]
    fn wav_pcm16_stereo_is_downmixed() {
        let data: Vec<u8> = [16384i16, 0, -16384, -16384]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let (x, rate) = parse_wav(&wav(1, 2, 44100, 16, &data, false)).unwrap();
        assert_eq!(rate, 44100);
        assert_eq!(x, vec![0.25, -0.5]);
    }

    #[test]
    fn wav_float_and_extensible() {
        let data: Vec<u8> = [0.5f32, -0.25]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        for ext in [false, true] {
            let (x, rate) = parse_wav(&wav(3, 1, 48000, 32, &data, ext)).unwrap();
            assert_eq!((x, rate), (vec![0.5, -0.25], 48000));
        }
    }

    #[test]
    fn wav_rejects_garbage() {
        assert!(parse_wav(b"nada").is_err());
        assert!(parse_wav(b"RIFF\0\0\0\0WAVE").is_err());
        assert!(parse_wav(&wav(2, 1, 16000, 4, &[0; 8], false)).is_err());
    }

    fn resample(x: &[f32], rate: u32, chunk: usize) -> Vec<f32> {
        let mut r = Resampler::new(rate);
        let mut out = Vec::new();
        for c in x.chunks(chunk) {
            r.push(c, &mut out);
        }
        r.finish(&mut out);
        out
    }

    #[test]
    fn resampler_is_continuous_across_chunks() {
        for rate in [8000, 11025, 22050, 44100, 48000, 96000] {
            let x: Vec<f32> = (0..rate)
                .map(|i| (i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin())
                .collect();
            let whole = resample(&x, rate, x.len());
            assert_eq!(whole.len(), 16000, "{rate}");
            for chunk in [1, 7, 480, 4411] {
                assert_eq!(resample(&x, rate, chunk), whole, "{rate}/{chunk}");
            }
            // e continua sendo a mesma senoide de 440 Hz, sem atraso
            for (i, &y) in whole.iter().enumerate().skip(100).take(15800) {
                let want = (i as f32 / 16000.0 * 440.0 * std::f32::consts::TAU).sin();
                assert!((y - want).abs() < 0.02, "{rate}: {i} {y} {want}");
            }
        }
    }

    #[test]
    fn resampler_16k_is_identity() {
        let x = [0.1, 0.2, 0.3];
        assert_eq!(resample(&x, 16000, 2), x);
    }
}
