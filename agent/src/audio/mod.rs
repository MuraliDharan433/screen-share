//! Audio capture, reported per source:
//!  - System audio: WASAPI loopback on Windows. Not available on other configurations
//!    (macOS needs ScreenCaptureKit or a virtual device; not implemented yet).
//!  - Microphone: default input device (macOS prompts for Microphone permission on first use).
//! Output format: signed 16-bit little-endian mono PCM at 24 kHz, 20 ms chunks.

use crate::device::SessionCtl;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, SizedSample};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::Sender;

pub const OUT_RATE: u32 = 24_000;
pub const CHUNK_SAMPLES: usize = 480;
pub const SYSTEM_UNAVAILABLE: &str = "System audio is unavailable on this configuration.";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    System,
    Microphone,
}

/// Linear-interpolation resampler that keeps its fractional position across calls.
pub struct Resampler {
    step: f64,
    pos: f64,
    prev: f32,
}

impl Resampler {
    pub fn new(in_rate: u32) -> Self {
        Resampler { step: in_rate as f64 / OUT_RATE as f64, pos: 0.0, prev: 0.0 }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<i16>) {
        if input.is_empty() {
            return;
        }
        let mut seq = Vec::with_capacity(input.len() + 1);
        seq.push(self.prev);
        seq.extend_from_slice(input);
        while (self.pos.floor() as usize) + 1 < seq.len() {
            let i = self.pos.floor() as usize;
            let frac = (self.pos - i as f64) as f32;
            let s = seq[i] * (1.0 - frac) + seq[i + 1] * frac;
            out.push((s.clamp(-1.0, 1.0) * 32767.0) as i16);
            self.pos += self.step;
        }
        self.pos -= (seq.len() - 1) as f64;
        self.prev = seq[seq.len() - 1];
    }
}

struct Pipe {
    channels: usize,
    rs: Resampler,
    buf: Vec<i16>,
    tx: Sender<Vec<u8>>,
}

impl Pipe {
    fn push(&mut self, data: &[f32]) {
        let mono: Vec<f32> = data.chunks_exact(self.channels).map(|f| f.iter().sum::<f32>() / self.channels as f32).collect();
        self.rs.process(&mono, &mut self.buf);
        while self.buf.len() >= CHUNK_SAMPLES {
            let chunk: Vec<u8> = self.buf.drain(..CHUNK_SAMPLES).flat_map(|s| s.to_le_bytes()).collect();
            let _ = self.tx.try_send(chunk); // drop if the consumer is behind
        }
    }
}

fn build<T>(device: &cpal::Device, cfg: &cpal::StreamConfig, mut pipe: Pipe) -> Result<cpal::Stream, String>
where
    T: SizedSample + Send + 'static,
    f32: cpal::FromSample<T>,
{
    device
        .build_input_stream(
            cfg,
            move |data: &[T], _| {
                let v: Vec<f32> = data.iter().map(|s| s.to_sample::<f32>()).collect();
                pipe.push(&v);
            },
            |e| eprintln!("Audio stream error: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}

fn build_stream(source: Source, tx: Sender<Vec<u8>>) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let (device, config) = match source {
        Source::System => {
            if !cfg!(windows) {
                return Err(SYSTEM_UNAVAILABLE.to_string());
            }
            // On WASAPI, opening an input stream on the default *output* device records the loopback.
            let d = host.default_output_device().ok_or(SYSTEM_UNAVAILABLE)?;
            let c = d.default_output_config().map_err(|_| SYSTEM_UNAVAILABLE.to_string())?;
            (d, c)
        }
        Source::Microphone => {
            let d = host.default_input_device().ok_or("No microphone is available.")?;
            let c = d.default_input_config().map_err(|e| format!("Microphone unavailable: {e}"))?;
            (d, c)
        }
    };
    let pipe = Pipe { channels: config.channels() as usize, rs: Resampler::new(config.sample_rate().0), buf: vec![], tx };
    let fmt = config.sample_format();
    let cfg: cpal::StreamConfig = config.into();
    match fmt {
        SampleFormat::F32 => build::<f32>(&device, &cfg, pipe),
        SampleFormat::I16 => build::<i16>(&device, &cfg, pipe),
        SampleFormat::U16 => build::<u16>(&device, &cfg, pipe),
        other => Err(format!("Unsupported audio sample format: {other:?}")),
    }
}

/// Start capture on a dedicated thread (cpal streams are not Send). Blocks briefly to report
/// availability: Ok(()) when capturing, Err(message) when this source is unavailable.
/// Capture stops when `ctl.stop()` is called.
pub fn spawn(source: Source, ctl: Arc<SessionCtl>, tx: Sender<Vec<u8>>) -> Result<(), String> {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::spawn(move || match build_stream(source, tx).and_then(|s| s.play().map(|_| s).map_err(|e| e.to_string())) {
        Ok(stream) => {
            let _ = ready_tx.send(Ok(()));
            while !ctl.is_stopped() {
                std::thread::sleep(Duration::from_millis(50));
            }
            drop(stream);
        }
        Err(m) => {
            let _ = ready_tx.send(Err(m));
        }
    });
    ready_rx.recv_timeout(Duration::from_secs(5)).unwrap_or_else(|_| Err("Audio device did not respond.".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_ratio_and_level() {
        let mut r = Resampler::new(48_000);
        let mut out = vec![];
        // 100 ms of constant 0.5 across several uneven blocks
        for block in [1000usize, 1700, 2100] {
            r.process(&vec![0.5; block], &mut out);
        }
        let expected = (1000 + 1700 + 2100) / 2;
        assert!((out.len() as i64 - expected as i64).abs() <= 2, "got {}", out.len());
        // after the first sample (ramp from the 0.0 prior), level is ~0.5
        assert!(out.iter().skip(2).all(|&s| (s as i32 - 16383).abs() < 5));
    }

    #[test]
    fn mono_mix_and_chunking() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let mut p = Pipe { channels: 2, rs: Resampler::new(24_000), buf: vec![], tx };
        p.push(&vec![0.25f32; 2 * 1000]); // 1000 stereo frames at 24 kHz -> ~1000 samples
        let first = rx.try_recv().unwrap();
        assert_eq!(first.len(), CHUNK_SAMPLES * 2);
        assert!(rx.try_recv().is_ok());
        assert!(rx.try_recv().is_err()); // remainder stays buffered
    }
}
