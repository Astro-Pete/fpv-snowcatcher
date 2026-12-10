//! Raw IQ captures in the upstream `.cs16` format.
//!
//! `NAME.cs16`: interleaved little-endian int16 I,Q pairs (the chip's 12-bit value << 4).
//! `NAME.json`: one JSON object. Keys used upstream (fpvDROID `recording.h`, `recording_meta.h`):
//! `format`, `sample_rate`, `centre_hz`, `shift_hz`, `samples`, `source`, `gain_db`, `path_b`;
//! wsdr_probe writes a Wi-Fi `channel` instead of `centre_hz`. Unknown keys are kept.
//! Path B of a two-path capture is `NAME_b.cs16`, with no .json of its own.

use num_complex::Complex32;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

/// Full scale of an int16 sample, so samples come out in roughly +-1.0.
const SCALE: f32 = 1.0 / 32768.0;

#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("{path}: bad metadata: {source}")]
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> CaptureError + '_ {
    move |source| CaptureError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// The `.json` beside a capture.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CaptureMeta {
    #[serde(default = "cs16")]
    pub format: String,
    pub sample_rate: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub centre_hz: Option<f64>,
    /// Where the carrier sat relative to the centre (tuning "beside the channel").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shift_hz: Option<f64>,
    /// Wi-Fi channel number (wsdr_probe captures).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub samples: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gain_db: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path_b: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

fn cs16() -> String {
    "cs16".into()
}

/// `NAME.json` for `NAME.cs16`; for `NAME_b.cs16` falls back to path A's `NAME.json`.
pub fn meta_path_for(cs16: &Path) -> PathBuf {
    let own = cs16.with_extension("json");
    if own.exists() {
        return own;
    }
    let stem = cs16
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    match stem.strip_suffix("_b") {
        Some(a) => cs16.with_file_name(format!("{a}.json")),
        None => own,
    }
}

pub fn read_meta(cs16: &Path) -> Result<CaptureMeta, CaptureError> {
    let path = meta_path_for(cs16);
    let text = std::fs::read_to_string(&path).map_err(io_err(&path))?;
    serde_json::from_str(&text).map_err(|source| CaptureError::Json { path, source })
}

/// Number of IQ samples in a `.cs16` file.
pub fn sample_count(cs16: &Path) -> Result<u64, CaptureError> {
    Ok(std::fs::metadata(cs16).map_err(io_err(cs16))?.len() / 4)
}

/// Reads a `.cs16` file in blocks of complex samples.
pub struct Cs16Reader {
    inner: BufReader<File>,
    path: PathBuf,
    buf: Vec<u8>,
    scale: f32,
}

impl Cs16Reader {
    pub fn open(path: &Path) -> Result<Self, CaptureError> {
        let f = File::open(path).map_err(io_err(path))?;
        Ok(Self {
            inner: BufReader::with_capacity(1 << 20, f),
            path: path.to_path_buf(),
            buf: Vec::new(),
            scale: SCALE,
        })
    }

    /// Multiply each int16 by `scale` instead of 1/32768. Upstream's tools use 1/16 (the chip's 12-bit value).
    pub fn with_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Skip `samples` IQ samples from the start of the file.
    pub fn seek_samples(&mut self, samples: u64) -> Result<(), CaptureError> {
        use std::io::{Seek, SeekFrom};
        self.inner
            .seek(SeekFrom::Start(samples * 4))
            .map_err(io_err(&self.path))?;
        Ok(())
    }

    /// Fills `out` with up to `max` samples (cleared first). Returns the number read; 0 at the end.
    pub fn read_block(
        &mut self,
        out: &mut Vec<Complex32>,
        max: usize,
    ) -> Result<usize, CaptureError> {
        out.clear();
        self.buf.resize(max * 4, 0);
        let mut filled = 0;
        while filled < self.buf.len() {
            let n = self
                .inner
                .read(&mut self.buf[filled..])
                .map_err(io_err(&self.path))?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        let scale = self.scale;
        out.extend(self.buf[..filled].as_chunks::<4>().0.iter().map(|c| {
            let i = i16::from_le_bytes([c[0], c[1]]);
            let q = i16::from_le_bytes([c[2], c[3]]);
            Complex32::new(f32::from(i) * scale, f32::from(q) * scale)
        }));
        Ok(out.len())
    }
}

/// Writes a `.cs16` file, and its `.json` on [`Cs16Writer::finish`].
pub struct Cs16Writer {
    inner: BufWriter<File>,
    path: PathBuf,
    samples: u64,
}

impl Cs16Writer {
    pub fn create(path: &Path) -> Result<Self, CaptureError> {
        let f = File::create(path).map_err(io_err(path))?;
        Ok(Self {
            inner: BufWriter::with_capacity(1 << 20, f),
            path: path.to_path_buf(),
            samples: 0,
        })
    }

    pub fn write(&mut self, samples: &[Complex32]) -> Result<(), CaptureError> {
        let to_i16 = |v: f32| (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16;
        for s in samples {
            let mut b = [0u8; 4];
            b[..2].copy_from_slice(&to_i16(s.re).to_le_bytes());
            b[2..].copy_from_slice(&to_i16(s.im).to_le_bytes());
            self.inner.write_all(&b).map_err(io_err(&self.path))?;
        }
        self.samples += samples.len() as u64;
        Ok(())
    }

    /// Flushes the samples and writes the `.json` (with `samples` filled in).
    pub fn finish(mut self, mut meta: CaptureMeta) -> Result<(), CaptureError> {
        self.inner.flush().map_err(io_err(&self.path))?;
        meta.samples = Some(self.samples);
        let json_path = self.path.with_extension("json");
        let text = serde_json::to_string(&meta).map_err(|source| CaptureError::Json {
            path: json_path.clone(),
            source,
        })?;
        std::fs::write(&json_path, text + "\n").map_err(io_err(&json_path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("fpv-dvr-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("cap.cs16");
        let samples: Vec<Complex32> = (0..1000)
            .map(|n| Complex32::from_polar(0.5, n as f32 * 0.1))
            .collect();

        let mut w = Cs16Writer::create(&path).unwrap();
        w.write(&samples).unwrap();
        let meta = CaptureMeta {
            format: "cs16".into(),
            sample_rate: 40e6,
            centre_hz: Some(5_770e6),
            source: Some("test".into()),
            ..Default::default()
        };
        w.finish(meta.clone()).unwrap();

        let back = read_meta(&path).unwrap();
        assert_eq!(back.samples, Some(1000));
        assert_eq!(back.centre_hz, meta.centre_hz);
        assert_eq!(sample_count(&path).unwrap(), 1000);

        let mut r = Cs16Reader::open(&path).unwrap();
        let mut out = Vec::new();
        assert_eq!(r.read_block(&mut out, 4096).unwrap(), 1000);
        assert!(out.iter().zip(&samples).all(|(a, b)| (a - b).norm() < 1e-4));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn reads_upstream_app_metadata() {
        let text = r#"{"format":"cs16","sample_rate":40000000,"centre_hz":5770000000,"shift_hz":-1000000,"samples":40000000,"source":"fpvDROID watch","gain_db":15,"path_b":"PREFIX_b.cs16"}"#;
        let m: CaptureMeta = serde_json::from_str(text).unwrap();
        assert_eq!(m.shift_hz, Some(-1e6));
        assert_eq!(m.path_b.as_deref(), Some("PREFIX_b.cs16"));
    }
}
