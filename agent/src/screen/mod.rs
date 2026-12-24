//! Native screen capture (scrap) -> downscale -> JPEG. Frames are chunked and sent over a
//! WebRTC data channel. Capture stops when the session's kill switch is set.

use crate::device::{perm, SessionCtl, SCREEN_PERMISSION_MSG};
use scrap::{Capturer, Display};
use serde_json::json;
use std::io::ErrorKind::WouldBlock;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::Sender;

const FPS: u64 = 30;
const MAX_WIDTH: usize = 1920;
pub const MAX_QUALITY: u8 = 85;
pub const MIN_QUALITY: u8 = 45;
const STILL_QUALITY: u8 = 95;
/// Once the screen has been still this long, the last frame is re-sent at STILL_QUALITY.
const SHARPEN_AFTER: Duration = Duration::from_millis(250);

pub enum CaptureMsg {
    Info(String),
    Frame(Vec<u8>),
    Error(String),
}

/// 8-byte header: frame id (u32 LE), chunk index (u16 LE), chunk count (u16 LE).
pub fn chunk(frame_id: u32, data: &[u8], size: usize) -> Vec<Vec<u8>> {
    let total = data.len().div_ceil(size).max(1) as u16;
    (0..total as usize)
        .map(|i| {
            let part = &data[(i * size).min(data.len())..((i + 1) * size).min(data.len())];
            let mut m = Vec::with_capacity(8 + part.len());
            m.extend_from_slice(&frame_id.to_le_bytes());
            m.extend_from_slice(&(i as u16).to_le_bytes());
            m.extend_from_slice(&total.to_le_bytes());
            m.extend_from_slice(part);
            m
        })
        .collect()
}

/// BGRA with row stride -> tightly packed BGRA, box-averaged down to at most `max_w` wide.
pub fn pack_scaled(src: &[u8], w: usize, h: usize, stride: usize, max_w: usize) -> (Vec<u8>, usize, usize) {
    if w <= max_w {
        let mut out = Vec::with_capacity(w * h * 4);
        for y in 0..h {
            out.extend_from_slice(&src[y * stride..y * stride + w * 4]);
        }
        return (out, w, h);
    }
    let (ow, oh) = (max_w, (h * max_w / w).max(1));
    let mut out = Vec::with_capacity(ow * oh * 4);
    for y in 0..oh {
        let (y0, y1) = (y * h / oh, ((y + 1) * h).div_ceil(oh));
        for x in 0..ow {
            let (x0, x1) = (x * w / ow, ((x + 1) * w).div_ceil(ow));
            let mut sum = [0u32; 3];
            for row in y0..y1 {
                for px in src[row * stride + x0 * 4..row * stride + x1 * 4].chunks_exact(4) {
                    sum[0] += px[0] as u32;
                    sum[1] += px[1] as u32;
                    sum[2] += px[2] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            out.extend_from_slice(&[(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8, 255]);
        }
    }
    (out, ow, oh)
}

fn encode_strip(bgra: &[u8], w: usize, h: usize, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(w * h / 4);
    let mut enc = jpeg_encoder::Encoder::new(&mut out, quality);
    enc.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4); // chroma subsampling smears coloured text
    enc.encode(bgra, w as u16, h as u16, jpeg_encoder::ColorType::Bgra).ok()?;
    Some(out)
}

/// Offsets of the SOF0 and SOS segments in a baseline JPEG, and where the entropy-coded data starts.
fn jpeg_layout(j: &[u8]) -> Option<(usize, usize, usize)> {
    let (mut at, mut sof) = (2, None);
    loop {
        let len = u16::from_be_bytes([*j.get(at + 2)?, *j.get(at + 3)?]) as usize;
        match j[at + 1] {
            0xC0 => sof = Some(at),
            0xDA => return Some((sof?, at, at + 2 + len)),
            _ => {}
        }
        at += 2 + len;
    }
}

/// Encodes horizontal strips in parallel and joins them into one baseline JPEG with restart markers.
fn encode_jpeg(bgra: &[u8], w: usize, h: usize, quality: u8, threads: usize) -> Option<Vec<u8>> {
    let strip_rows = h.div_ceil(8).div_ceil(threads.max(1)); // in 8-pixel blocks; every strip but the last is equal
    let interval = strip_rows * w.div_ceil(8);
    if strip_rows * 8 >= h || interval > u16::MAX as usize {
        return encode_strip(bgra, w, h, quality);
    }
    let strips: Vec<Option<Vec<u8>>> = std::thread::scope(|s| {
        let jobs: Vec<_> = bgra[..w * h * 4]
            .chunks(strip_rows * 8 * w * 4)
            .map(|c| s.spawn(move || encode_strip(c, w, c.len() / (w * 4), quality)))
            .collect();
        jobs.into_iter().map(|t| t.join().ok().flatten()).collect()
    });
    let mut out = Vec::with_capacity(strips.iter().flatten().map(Vec::len).sum());
    for (i, strip) in strips.iter().enumerate() {
        let strip = strip.as_ref()?;
        let (sof, sos, data) = jpeg_layout(strip)?;
        if i == 0 {
            out.extend_from_slice(&strip[..sos]);
            out[sof + 5..sof + 7].copy_from_slice(&(h as u16).to_be_bytes());
            out.extend_from_slice(&[0xFF, 0xDD, 0, 4]);
            out.extend_from_slice(&(interval as u16).to_be_bytes());
            out.extend_from_slice(&strip[sos..data]);
        } else {
            out.extend_from_slice(&[0xFF, 0xD0 + ((i - 1) % 8) as u8]);
        }
        out.extend_from_slice(&strip[data..strip.len() - 2]);
    }
    out.extend_from_slice(&[0xFF, 0xD9]);
    Some(out)
}

/// Start capturing on a dedicated thread. Stops when `ctl.stop()` is called or the receiver is dropped.
pub fn spawn(ctl: Arc<SessionCtl>, tx: Sender<CaptureMsg>, quality: Arc<AtomicU8>) {
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).min(8);
    std::thread::spawn(move || {
        if !perm::screen_recording_ok() {
            eprintln!("{SCREEN_PERMISSION_MSG}");
            let _ = tx.blocking_send(CaptureMsg::Error(SCREEN_PERMISSION_MSG.to_string()));
            return;
        }
        while !ctl.is_stopped() {
            let idx = ctl.display.load(Ordering::Relaxed);
            let displays = match Display::all() {
                Ok(d) if !d.is_empty() => d,
                _ => {
                    std::thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            let infos: Vec<_> = displays
                .iter()
                .enumerate()
                .map(|(i, d)| json!({ "index": i, "width": d.width(), "height": d.height() }))
                .collect();
            let sel = idx.min(displays.len() - 1);
            let display = displays.into_iter().nth(sel).unwrap();
            let (w, h) = (display.width(), display.height());
            let mut cap = match Capturer::new(display) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("Screen capture failed to start: {e}");
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            };
            ctl.disp_w.store(w as u32, Ordering::Relaxed);
            ctl.disp_h.store(h as u32, Ordering::Relaxed);
            let info = json!({ "type": "display_info", "displays": infos, "selected": sel, "width": w, "height": h });
            if tx.blocking_send(CaptureMsg::Info(info.to_string())).is_err() {
                return;
            }

            let interval = Duration::from_millis(1000 / FPS);
            let mut next = Instant::now();
            // Last moving frame, and when it was sent.
            let mut blurry: Option<(Vec<u8>, usize, usize, Instant)> = None;
            loop {
                if ctl.is_stopped() || tx.is_closed() {
                    return;
                }
                if ctl.display.load(Ordering::Relaxed) != idx {
                    break; // user picked another display
                }
                let now = Instant::now();
                if now < next {
                    std::thread::sleep((next - now).min(Duration::from_millis(5)));
                    continue;
                }
                // Capture only when the network can take a frame, so the newest screen is never dropped.
                if tx.capacity() == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                    continue;
                }
                match cap.frame() {
                    Ok(f) => {
                        next = now + interval;
                        let (px, ow, oh) = pack_scaled(&f, w, h, f.len() / h, MAX_WIDTH);
                        let q = quality.load(Ordering::Relaxed);
                        if let Some(jpeg) = encode_jpeg(&px, ow, oh, q, threads) {
                            if tx.blocking_send(CaptureMsg::Frame(jpeg)).is_err() {
                                return; // channel gone: session over
                            }
                        }
                        blurry = Some((px, ow, oh, Instant::now()));
                    }
                    Err(e) if e.kind() == WouldBlock => {
                        if blurry.as_ref().is_some_and(|b| b.3.elapsed() >= SHARPEN_AFTER) {
                            let (px, ow, oh, _) = blurry.take().unwrap();
                            if let Some(jpeg) = encode_jpeg(&px, ow, oh, STILL_QUALITY, threads) {
                                if tx.blocking_send(CaptureMsg::Frame(jpeg)).is_err() {
                                    return;
                                }
                            }
                        }
                        std::thread::sleep(Duration::from_millis(4));
                    }
                    Err(_) => break, // e.g. resolution change: rebuild the capturer
                }
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunking_roundtrip() {
        let data: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
        let chunks = chunk(7, &data, 16_000);
        assert_eq!(chunks.len(), 4);
        let mut out = vec![];
        for (i, c) in chunks.iter().enumerate() {
            assert_eq!(u32::from_le_bytes(c[0..4].try_into().unwrap()), 7);
            assert_eq!(u16::from_le_bytes(c[4..6].try_into().unwrap()) as usize, i);
            assert_eq!(u16::from_le_bytes(c[6..8].try_into().unwrap()), 4);
            assert!(c.len() <= 8 + 16_000);
            out.extend_from_slice(&c[8..]);
        }
        assert_eq!(out, data);
    }

    #[test]
    fn packing_and_downscale() {
        // 1x2 image with 4 bytes of row padding: padding is dropped, pixels untouched
        let src = [1, 2, 3, 255, 0, 0, 0, 0, 4, 5, 6, 255, 0, 0, 0, 0];
        assert_eq!(pack_scaled(&src, 1, 2, 8, 1920), (vec![1, 2, 3, 255, 4, 5, 6, 255], 1, 2));
        // 4x2 -> 2x1 averages each 2x2 block
        let mut wide = vec![0u8; 4 * 4 * 2];
        for (i, px) in wide.chunks_exact_mut(4).enumerate() {
            px[0] = if i % 2 == 0 { 0 } else { 100 };
        }
        let (out, w, h) = pack_scaled(&wide, 4, 2, 16, 2);
        assert_eq!((w, h), (2, 1));
        assert_eq!(out, vec![50, 0, 0, 255, 50, 0, 0, 255]);
    }

    /// cargo test --release frame_cost -- --ignored --nocapture
    #[test]
    #[ignore]
    fn frame_cost() {
        let mut cap = Capturer::new(Display::primary().unwrap()).unwrap();
        let (w, h) = (cap.width(), cap.height());
        let src = loop {
            if let Ok(f) = cap.frame() {
                if f.iter().any(|b| *b != 0) {
                    break f.to_vec();
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let stride = src.len() / h;
        for q in [MAX_QUALITY, MIN_QUALITY] {
            let t = Instant::now();
            let mut size = 0;
            for _ in 0..30 {
                let (px, ow, oh) = pack_scaled(&src, w, h, stride, MAX_WIDTH);
                size = encode_jpeg(&px, ow, oh, q, 8).unwrap().len();
            }
            println!("quality {q}: {:?} per frame, {} KB", t.elapsed() / 30, size / 1024);
        }
    }

    #[test]
    fn jpeg_encodes() {
        let px = vec![128u8; 64 * 64 * 4];
        let j = encode_jpeg(&px, 64, 64, MAX_QUALITY, 1).unwrap();
        assert_eq!(&j[0..2], &[0xFF, 0xD8]);
    }

    #[test]
    fn parallel_strips_decode_to_the_same_picture() {
        for (w, h) in [(1920, 1080), (1366, 768), (203, 101)] {
            let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % w) as u8, (i / w * 3) as u8, (i * 7 % 251) as u8, 255]).collect();
            let decode = |j: Vec<u8>| jpeg_decoder::Decoder::new(&j[..]).decode().unwrap();
            let single = decode(encode_jpeg(&px, w, h, MAX_QUALITY, 1).unwrap());
            for threads in [3, 8, 12] {
                assert!(single == decode(encode_jpeg(&px, w, h, MAX_QUALITY, threads).unwrap()), "{w}x{h} x{threads}");
            }
        }
    }
}
