use std::f32::consts::PI;
use std::io::Cursor;

use voztra_audio::{
    AUDIO_EXTENSIONS, AudioBlockIterator, AudioError, DecodeConfig, MEDIA_EXTENSIONS,
    TARGET_SAMPLE_RATE, VIDEO_EXTENSIONS,
};

fn sine_pcm16_interleaved(
    sample_rate: u32,
    duration_secs: f32,
    freq_hz: f32,
    channels: u16,
) -> Vec<i16> {
    let frames = (sample_rate as f32 * duration_secs).round() as usize;
    let mut out = Vec::with_capacity(frames * usize::from(channels));
    for n in 0..frames {
        let t = n as f32 / sample_rate as f32;
        let sample = (0.5 * (2.0 * PI * freq_hz * t).sin() * 32767.0).round() as i16;
        for _ in 0..channels {
            out.push(sample);
        }
    }
    out
}

fn pcm16_to_le_bytes(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// Goertzel power at `target_freq` Hz for a mono signal sampled at `sample_rate` Hz.
fn goertzel_power(samples: &[f32], sample_rate: f64, target_freq: f64) -> f64 {
    let k = (0.5 + (samples.len() as f64 * target_freq) / sample_rate).floor();
    let omega = (2.0 * std::f64::consts::PI * k) / samples.len() as f64;
    let coeff = 2.0 * omega.cos();
    let mut s_prev = 0.0f64;
    let mut s_prev2 = 0.0f64;
    for &sample in samples {
        let s = f64::from(sample) + coeff * s_prev - s_prev2;
        s_prev2 = s_prev;
        s_prev = s;
    }
    let power = s_prev2 * s_prev2 + s_prev * s_prev - coeff * s_prev * s_prev2;
    power / (samples.len() as f64 * samples.len() as f64)
}

// ---------------------------------------------------------------------------
// Minimal pure-Rust ISO/MP4 & QuickTime MOV builder (no external binaries)
// ---------------------------------------------------------------------------

fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn mp4_full_box(kind: &[u8; 4], version: u8, flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(4 + payload.len());
    body.push(version);
    body.extend_from_slice(&flags.to_be_bytes()[1..4]);
    body.extend_from_slice(payload);
    mp4_box(kind, &body)
}

fn build_ftyp(major: &[u8; 4], compat: &[&[u8; 4]]) -> Vec<u8> {
    let mut payload = Vec::new();
    payload.extend_from_slice(major);
    payload.extend_from_slice(&0u32.to_be_bytes()); // minor_version
    for brand in compat {
        payload.extend_from_slice(*brand);
    }
    mp4_box(b"ftyp", &payload)
}

fn build_mvhd(timescale: u32, duration: u32, next_track_id: u32) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
    p.extend_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
    p.extend_from_slice(&[0u8; 10]); // reserved
    // Unity matrix (9 * u32)
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        p.extend_from_slice(&v.to_be_bytes());
    }
    p.extend_from_slice(&[0u8; 24]); // pre_defined
    p.extend_from_slice(&next_track_id.to_be_bytes());
    mp4_full_box(b"mvhd", 0, 0, &p)
}

fn build_tkhd(track_id: u32, duration_ms: u32, is_video: bool) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    p.extend_from_slice(&track_id.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes()); // reserved
    p.extend_from_slice(&duration_ms.to_be_bytes());
    p.extend_from_slice(&[0u8; 8]); // reserved
    p.extend_from_slice(&0u16.to_be_bytes()); // layer
    p.extend_from_slice(&0u16.to_be_bytes()); // alternate_group
    p.extend_from_slice(&(if is_video { 0u16 } else { 0x0100u16 }).to_be_bytes()); // volume
    p.extend_from_slice(&0u16.to_be_bytes()); // reserved
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        p.extend_from_slice(&v.to_be_bytes());
    }
    let width = if is_video { 16u32 << 16 } else { 0 };
    let height = if is_video { 16u32 << 16 } else { 0 };
    p.extend_from_slice(&width.to_be_bytes());
    p.extend_from_slice(&height.to_be_bytes());
    mp4_full_box(b"tkhd", 0, 3, &p) // enabled + in_movie
}

fn build_mdhd(timescale: u32, duration: u32) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u32.to_be_bytes()); // modification_time
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.extend_from_slice(&0x55C4u16.to_be_bytes()); // language "und"
    p.extend_from_slice(&0u16.to_be_bytes()); // pre_defined
    mp4_full_box(b"mdhd", 0, 0, &p)
}

fn build_hdlr(handler_type: &[u8; 4], name: &str) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
    p.extend_from_slice(handler_type);
    p.extend_from_slice(&[0u8; 12]); // reserved
    p.extend_from_slice(name.as_bytes());
    p.push(0); // null terminator
    mp4_full_box(b"hdlr", 0, 0, &p)
}

fn build_video_trak(track_id: u32, duration_ms: u32) -> Vec<u8> {
    // VisualSampleEntry for `avc1` (78 bytes base + optional avcC).
    let mut avc1 = Vec::new();
    avc1.extend_from_slice(&[0u8; 6]); // reserved
    avc1.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    avc1.extend_from_slice(&[0u8; 16]); // pre_defined + reserved
    avc1.extend_from_slice(&16u16.to_be_bytes()); // width
    avc1.extend_from_slice(&16u16.to_be_bytes()); // height
    avc1.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // horizresolution 72 dpi
    avc1.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // vertresolution 72 dpi
    avc1.extend_from_slice(&0u32.to_be_bytes()); // reserved
    avc1.extend_from_slice(&1u16.to_be_bytes()); // frame_count
    avc1.extend_from_slice(&[0u8; 32]); // compressorname
    avc1.extend_from_slice(&0x0018u16.to_be_bytes()); // depth
    avc1.extend_from_slice(&(-1i16).to_be_bytes()); // pre_defined = -1
    let entry = mp4_box(b"avc1", &avc1);

    let mut stsd_p = Vec::new();
    stsd_p.extend_from_slice(&1u32.to_be_bytes()); // entry_count
    stsd_p.extend_from_slice(&entry);
    let stsd = mp4_full_box(b"stsd", 0, 0, &stsd_p);

    let stts = mp4_full_box(b"stts", 0, 0, &0u32.to_be_bytes());
    let stsc = mp4_full_box(b"stsc", 0, 0, &0u32.to_be_bytes());
    let stsz = mp4_full_box(b"stsz", 0, 0, &[0u8; 8]);
    let stco = mp4_full_box(b"stco", 0, 0, &0u32.to_be_bytes());

    let mut stbl_p = Vec::new();
    stbl_p.extend_from_slice(&stsd);
    stbl_p.extend_from_slice(&stts);
    stbl_p.extend_from_slice(&stsc);
    stbl_p.extend_from_slice(&stsz);
    stbl_p.extend_from_slice(&stco);
    let stbl = mp4_box(b"stbl", &stbl_p);

    let minf = mp4_box(b"minf", &stbl);
    let mut mdia_p = Vec::new();
    mdia_p.extend_from_slice(&build_mdhd(1000, duration_ms));
    mdia_p.extend_from_slice(&build_hdlr(b"vide", "VideoHandler"));
    mdia_p.extend_from_slice(&minf);
    let mdia = mp4_box(b"mdia", &mdia_p);

    let mut trak_p = Vec::new();
    trak_p.extend_from_slice(&build_tkhd(track_id, duration_ms, true));
    trak_p.extend_from_slice(&mdia);
    mp4_box(b"trak", &trak_p)
}

fn build_audio_trak(
    track_id: u32,
    sample_rate: u32,
    channels: u16,
    frames: u32,
    duration_ms: u32,
    mdat_payload_offset: u32,
) -> Vec<u8> {
    // AudioSampleEntry v0 for `sowt` (16-bit little-endian signed PCM).
    let mut sowt = Vec::new();
    sowt.extend_from_slice(&[0u8; 6]); // reserved
    sowt.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    sowt.extend_from_slice(&0u16.to_be_bytes()); // version 0
    sowt.extend_from_slice(&[0u8; 6]); // revision + vendor
    sowt.extend_from_slice(&channels.to_be_bytes());
    sowt.extend_from_slice(&16u16.to_be_bytes()); // sample_size (bits)
    sowt.extend_from_slice(&[0u8; 4]); // compression_id + packet_size
    sowt.extend_from_slice(&(sample_rate << 16).to_be_bytes()); // 16.16 fixed-point
    let entry = mp4_box(b"sowt", &sowt);

    let mut stsd_p = Vec::new();
    stsd_p.extend_from_slice(&1u32.to_be_bytes());
    stsd_p.extend_from_slice(&entry);
    let stsd = mp4_full_box(b"stsd", 0, 0, &stsd_p);

    // 1 stts entry: all frames have delta = 1.
    let mut stts_p = Vec::new();
    stts_p.extend_from_slice(&1u32.to_be_bytes());
    stts_p.extend_from_slice(&frames.to_be_bytes());
    stts_p.extend_from_slice(&1u32.to_be_bytes());
    let stts = mp4_full_box(b"stts", 0, 0, &stts_p);

    // 1 stsc entry: chunk 1 contains all frames.
    let mut stsc_p = Vec::new();
    stsc_p.extend_from_slice(&1u32.to_be_bytes());
    stsc_p.extend_from_slice(&1u32.to_be_bytes()); // first_chunk
    stsc_p.extend_from_slice(&frames.to_be_bytes()); // samples_per_chunk
    stsc_p.extend_from_slice(&1u32.to_be_bytes()); // sample_description_index
    let stsc = mp4_full_box(b"stsc", 0, 0, &stsc_p);

    // Constant sample size = channels * 2 bytes per PCM frame.
    let mut stsz_p = Vec::new();
    stsz_p.extend_from_slice(&(u32::from(channels) * 2).to_be_bytes());
    stsz_p.extend_from_slice(&frames.to_be_bytes());
    let stsz = mp4_full_box(b"stsz", 0, 0, &stsz_p);

    // Single chunk offset pointing directly into `mdat`.
    let mut stco_p = Vec::new();
    stco_p.extend_from_slice(&1u32.to_be_bytes());
    stco_p.extend_from_slice(&mdat_payload_offset.to_be_bytes());
    let stco = mp4_full_box(b"stco", 0, 0, &stco_p);

    let mut stbl_p = Vec::new();
    stbl_p.extend_from_slice(&stsd);
    stbl_p.extend_from_slice(&stts);
    stbl_p.extend_from_slice(&stsc);
    stbl_p.extend_from_slice(&stsz);
    stbl_p.extend_from_slice(&stco);
    let stbl = mp4_box(b"stbl", &stbl_p);

    let smhd = mp4_full_box(b"smhd", 0, 0, &[0u8; 4]);
    let mut minf_p = Vec::new();
    minf_p.extend_from_slice(&smhd);
    minf_p.extend_from_slice(&stbl);
    let minf = mp4_box(b"minf", &minf_p);

    let mut mdia_p = Vec::new();
    mdia_p.extend_from_slice(&build_mdhd(sample_rate, frames));
    mdia_p.extend_from_slice(&build_hdlr(b"soun", "SoundHandler"));
    mdia_p.extend_from_slice(&minf);
    let mdia = mp4_box(b"mdia", &mdia_p);

    let mut trak_p = Vec::new();
    trak_p.extend_from_slice(&build_tkhd(track_id, duration_ms, false));
    trak_p.extend_from_slice(&mdia);
    mp4_box(b"trak", &trak_p)
}

fn build_isomp4_container(
    major_brand: &[u8; 4],
    compat: &[&[u8; 4]],
    include_video_track: bool,
    audio: Option<(&[i16], u32, u16)>,
) -> Vec<u8> {
    let ftyp = build_ftyp(major_brand, compat);
    let (frames, duration_ms, pcm_bytes) = match audio {
        Some((samples, rate, channels)) => {
            let frames = (samples.len() / usize::from(channels)) as u32;
            let duration_ms = ((u64::from(frames) * 1000) / u64::from(rate)) as u32;
            (frames, duration_ms, pcm16_to_le_bytes(samples))
        }
        None => (0, 1000, Vec::new()),
    };

    // Build once with placeholder offset 0 to measure exact moov size, then patch `stco`.
    let build_moov = |mdat_payload_offset: u32| {
        let mut moov_p = Vec::new();
        let next_id = 1 + u32::from(include_video_track) + u32::from(audio.is_some());
        moov_p.extend_from_slice(&build_mvhd(1000, duration_ms, next_id));
        let mut track_id = 1;
        if include_video_track {
            moov_p.extend_from_slice(&build_video_trak(track_id, duration_ms));
            track_id += 1;
        }
        if let Some((_, rate, channels)) = audio {
            moov_p.extend_from_slice(&build_audio_trak(
                track_id,
                rate,
                channels,
                frames,
                duration_ms,
                mdat_payload_offset,
            ));
        }
        mp4_box(b"moov", &moov_p)
    };

    let moov_len = build_moov(0).len();
    let mdat_payload_offset = (ftyp.len() + moov_len + 8) as u32;
    let moov = build_moov(mdat_payload_offset);
    let mdat = mp4_box(b"mdat", &pcm_bytes);

    let mut out = Vec::with_capacity(ftyp.len() + moov.len() + mdat.len());
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov);
    out.extend_from_slice(&mdat);
    out
}

// ---------------------------------------------------------------------------
// Minimal pure-Rust Matroska (MKV) & WebM builder (no external binaries)
// ---------------------------------------------------------------------------

fn ebml_vint_size(len: usize) -> Vec<u8> {
    if len < 0x7F {
        vec![0x80 | (len as u8)]
    } else if len < 0x3FFF {
        let v = 0x4000u16 | (len as u16);
        v.to_be_bytes().to_vec()
    } else if len < 0x1F_FFFF {
        let v = 0x20_0000u32 | (len as u32);
        v.to_be_bytes()[1..4].to_vec()
    } else {
        let v = 0x1000_0000u32 | (len as u32);
        v.to_be_bytes().to_vec()
    }
}

fn ebml_elem(id: &[u8], payload: &[u8]) -> Vec<u8> {
    let size = ebml_vint_size(payload.len());
    let mut out = Vec::with_capacity(id.len() + size.len() + payload.len());
    out.extend_from_slice(id);
    out.extend_from_slice(&size);
    out.extend_from_slice(payload);
    out
}

fn ebml_uint(id: &[u8], val: u64) -> Vec<u8> {
    let bytes = val.to_be_bytes();
    let start = bytes
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(bytes.len() - 1);
    ebml_elem(id, &bytes[start..])
}

fn ebml_f64(id: &[u8], val: f64) -> Vec<u8> {
    ebml_elem(id, &val.to_be_bytes())
}

fn mkv_track_video(track_num: u64, codec_id: &str) -> Vec<u8> {
    let mut video = Vec::new();
    video.extend_from_slice(&ebml_uint(&[0xB0], 16)); // PixelWidth
    video.extend_from_slice(&ebml_uint(&[0xBA], 16)); // PixelHeight

    let mut entry = Vec::new();
    entry.extend_from_slice(&ebml_uint(&[0xD7], track_num)); // TrackNumber
    entry.extend_from_slice(&ebml_uint(&[0x73, 0xC5], track_num)); // TrackUID
    entry.extend_from_slice(&ebml_uint(&[0x83], 1)); // TrackType = video
    entry.extend_from_slice(&ebml_uint(&[0x88], 1)); // FlagDefault = 1
    entry.extend_from_slice(&ebml_elem(&[0x86], codec_id.as_bytes())); // CodecID
    entry.extend_from_slice(&ebml_elem(&[0xE0], &video)); // Video
    ebml_elem(&[0xAE], &entry)
}

fn mkv_track_subtitle(track_num: u64) -> Vec<u8> {
    let mut entry = Vec::new();
    entry.extend_from_slice(&ebml_uint(&[0xD7], track_num));
    entry.extend_from_slice(&ebml_uint(&[0x73, 0xC5], track_num));
    entry.extend_from_slice(&ebml_uint(&[0x83], 17)); // TrackType = subtitle
    entry.extend_from_slice(&ebml_elem(&[0x86], b"S_TEXT/UTF8"));
    ebml_elem(&[0xAE], &entry)
}

fn mkv_track_audio(
    track_num: u64,
    codec_id: &str,
    sample_rate: f64,
    channels: u64,
    bit_depth: Option<u64>,
    is_default: bool,
) -> Vec<u8> {
    let mut audio = Vec::new();
    audio.extend_from_slice(&ebml_f64(&[0xB5], sample_rate)); // SamplingFrequency
    audio.extend_from_slice(&ebml_uint(&[0x9F], channels)); // Channels
    if let Some(depth) = bit_depth {
        audio.extend_from_slice(&ebml_uint(&[0x62, 0x64], depth)); // BitDepth
    }

    let mut entry = Vec::new();
    entry.extend_from_slice(&ebml_uint(&[0xD7], track_num));
    entry.extend_from_slice(&ebml_uint(&[0x73, 0xC5], track_num));
    entry.extend_from_slice(&ebml_uint(&[0x83], 2)); // TrackType = audio
    entry.extend_from_slice(&ebml_uint(&[0x88], u64::from(is_default))); // FlagDefault
    entry.extend_from_slice(&ebml_elem(&[0x86], codec_id.as_bytes()));
    entry.extend_from_slice(&ebml_elem(&[0xE1], &audio)); // Audio
    ebml_elem(&[0xAE], &entry)
}

fn mkv_simple_block(track_num: u8, rel_ts_ms: i16, payload: &[u8]) -> Vec<u8> {
    let mut block = Vec::with_capacity(4 + payload.len());
    block.push(0x80 | track_num); // single-byte VINT track number
    block.extend_from_slice(&rel_ts_ms.to_be_bytes());
    block.push(0x80); // keyframe flag
    block.extend_from_slice(payload);
    ebml_elem(&[0xA3], &block)
}

fn build_ebml_container(
    doc_type: &str,
    duration_ms: f64,
    tracks: Vec<Vec<u8>>,
    cluster_blocks: Vec<Vec<u8>>,
) -> Vec<u8> {
    let mut header_p = Vec::new();
    header_p.extend_from_slice(&ebml_uint(&[0x42, 0x86], 1)); // EBMLVersion
    header_p.extend_from_slice(&ebml_uint(&[0x42, 0xF7], 1)); // EBMLReadVersion
    header_p.extend_from_slice(&ebml_uint(&[0x42, 0xF2], 4)); // EBMLMaxIDLength
    header_p.extend_from_slice(&ebml_uint(&[0x42, 0xF3], 8)); // EBMLMaxSizeLength
    header_p.extend_from_slice(&ebml_elem(&[0x42, 0x82], doc_type.as_bytes())); // DocType
    header_p.extend_from_slice(&ebml_uint(&[0x42, 0x87], 4)); // DocTypeVersion
    header_p.extend_from_slice(&ebml_uint(&[0x42, 0x85], 2)); // DocTypeReadVersion
    let header = ebml_elem(&[0x1A, 0x45, 0xDF, 0xA3], &header_p);

    let mut info_p = Vec::new();
    info_p.extend_from_slice(&ebml_uint(&[0x2A, 0xD7, 0xB1], 1_000_000)); // TimestampScale = 1 ms
    info_p.extend_from_slice(&ebml_f64(&[0x44, 0x89], duration_ms)); // Duration in ms
    info_p.extend_from_slice(&ebml_elem(&[0x4D, 0x80], b"voztra-test")); // MuxingApp
    info_p.extend_from_slice(&ebml_elem(&[0x57, 0x41], b"voztra-test")); // WritingApp
    let info = ebml_elem(&[0x15, 0x49, 0xA9, 0x66], &info_p);

    let mut tracks_p = Vec::new();
    for t in tracks {
        tracks_p.extend_from_slice(&t);
    }
    let tracks_elem = ebml_elem(&[0x16, 0x54, 0xAE, 0x6B], &tracks_p);

    let mut segment_p = Vec::new();
    segment_p.extend_from_slice(&info);
    segment_p.extend_from_slice(&tracks_elem);

    if !cluster_blocks.is_empty() {
        let mut cluster_p = Vec::new();
        cluster_p.extend_from_slice(&ebml_uint(&[0xE7], 0)); // Timestamp = 0 ms
        for block in cluster_blocks {
            cluster_p.extend_from_slice(&block);
        }
        segment_p.extend_from_slice(&ebml_elem(&[0x1F, 0x43, 0xB6, 0x75], &cluster_p));
    }

    let segment = ebml_elem(&[0x18, 0x53, 0x80, 0x67], &segment_p);

    let mut out = Vec::with_capacity(header.len() + segment.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&segment);
    out
}

fn pcm_blocks_for_mkv(track_num: u8, pcm: &[i16], sample_rate: u32, channels: u16) -> Vec<Vec<u8>> {
    let frames_per_chunk = (sample_rate / 10) as usize; // 100 ms blocks
    let samples_per_chunk = frames_per_chunk * usize::from(channels);
    pcm.chunks(samples_per_chunk)
        .enumerate()
        .map(|(i, chunk)| {
            let rel_ts = (i * 100) as i16;
            let bytes = pcm16_to_le_bytes(chunk);
            mkv_simple_block(track_num, rel_ts, &bytes)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Integration tests
// ---------------------------------------------------------------------------

#[test]
fn extracts_and_resamples_audio_from_mp4_ignoring_video_track() {
    let pcm = sine_pcm16_interleaved(48_000, 1.5, 440.0, 2);
    let mp4 = build_isomp4_container(b"isom", &[b"isom", b"mp42"], true, Some((&pcm, 48_000, 2)));

    let cfg = DecodeConfig {
        block_seconds: 1.0,
        overlap_secs: 0.25,
        target_sample_rate: TARGET_SAMPLE_RATE,
    };
    let blocks: Vec<_> =
        AudioBlockIterator::from_media_source(Box::new(Cursor::new(mp4)), Some("mp4"), cfg)
            .expect("open MP4 with video + audio tracks")
            .collect::<Result<Vec<_>, _>>()
            .expect("decode MP4 audio track");

    assert_eq!(blocks.len(), 2);
    assert!((blocks[0].offset_secs - 0.0).abs() < 1e-6);
    assert!((blocks[1].offset_secs - 0.75).abs() < 1e-6);
    let overlap_samples = 4_000;
    assert_eq!(
        &blocks[0].samples[blocks[0].samples.len() - overlap_samples..],
        &blocks[1].samples[..overlap_samples]
    );
    let dur = blocks[0].total_duration_secs.expect("MP4 duration");
    assert!((dur - 1.5).abs() < 0.05, "unexpected MP4 duration: {dur}");

    let p_440 = goertzel_power(&blocks[0].samples, f64::from(TARGET_SAMPLE_RATE), 440.0);
    let p_1000 = goertzel_power(&blocks[0].samples, f64::from(TARGET_SAMPLE_RATE), 1000.0);
    assert!(p_440 > 0.04, "expected strong 440 Hz tone, got {p_440}");
    assert!(p_440 > p_1000 * 100.0);
}

#[test]
fn extracts_audio_from_quicktime_mov_even_with_misleading_extension() {
    let pcm = sine_pcm16_interleaved(16_000, 1.0, 523.25, 1);
    let mov = build_isomp4_container(b"qt  ", &[b"qt  "], true, Some((&pcm, 16_000, 1)));

    let blocks: Vec<_> = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(mov)),
        Some("txt"), // misleading hint — container must still probe as MOV/ISOMP4
        DecodeConfig::for_live(),
    )
    .expect("open QuickTime MOV")
    .collect::<Result<Vec<_>, _>>()
    .expect("decode MOV audio track");

    let samples: Vec<f32> = blocks.into_iter().flat_map(|b| b.samples).collect();
    assert_eq!(samples.len(), 16_000);
    let p_523 = goertzel_power(&samples, f64::from(TARGET_SAMPLE_RATE), 523.25);
    assert!(p_523 > 0.04, "expected strong 523.25 Hz tone, got {p_523}");
}

#[test]
fn extracts_audio_from_mkv_ignoring_video_and_subtitle_tracks() {
    let pcm = sine_pcm16_interleaved(48_000, 1.2, 440.0, 2);
    let tracks = vec![
        mkv_track_video(1, "V_MPEG4/ISO/AVC"),
        mkv_track_subtitle(2),
        mkv_track_audio(3, "A_PCM/INT/LIT", 48_000.0, 2, Some(16), true),
    ];
    let mut blocks_raw = vec![mkv_simple_block(1, 0, &[0xAA, 0xBB, 0xCC])]; // dummy video packet
    blocks_raw.push(mkv_simple_block(2, 0, b"Hello subtitle")); // dummy subtitle packet
    blocks_raw.extend(pcm_blocks_for_mkv(3, &pcm, 48_000, 2));

    let mkv = build_ebml_container("matroska", 1200.0, tracks, blocks_raw);
    let cfg = DecodeConfig {
        block_seconds: 1.0,
        overlap_secs: 0.2,
        target_sample_rate: TARGET_SAMPLE_RATE,
    };
    let blocks: Vec<_> =
        AudioBlockIterator::from_media_source(Box::new(Cursor::new(mkv)), Some("mkv"), cfg)
            .expect("open MKV")
            .collect::<Result<Vec<_>, _>>()
            .expect("decode MKV audio track");

    assert_eq!(blocks.len(), 2);
    let dur = blocks[0]
        .total_duration_secs
        .expect("MKV MediaInfo duration");
    assert!((dur - 1.2).abs() < 0.05, "unexpected MKV duration: {dur}");
    let overlap_samples = 3_200;
    assert_eq!(
        &blocks[0].samples[blocks[0].samples.len() - overlap_samples..],
        &blocks[1].samples[..overlap_samples]
    );
    let p_440 = goertzel_power(&blocks[0].samples, f64::from(TARGET_SAMPLE_RATE), 440.0);
    assert!(
        p_440 > 0.04,
        "expected strong 440 Hz tone from MKV, got {p_440}"
    );
}

#[test]
fn extracts_audio_from_webm_and_reports_opus_hint_when_unsupported() {
    // 1. WebM with natively decodable PCM audio track.
    let pcm = sine_pcm16_interleaved(16_000, 0.8, 330.0, 1);
    let webm_pcm = build_ebml_container(
        "webm",
        800.0,
        vec![
            mkv_track_video(1, "V_VP9"),
            mkv_track_audio(2, "A_PCM/INT/LIT", 16_000.0, 1, Some(16), true),
        ],
        pcm_blocks_for_mkv(2, &pcm, 16_000, 1),
    );
    let samples: Vec<f32> = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(webm_pcm)),
        Some("webm"),
        DecodeConfig::for_live(),
    )
    .expect("open WebM PCM")
    .flat_map(|b| b.expect("block").samples)
    .collect();
    assert_eq!(samples.len(), 12_800);
    assert!(goertzel_power(&samples, 16_000.0, 330.0) > 0.04);

    // 2. WebM with Opus audio track (not decoded natively by pure-Rust symphonia 0.6).
    let webm_opus = build_ebml_container(
        "webm",
        1000.0,
        vec![
            mkv_track_video(1, "V_VP9"),
            mkv_track_audio(2, "A_OPUS", 48_000.0, 2, None, true),
        ],
        vec![mkv_simple_block(2, 0, &[0xFC, 0xFF, 0xFE])],
    );
    let err = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(webm_opus)),
        Some("webm"),
        DecodeConfig::default(),
    )
    .err()
    .expect("Opus WebM without FFmpeg must return UnsupportedCodec");
    assert!(
        matches!(&err, AudioError::UnsupportedCodec(msg) if msg.contains("Opus") && msg.contains("FFmpeg")),
        "unexpected error for Opus WebM: {err:?}"
    );
}

#[test]
fn multi_audio_mkv_skips_unsupported_default_track_for_decodable_track() {
    let pcm = sine_pcm16_interleaved(16_000, 0.5, 440.0, 1);
    let mkv = build_ebml_container(
        "matroska",
        500.0,
        vec![
            mkv_track_video(1, "V_VP9"),
            mkv_track_audio(2, "A_OPUS", 48_000.0, 2, None, true),
            mkv_track_audio(3, "A_PCM/INT/LIT", 16_000.0, 1, Some(16), false),
        ],
        pcm_blocks_for_mkv(3, &pcm, 16_000, 1),
    );
    let samples: Vec<f32> = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(mkv)),
        Some("mkv"),
        DecodeConfig::for_live(),
    )
    .expect("should fall back to decodable PCM track")
    .flat_map(|b| b.expect("block").samples)
    .collect();
    assert_eq!(samples.len(), 8_000);
    assert!(goertzel_power(&samples, 16_000.0, 440.0) > 0.04);
}

#[test]
fn rejects_video_only_containers_with_no_audio_stream() {
    let mp4_video_only = build_isomp4_container(b"isom", &[b"isom"], true, None);
    assert!(matches!(
        AudioBlockIterator::from_media_source(
            Box::new(Cursor::new(mp4_video_only)),
            Some("mp4"),
            DecodeConfig::default(),
        ),
        Err(AudioError::NoAudioStream)
    ));

    let mkv_video_only = build_ebml_container(
        "matroska",
        1000.0,
        vec![mkv_track_video(1, "V_MPEG4/ISO/AVC")],
        vec![mkv_simple_block(1, 0, &[0x01, 0x02])],
    );
    assert!(matches!(
        AudioBlockIterator::from_media_source(
            Box::new(Cursor::new(mkv_video_only)),
            Some("mkv"),
            DecodeConfig::default(),
        ),
        Err(AudioError::NoAudioStream)
    ));

    let webm_video_only = build_ebml_container(
        "webm",
        1000.0,
        vec![mkv_track_video(1, "V_VP9")],
        vec![mkv_simple_block(1, 0, &[0x01, 0x02])],
    );
    assert!(matches!(
        AudioBlockIterator::from_media_source(
            Box::new(Cursor::new(webm_video_only)),
            Some("webm"),
            DecodeConfig::default(),
        ),
        Err(AudioError::NoAudioStream)
    ));
}

#[test]
fn media_extension_constants_include_required_video_formats() {
    for ext in ["mp4", "mkv", "mov", "webm"] {
        assert!(
            VIDEO_EXTENSIONS.contains(&ext),
            "missing {ext} in VIDEO_EXTENSIONS"
        );
        assert!(
            MEDIA_EXTENSIONS.contains(&ext),
            "missing {ext} in MEDIA_EXTENSIONS"
        );
    }
    for ext in AUDIO_EXTENSIONS {
        assert!(
            MEDIA_EXTENSIONS.contains(ext),
            "missing {ext} in MEDIA_EXTENSIONS"
        );
    }
    for ext in VIDEO_EXTENSIONS {
        assert!(
            MEDIA_EXTENSIONS.contains(ext),
            "missing {ext} in MEDIA_EXTENSIONS"
        );
    }
    assert_eq!(
        MEDIA_EXTENSIONS.len(),
        AUDIO_EXTENSIONS.len() + VIDEO_EXTENSIONS.len()
    );
}
