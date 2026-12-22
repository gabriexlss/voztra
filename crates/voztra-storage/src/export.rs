//! Transcript serialization and export (`txt`, `srt`, `vtt`, `json`, `md`, `docx`, `csv`).
//!
//! Preserves v1.5 formatting for `txt`, `srt`, `vtt`, and `json` exactly,
//! including integer millisecond rounding to prevent carry bugs like
//! `00:00:59,1000`.
//!
//! Note: callers must not overwrite `job.segments` if the job is still
//! `JobStatus::Running` when an export completes.

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::path::Path;

use voztra_protocol::{Job, Segment};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

pub use voztra_protocol::{ExportFormat, ParseExportFormatError};

use crate::atomic::write_atomic_bytes;
use crate::error::{Result, StorageError};

/// UTF-8 Byte Order Mark prepended to CSV output so Excel opens accented
/// characters cleanly without mojibake.
const UTF8_BOM: &str = "\u{FEFF}";

/// Optional document metadata rendered in rich export formats (`md`, `docx`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExportMetadata {
    pub title: Option<String>,
    pub file_name: Option<String>,
    pub created_at: Option<String>,
    pub duration_secs: Option<f64>,
    pub language: Option<String>,
    pub engine: Option<String>,
    pub model: Option<String>,
    pub device: Option<String>,
}

impl ExportMetadata {
    /// Builds export metadata from a stored [`Job`] and the active segment list.
    pub fn from_job(job: &Job, segments: &[Segment]) -> Self {
        let title = job
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| non_empty(&job.file.name));

        let duration_secs = segments
            .iter()
            .map(|s| if s.end.is_finite() { s.end } else { 0.0 })
            .fold(0.0_f64, f64::max);

        let engine = job
            .engine
            .as_ref()
            .and_then(|e| non_empty(&e.name))
            .or_else(|| non_empty(&job.options.device).map(|_| "Whisper local".to_string()));

        Self {
            title,
            file_name: non_empty(&job.file.name),
            created_at: non_empty(&job.created_at),
            duration_secs: (duration_secs > 0.0).then_some(duration_secs),
            language: non_empty(&job.options.language),
            engine,
            model: non_empty(job.options.model.as_str()),
            device: non_empty(&job.options.device),
        }
    }

    fn effective_title(&self) -> &str {
        self.title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.file_name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or("Transcription")
    }

    fn entries(&self) -> Vec<(&'static str, String)> {
        let mut items = Vec::new();
        if let Some(file_name) = self.file_name.as_deref().and_then(non_empty) {
            items.push(("File", file_name));
        }
        if let Some(created_at) = self.created_at.as_deref().and_then(non_empty) {
            items.push(("Date", created_at));
        }
        if let Some(duration) = self.duration_secs.filter(|d| d.is_finite() && *d > 0.0) {
            items.push(("Duration", format_duration_hms(duration)));
        }
        if let Some(language) = self.language.as_deref().and_then(non_empty) {
            items.push(("Language", language));
        }
        if let Some(engine) = self.engine.as_deref().and_then(non_empty) {
            items.push(("Engine", engine));
        }
        if let Some(model) = self.model.as_deref().and_then(non_empty) {
            items.push(("Model", model));
        }
        if let Some(device) = self.device.as_deref().and_then(non_empty) {
            items.push(("Device", device));
        }
        items
    }
}

fn non_empty(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn clamp_seconds(seconds: f64) -> f64 {
    if seconds.is_finite() {
        seconds.max(0.0)
    } else {
        0.0
    }
}

/// Formats seconds as `HH:MM:SS<sep>mmm` using integer milliseconds to prevent
/// rounding overflows such as `00:00:59,1000`.
pub fn format_timestamp(seconds: f64, separator: char) -> String {
    let ms = (clamp_seconds(seconds) * 1000.0).round() as u64;
    let hours = ms / 3_600_000;
    let minutes = (ms / 60_000) % 60;
    let secs = (ms / 1_000) % 60;
    let millis = ms % 1_000;
    format!("{hours:02}:{minutes:02}:{secs:02}{separator}{millis:03}")
}

/// Formats seconds as `HH:MM:SS` using integer rounding.
fn format_duration_hms(seconds: f64) -> String {
    let total_secs = clamp_seconds(seconds).round() as u64;
    let hours = total_secs / 3_600;
    let minutes = (total_secs / 60) % 60;
    let secs = total_secs % 60;
    format!("{hours:02}:{minutes:02}:{secs:02}")
}

/// Escapes a CSV field according to RFC 4180.
fn csv_escape(field: &str) -> String {
    let needs_quotes = field.chars().any(|c| matches!(c, ',' | '"' | '\r' | '\n'));
    if !needs_quotes {
        return field.to_string();
    }
    let mut out = String::with_capacity(field.len() + 2);
    out.push('"');
    for ch in field.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

/// Escapes text for use inside a GFM Markdown table cell.
fn md_table_cell(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    for ch in normalized.chars() {
        match ch {
            '|' => out.push_str("\\|"),
            '\n' => out.push_str("<br>"),
            _ => out.push(ch),
        }
    }
    out
}

/// Collapses line breaks to spaces so Markdown titles and metadata lines stay single-line.
fn single_line(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Escapes XML 1.0 text content and strips forbidden control characters.
fn xml_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(ch),
            c if c < '\u{20}' => {
                // XML 1.0 forbids C0 control chars except HT, LF, and CR.
            }
            c => out.push(c),
        }
    }
    out
}

fn serialize_markdown(segments: &[Segment], metadata: Option<&ExportMetadata>) -> String {
    let mut out = String::new();
    let title = metadata
        .map(ExportMetadata::effective_title)
        .unwrap_or("Transcription");
    let _ = writeln!(out, "# {}", single_line(title));

    if let Some(meta) = metadata {
        let entries = meta.entries();
        if !entries.is_empty() {
            out.push('\n');
            for (label, value) in entries {
                let _ = writeln!(out, "- **{label}:** {}", single_line(&value));
            }
        }
    }

    out.push_str("\n## Transcript\n\n");
    if segments.is_empty() {
        out.push_str("_No transcript segments available._\n");
        return out;
    }

    let full_text = segments
        .iter()
        .map(|s| s.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if full_text.is_empty() {
        out.push_str("_No transcript text available._\n");
    } else {
        out.push_str(&full_text);
        out.push('\n');
    }

    out.push_str("\n## Segments\n\n");
    out.push_str("| # | Start | End | Text |\n");
    out.push_str("| --- | --- | --- | --- |\n");
    for (idx, seg) in segments.iter().enumerate() {
        let _ = writeln!(
            out,
            "| {} | {} | {} | {} |",
            idx + 1,
            format_timestamp(seg.start, '.'),
            format_timestamp(seg.end, '.'),
            md_table_cell(&seg.text)
        );
    }
    out
}

fn serialize_csv(segments: &[Segment]) -> String {
    let mut out = String::from(UTF8_BOM);
    out.push_str("index,start_sec,end_sec,start_time,end_time,text\r\n");
    for (idx, seg) in segments.iter().enumerate() {
        let start_sec = clamp_seconds(seg.start);
        let end_sec = clamp_seconds(seg.end);
        let _ = write!(
            out,
            "{},{:.3},{:.3},{},{},{}\r\n",
            idx + 1,
            start_sec,
            end_sec,
            format_timestamp(seg.start, '.'),
            format_timestamp(seg.end, '.'),
            csv_escape(&seg.text)
        );
    }
    out
}

const DOCX_CONTENT_TYPES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
  <Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/>
</Types>"#;

const DOCX_ROOT_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;

const DOCX_DOCUMENT_RELS_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

const DOCX_STYLES_XML: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:docDefaults>
    <w:rPrDefault>
      <w:rPr>
        <w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/>
        <w:sz w:val="22"/>
        <w:szCs w:val="22"/>
        <w:color w:val="1E293B"/>
      </w:rPr>
    </w:rPrDefault>
    <w:pPrDefault>
      <w:pPr>
        <w:spacing w:after="120" w:line="276" w:lineRule="auto"/>
      </w:pPr>
    </w:pPrDefault>
  </w:docDefaults>
  <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
    <w:name w:val="Normal"/>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Title">
    <w:name w:val="Title"/>
    <w:basedOn w:val="Normal"/>
    <w:pPr>
      <w:spacing w:before="0" w:after="160"/>
    </w:pPr>
    <w:rPr>
      <w:b/>
      <w:sz w:val="36"/>
      <w:szCs w:val="36"/>
      <w:color w:val="0F172A"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Heading2">
    <w:name w:val="heading 2"/>
    <w:basedOn w:val="Normal"/>
    <w:pPr>
      <w:spacing w:before="240" w:after="100"/>
    </w:pPr>
    <w:rPr>
      <w:b/>
      <w:sz w:val="26"/>
      <w:szCs w:val="26"/>
      <w:color w:val="334155"/>
    </w:rPr>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Metadata">
    <w:name w:val="Metadata"/>
    <w:basedOn w:val="Normal"/>
    <w:pPr>
      <w:spacing w:before="0" w:after="40" w:line="240" w:lineRule="auto"/>
    </w:pPr>
    <w:rPr>
      <w:sz w:val="20"/>
      <w:szCs w:val="20"/>
      <w:color w:val="475569"/>
    </w:rPr>
  </w:style>
</w:styles>"#;

fn push_xml_text_with_breaks(out: &mut String, text: &str) {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = normalized.split('\n');
    if let Some(first) = lines.next() {
        let _ = write!(
            out,
            "<w:t xml:space=\"preserve\">{}</w:t>",
            xml_escape(first)
        );
        for line in lines {
            out.push_str("<w:br/>");
            let _ = write!(
                out,
                "<w:t xml:space=\"preserve\">{}</w:t>",
                xml_escape(line)
            );
        }
    }
}

fn build_docx_document_xml(segments: &[Segment], metadata: Option<&ExportMetadata>) -> String {
    let mut xml = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>"#,
    );

    let title = metadata
        .map(ExportMetadata::effective_title)
        .unwrap_or("Transcription");
    let _ = write!(
        xml,
        "<w:p><w:pPr><w:pStyle w:val=\"Title\"/></w:pPr><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
        xml_escape(&single_line(title))
    );

    if let Some(meta) = metadata {
        for (label, value) in meta.entries() {
            let _ = write!(
                xml,
                "<w:p><w:pPr><w:pStyle w:val=\"Metadata\"/></w:pPr>\
<w:r><w:rPr><w:b/></w:rPr><w:t xml:space=\"preserve\">{label}: </w:t></w:r>\
<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                xml_escape(&single_line(&value))
            );
        }
    }

    xml.push_str(
        "<w:p><w:pPr><w:pStyle w:val=\"Heading2\"/></w:pPr><w:r><w:t>Transcript</w:t></w:r></w:p>",
    );

    if segments.is_empty() {
        xml.push_str(
            "<w:p><w:r><w:rPr><w:i/><w:color w:val=\"64748B\"/></w:rPr>\
<w:t>No transcript segments available.</w:t></w:r></w:p>",
        );
    } else {
        for seg in segments {
            let start = format_timestamp(seg.start, '.');
            let end = format_timestamp(seg.end, '.');
            let _ = write!(
                xml,
                "<w:p><w:r><w:rPr><w:b/><w:sz w:val=\"18\"/><w:szCs w:val=\"18\"/><w:color w:val=\"64748B\"/></w:rPr>\
<w:t xml:space=\"preserve\">[{start} --&gt; {end}] </w:t></w:r><w:r>"
            );
            push_xml_text_with_breaks(&mut xml, &seg.text);
            xml.push_str("</w:r></w:p>");
        }
    }

    // Standard Letter page geometry with 1-inch (1440 twips) margins.
    xml.push_str(
        "<w:sectPr><w:pgSz w:w=\"12240\" w:h=\"15840\"/>\
<w:pgMar w:top=\"1440\" w:right=\"1440\" w:bottom=\"1440\" w:left=\"1440\" \
w:header=\"720\" w:footer=\"720\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
    );
    xml
}

fn serialize_docx(segments: &[Segment], metadata: Option<&ExportMetadata>) -> Result<Vec<u8>> {
    let document_xml = build_docx_document_xml(segments, metadata);
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);

        let entries = [
            ("[Content_Types].xml", DOCX_CONTENT_TYPES_XML),
            ("_rels/.rels", DOCX_ROOT_RELS_XML),
            ("word/_rels/document.xml.rels", DOCX_DOCUMENT_RELS_XML),
            ("word/styles.xml", DOCX_STYLES_XML),
            ("word/document.xml", document_xml.as_str()),
        ];

        for (name, content) in entries {
            writer
                .start_file(name, options)
                .map_err(|err| StorageError::Validation(format!("DOCX ZIP error: {err}")))?;
            writer.write_all(content.as_bytes())?;
        }
        writer
            .finish()
            .map_err(|err| StorageError::Validation(format!("DOCX ZIP finalize error: {err}")))?;
    }
    Ok(cursor.into_inner())
}

/// Serializes transcript segments into a UTF-8 text format (`txt`, `srt`, `vtt`,
/// `json`, `md`, `csv`).
///
/// For binary formats such as [`ExportFormat::Docx`], use
/// [`serialize_transcript_bytes`] or [`export_to_file_with_metadata`].
pub fn serialize_transcript(segments: &[Segment], format: ExportFormat) -> Result<String> {
    match format {
        ExportFormat::Txt => Ok(segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")),
        ExportFormat::Json => Ok(serde_json::to_string_pretty(segments)?),
        ExportFormat::Srt => {
            let body = segments
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    format!(
                        "{}\n{} --> {}\n{}\n",
                        i + 1,
                        format_timestamp(s.start, ','),
                        format_timestamp(s.end, ','),
                        s.text
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Ok(body)
        }
        ExportFormat::Vtt => {
            let body = segments
                .iter()
                .map(|s| {
                    format!(
                        "{} --> {}\n{}\n",
                        format_timestamp(s.start, '.'),
                        format_timestamp(s.end, '.'),
                        s.text
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Ok(format!("WEBVTT\n\n{body}"))
        }
        ExportFormat::Md => Ok(serialize_markdown(segments, None)),
        ExportFormat::Csv => Ok(serialize_csv(segments)),
        ExportFormat::Docx => Err(StorageError::Validation(
            "DOCX is a binary format; use serialize_transcript_bytes or export_to_file".to_string(),
        )),
    }
}

/// Serializes transcript segments into raw bytes for any [`ExportFormat`],
/// optionally embedding [`ExportMetadata`] for rich formats (`md`, `docx`).
pub fn serialize_transcript_bytes(
    segments: &[Segment],
    format: ExportFormat,
    metadata: Option<&ExportMetadata>,
) -> Result<Vec<u8>> {
    match format {
        ExportFormat::Md => Ok(serialize_markdown(segments, metadata).into_bytes()),
        ExportFormat::Docx => serialize_docx(segments, metadata),
        other => Ok(serialize_transcript(segments, other)?.into_bytes()),
    }
}

/// Serializes and atomically writes transcript segments to `path`.
pub fn export_to_file(
    segments: &[Segment],
    format: ExportFormat,
    path: impl AsRef<Path>,
) -> Result<()> {
    export_to_file_with_metadata(segments, format, None, path)
}

/// Serializes (with optional metadata for `md`/`docx`) and atomically writes
/// transcript segments to `path`.
pub fn export_to_file_with_metadata(
    segments: &[Segment],
    format: ExportFormat,
    metadata: Option<&ExportMetadata>,
    path: impl AsRef<Path>,
) -> Result<()> {
    let bytes = serialize_transcript_bytes(segments, format, metadata)?;
    write_atomic_bytes(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::str::FromStr;
    use voztra_protocol::SegmentTiming;
    use zip::ZipArchive;

    fn sample_segments() -> Vec<Segment> {
        vec![
            Segment {
                timing: None,
                start: 0.0,
                end: 59.9996,
                text: "Olá mundo.".to_string(),
                words: vec![],
            },
            Segment {
                timing: Some(SegmentTiming::Approximate),
                start: 3661.234,
                end: 3665.5,
                text: "Segunda linha.".to_string(),
                words: vec![],
            },
        ]
    }

    fn sample_metadata() -> ExportMetadata {
        ExportMetadata {
            title: Some("Reunião semanal".to_string()),
            file_name: Some("reuniao_2026.mp3".to_string()),
            created_at: Some("2026-12-22T18:30:00Z".to_string()),
            duration_secs: Some(3665.5),
            language: Some("pt".to_string()),
            engine: Some("Whisper local".to_string()),
            model: Some("small".to_string()),
            device: Some("vulkan:0".to_string()),
        }
    }

    #[test]
    fn timestamp_avoids_1000ms_rollover_and_clamps_negatives() {
        assert_eq!(format_timestamp(59.9996, ','), "00:01:00,000");
        assert_eq!(format_timestamp(3599.9999, '.'), "01:00:00.000");
        assert_eq!(format_timestamp(-3.5, ','), "00:00:00,000");
        assert_eq!(format_timestamp(f64::NAN, '.'), "00:00:00.000");
        assert_eq!(format_timestamp(f64::INFINITY, ','), "00:00:00,000");
    }

    #[test]
    fn formats_txt_exact() {
        let out = serialize_transcript(&sample_segments(), ExportFormat::Txt).unwrap();
        assert_eq!(out, "Olá mundo.\nSegunda linha.");
    }

    #[test]
    fn formats_srt_exact() {
        let out = serialize_transcript(&sample_segments(), ExportFormat::Srt).unwrap();
        assert_eq!(
            out,
            "1\n00:00:00,000 --> 00:01:00,000\nOlá mundo.\n\n2\n01:01:01,234 --> 01:01:05,500\nSegunda linha.\n"
        );
    }

    #[test]
    fn formats_vtt_exact() {
        let out = serialize_transcript(&sample_segments(), ExportFormat::Vtt).unwrap();
        assert_eq!(
            out,
            "WEBVTT\n\n00:00:00.000 --> 00:01:00.000\nOlá mundo.\n\n01:01:01.234 --> 01:01:05.500\nSegunda linha.\n"
        );
    }

    #[test]
    fn formats_json_pretty_two_spaces() {
        let segments = sample_segments();
        let out = serialize_transcript(&segments, ExportFormat::Json).unwrap();
        assert!(out.starts_with("[\n  {"));
        let parsed: Vec<Segment> = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed, segments);
    }

    #[test]
    fn formats_markdown_with_metadata_and_escaped_table() {
        let segments = vec![
            Segment {
                timing: None,
                start: 0.0,
                end: 12.5,
                text: "A | B\nlinha dois".to_string(),
                words: vec![],
            },
            Segment {
                timing: None,
                start: 12.5,
                end: 25.0,
                text: "Café com pão".to_string(),
                words: vec![],
            },
        ];
        let meta = sample_metadata();
        let bytes = serialize_transcript_bytes(&segments, ExportFormat::Md, Some(&meta)).unwrap();
        let md = String::from_utf8(bytes).unwrap();

        assert!(md.starts_with("# Reunião semanal\n"));
        assert!(md.contains("- **File:** reuniao_2026.mp3\n"));
        assert!(md.contains("- **Date:** 2026-12-22T18:30:00Z\n"));
        assert!(md.contains("- **Duration:** 01:01:06\n"));
        assert!(md.contains("- **Language:** pt\n"));
        assert!(md.contains("- **Engine:** Whisper local\n"));
        assert!(md.contains("- **Model:** small\n"));
        assert!(md.contains("- **Device:** vulkan:0\n"));
        assert!(md.contains("## Transcript\n\nA | B\nlinha dois\n\nCafé com pão\n"));
        assert!(md.contains("| # | Start | End | Text |\n"));
        assert!(md.contains("| 1 | 00:00:00.000 | 00:00:12.500 | A \\| B<br>linha dois |\n"));
        assert!(md.contains("| 2 | 00:00:12.500 | 00:00:25.000 | Café com pão |\n"));

        let empty_md = serialize_transcript(&[], ExportFormat::Md).unwrap();
        assert!(empty_md.starts_with("# Transcription\n"));
        assert!(empty_md.contains("_No transcript segments available._"));
        assert!(!empty_md.contains("## Segments"));
    }

    #[test]
    fn formats_csv_rfc4180_with_utf8_bom() {
        let segments = vec![
            Segment {
                timing: None,
                start: 0.0,
                end: 5.25,
                text: "Olá, \"mundo\"!\nSegunda linha".to_string(),
                words: vec![],
            },
            Segment {
                timing: None,
                start: -1.0,
                end: 10.1234,
                text: "Simples e acentuação".to_string(),
                words: vec![],
            },
        ];
        let out = serialize_transcript(&segments, ExportFormat::Csv).unwrap();
        assert!(out.starts_with(UTF8_BOM));
        let body = out.strip_prefix(UTF8_BOM).unwrap();
        let expected = concat!(
            "index,start_sec,end_sec,start_time,end_time,text\r\n",
            "1,0.000,5.250,00:00:00.000,00:00:05.250,\"Olá, \"\"mundo\"\"!\nSegunda linha\"\r\n",
            "2,0.000,10.123,00:00:00.000,00:00:10.123,Simples e acentuação\r\n",
        );
        assert_eq!(body, expected);

        let empty = serialize_transcript(&[], ExportFormat::Csv).unwrap();
        assert_eq!(
            empty,
            format!("{UTF8_BOM}index,start_sec,end_sec,start_time,end_time,text\r\n")
        );
    }

    #[test]
    fn formats_docx_valid_ooxml_zip_with_xml_escaping() {
        let segments = vec![Segment {
            timing: None,
            start: 1.5,
            end: 4.25,
            text: "A & B <tag> \"aspas\" 'simples'\nnova\u{0007}linha".to_string(),
            words: vec![],
        }];
        let meta = ExportMetadata {
            title: Some("Ata <2026> & Notas".to_string()),
            file_name: Some("ata.wav".to_string()),
            ..Default::default()
        };

        let bytes = serialize_transcript_bytes(&segments, ExportFormat::Docx, Some(&meta)).unwrap();
        assert!(bytes.starts_with(b"PK"));

        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        for required in [
            "[Content_Types].xml",
            "_rels/.rels",
            "word/_rels/document.xml.rels",
            "word/styles.xml",
            "word/document.xml",
        ] {
            assert!(
                archive.by_name(required).is_ok(),
                "missing DOCX entry: {required}"
            );
        }

        let mut doc_xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut doc_xml)
            .unwrap();

        assert!(doc_xml.contains("Ata &lt;2026&gt; &amp; Notas"));
        assert!(doc_xml.contains("File: "));
        assert!(doc_xml.contains("ata.wav"));
        assert!(doc_xml.contains("[00:00:01.500 --&gt; 00:00:04.250] "));
        assert!(doc_xml.contains(
            "A &amp; B &lt;tag&gt; &quot;aspas&quot; &apos;simples&apos;</w:t><w:br/><w:t xml:space=\"preserve\">novalinha"
        ));
        assert!(!doc_xml.contains('\u{0007}'));

        // Binary DOCX is rejected cleanly from the string-only API.
        assert!(matches!(
            serialize_transcript(&segments, ExportFormat::Docx),
            Err(StorageError::Validation(_))
        ));
    }

    #[test]
    fn parses_all_export_formats_and_converts_unknown_to_storage_error() {
        assert_eq!(ExportFormat::parse("SRT").unwrap(), ExportFormat::Srt);
        assert_eq!(ExportFormat::from_str("vtt").unwrap(), ExportFormat::Vtt);
        assert_eq!(ExportFormat::parse("md").unwrap(), ExportFormat::Md);
        assert_eq!(ExportFormat::parse("markdown").unwrap(), ExportFormat::Md);
        assert_eq!(ExportFormat::parse("docx").unwrap(), ExportFormat::Docx);
        assert_eq!(ExportFormat::parse("CSV").unwrap(), ExportFormat::Csv);

        let err: StorageError = ExportFormat::parse("pdf").unwrap_err().into();
        assert!(matches!(err, StorageError::InvalidExportFormat(ref s) if s == "pdf"));
    }

    #[test]
    fn export_to_file_writes_all_formats_atomically() {
        let dir = tempfile::TempDir::new().unwrap();
        let meta = sample_metadata();
        let segments = sample_segments();

        for format in ExportFormat::ALL {
            let out = dir
                .path()
                .join(format!("transcript.{}", format.extension()));
            export_to_file_with_metadata(&segments, format, Some(&meta), &out).unwrap();
            let bytes = std::fs::read(&out).unwrap();
            assert!(!bytes.is_empty(), "empty output for {format}");
            if format == ExportFormat::Docx {
                assert!(bytes.starts_with(b"PK"));
                let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
                assert!(archive.by_name("word/document.xml").is_ok());
            } else {
                let text = String::from_utf8(bytes).unwrap();
                assert!(text.contains("Olá mundo"), "missing text for {format}");
            }
        }
    }
}
