//! Zero-dependency PCM16 and RIFF WAV encoding helpers for 16 kHz mono audio.

use crate::TARGET_SAMPLE_RATE;

/// Converts normalized `f32` samples (`[-1.0, 1.0]`) to signed 16-bit PCM.
///
/// Non-finite values (`NaN`, `±inf`) are mapped to `0`. Out-of-range values are
/// clamped to `[-1.0, 1.0]` before scaling by `32767.0`.
pub fn f32_to_pcm16_samples(samples: &[f32]) -> Vec<i16> {
    let mut out = Vec::with_capacity(samples.len());
    for &sample in samples {
        let value = if sample.is_finite() {
            (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
        } else {
            0
        };
        out.push(value);
    }
    out
}

/// Converts normalized `f32` samples (`[-1.0, 1.0]`) to little-endian PCM16 bytes.
pub fn f32_to_pcm16_le(samples: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(samples.len().saturating_mul(2));
    for &sample in samples {
        let value = if sample.is_finite() {
            (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
        } else {
            0
        };
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Converts signed 16-bit PCM samples to normalized `f32` (`[-1.0, 1.0]`).
pub fn pcm16_to_f32_samples(samples: &[i16]) -> Vec<f32> {
    samples
        .iter()
        .map(|&sample| (f32::from(sample) / 32768.0).clamp(-1.0, 1.0))
        .collect()
}

/// Converts little-endian PCM16 bytes to normalized `f32` samples (`[-1.0, 1.0]`).
///
/// Any trailing odd byte is ignored.
pub fn pcm16_le_to_f32(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|chunk| {
            let sample = i16::from_le_bytes(*chunk);
            (f32::from(sample) / 32768.0).clamp(-1.0, 1.0)
        })
        .collect()
}

/// Encodes normalized mono `f32` samples at 16 kHz into a valid RIFF WAV byte buffer.
pub fn encode_wav_16khz_mono(samples: &[f32]) -> Vec<u8> {
    encode_wav_mono(samples, TARGET_SAMPLE_RATE)
}

/// Encodes normalized mono `f32` samples at `sample_rate` Hz into a valid RIFF WAV byte buffer.
pub fn encode_wav_mono(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let channels: u16 = 1;
    let bits_per_sample: u16 = 16;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate: u32 = sample_rate.saturating_mul(u32::from(block_align));
    let data_len = u32::try_from(samples.len().saturating_mul(2))
        .expect("WAV payload exceeds 4 GiB RIFF limit");
    let riff_size = 36u32.saturating_add(data_len);

    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format tag
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());

    for &sample in samples {
        let value = if sample.is_finite() {
            (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
        } else {
            0
        };
        out.extend_from_slice(&value.to_le_bytes());
    }

    out
}

/// Encodes interleaved multi-channel `f32` samples into a RIFF WAV byte buffer.
///
/// Useful for encoding synthetic test fixtures (e.g., 48 kHz stereo WAV).
pub fn encode_wav_interleaved(samples: &[f32], sample_rate: u32, channels: u16) -> Vec<u8> {
    assert!(channels > 0, "channel count must be positive");
    let bits_per_sample: u16 = 16;
    let block_align: u16 = channels * (bits_per_sample / 8);
    let byte_rate: u32 = sample_rate.saturating_mul(u32::from(block_align));
    let data_len = u32::try_from(samples.len().saturating_mul(2))
        .expect("WAV payload exceeds 4 GiB RIFF limit");
    let riff_size = 36u32.saturating_add(data_len);

    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());

    for &sample in samples {
        let value = if sample.is_finite() {
            (sample.clamp(-1.0, 1.0) * 32767.0).round() as i16
        } else {
            0
        };
        out.extend_from_slice(&value.to_le_bytes());
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm16_clamps_and_sanitizes() {
        let input = [-2.5, -1.0, 0.0, 0.5, 1.0, 3.0, f32::NAN, f32::INFINITY];
        let samples = f32_to_pcm16_samples(&input);
        assert_eq!(samples, vec![-32767, -32767, 0, 16384, 32767, 32767, 0, 0]);
    }

    #[test]
    fn pcm16_le_round_trip() {
        let input = [0.0, 0.25, -0.5, 0.75, -0.9];
        let bytes = f32_to_pcm16_le(&input);
        assert_eq!(bytes.len(), input.len() * 2);
        let decoded = pcm16_le_to_f32(&bytes);
        for (a, b) in input.iter().zip(decoded.iter()) {
            assert!((a - b).abs() < 1e-3, "expected {a} ≈ {b}");
        }
    }

    #[test]
    fn wav_header_matches_16khz_mono_pcm16() {
        let input = [0.0f32, 0.5, -0.5, 1.0, -1.0];
        let wav = encode_wav_16khz_mono(&input);
        assert_eq!(wav.len(), 44 + input.len() * 2);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(
            u32::from_le_bytes([wav[4], wav[5], wav[6], wav[7]]),
            36 + (input.len() * 2) as u32
        );
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes([wav[16], wav[17], wav[18], wav[19]]), 16);
        assert_eq!(u16::from_le_bytes([wav[20], wav[21]]), 1); // PCM
        assert_eq!(u16::from_le_bytes([wav[22], wav[23]]), 1); // mono
        assert_eq!(
            u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]),
            16_000
        );
        assert_eq!(
            u32::from_le_bytes([wav[28], wav[29], wav[30], wav[31]]),
            32_000
        );
        assert_eq!(u16::from_le_bytes([wav[32], wav[33]]), 2); // block align
        assert_eq!(u16::from_le_bytes([wav[34], wav[35]]), 16); // bits
        assert_eq!(&wav[36..40], b"data");
        assert_eq!(
            u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]),
            (input.len() * 2) as u32
        );
    }

    #[test]
    fn empty_wav_is_valid_44_bytes() {
        let wav = encode_wav_16khz_mono(&[]);
        assert_eq!(wav.len(), 44);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes([wav[4], wav[5], wav[6], wav[7]]), 36);
        assert_eq!(u32::from_le_bytes([wav[40], wav[41], wav[42], wav[43]]), 0);
    }
}
