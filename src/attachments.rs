//! Local attachment preparation, validation, storage and provider payload helpers.

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use image::ImageEncoder as _;
use serde::{Deserialize, Serialize};

use crate::models::{new_id, now_ms};
use crate::providers::AttachmentInput;

pub const ATTACHMENTS_DIR: &str = "attachments";
pub const MAX_ATTACHMENT_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_TEXT_ATTACHMENT_BYTES: usize = 200 * 1024;
pub const MAX_PENDING_ATTACHMENTS: usize = 5;

pub const TEXT_EXTENSIONS: &[&str] = &[
    "txt", "md", "markdown", "csv", "tsv", "json", "log", "toml", "yaml", "yml", "xml", "rs", "py",
    "js", "ts", "tsx", "jsx", "html", "css", "sql", "sh", "c", "h", "cpp", "hpp", "go", "java",
    "rb",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attachment {
    pub id: String,
    pub conversation_id: String,
    pub message_id: Option<String>,
    /// One of `image`, `pdf`, `text`, `generated_image`.
    pub kind: String,
    pub filename: String,
    pub path: String,
    pub mime: String,
    pub size_bytes: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub created_at: i64,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        self.kind == "image" || self.kind == "generated_image"
    }

    pub fn is_generated_image(&self) -> bool {
        self.kind == "generated_image"
    }
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_').trim_matches('.');
    if trimmed.is_empty() {
        "attachment".to_string()
    } else {
        trimmed.chars().take(80).collect()
    }
}

fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn attachment_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(ATTACHMENTS_DIR)
}

fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let metadata = fs::metadata(path).map_err(|err| format!("Could not read attachment: {err}"))?;
    if !metadata.is_file() {
        return Err("Only regular files can be attached".into());
    }
    if metadata.len() > max {
        return Err(format!(
            "Attachment is too large ({}; max {})",
            format_size(metadata.len() as i64),
            format_size(max as i64)
        ));
    }
    fs::read(path).map_err(|err| format!("Could not read attachment: {err}"))
}

fn write_attachment_file(
    data_dir: &Path,
    original_name: &str,
    bytes: &[u8],
) -> Result<(String, PathBuf), String> {
    let dir = attachment_dir(data_dir);
    fs::create_dir_all(&dir)
        .map_err(|err| format!("Could not create attachments folder: {err}"))?;
    let safe = sanitize_filename(original_name);
    let stored = format!("{}-{}", new_id(), safe);
    let path = dir.join(&stored);
    fs::write(&path, bytes).map_err(|err| format!("Could not save attachment: {err}"))?;
    Ok((safe, path))
}

/// Validate and copy a local file into the data directory, returning its metadata.
pub fn prepare_attachment(data_dir: &Path, source: &Path) -> Result<Attachment, String> {
    let extension = extension_of(source);
    let original_name = source
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("attachment")
        .to_string();
    let guessed_mime = mime_guess::from_path(source)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string();

    let kind = if matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif") {
        "image"
    } else if extension == "pdf" {
        "pdf"
    } else if TEXT_EXTENSIONS.contains(&extension.as_str()) || guessed_mime.starts_with("text/") {
        "text"
    } else {
        return Err(format!(
            "Unsupported attachment type ({}). Supported: PNG/JPEG/WebP/GIF images, PDF, and plain text/code files.",
            if extension.is_empty() {
                "unknown".to_string()
            } else {
                format!(".{extension}")
            }
        ));
    };

    let bytes = read_limited(source, MAX_ATTACHMENT_BYTES)?;
    let mut width = None;
    let mut height = None;
    let mime = match kind {
        "image" => {
            let image = image::load_from_memory(&bytes)
                .map_err(|err| format!("Image could not be decoded: {err}"))?;
            width = Some(image.width() as i64);
            height = Some(image.height() as i64);
            match extension.as_str() {
                "png" => "image/png",
                "jpg" | "jpeg" => "image/jpeg",
                "webp" => "image/webp",
                "gif" => "image/gif",
                _ => guessed_mime.as_str(),
            }
            .to_string()
        }
        "pdf" => "application/pdf".to_string(),
        _ => {
            if bytes.len() > MAX_TEXT_ATTACHMENT_BYTES {
                return Err(format!(
                    "Text attachment is too large (max {}).",
                    format_size(MAX_TEXT_ATTACHMENT_BYTES as i64)
                ));
            }
            if std::str::from_utf8(&bytes).is_err() {
                return Err("Text attachment is not valid UTF-8".into());
            }
            "text/plain".to_string()
        }
    };

    let (safe_name, path) = write_attachment_file(data_dir, &original_name, &bytes)?;
    Ok(Attachment {
        id: new_id(),
        conversation_id: String::new(),
        message_id: None,
        kind: kind.to_string(),
        filename: safe_name,
        path: path.display().to_string(),
        mime,
        size_bytes: bytes.len() as i64,
        width,
        height,
        created_at: now_ms(),
    })
}

/// Write an image byte payload into the attachments directory as a generated image.
pub fn save_generated_image(
    data_dir: &Path,
    bytes: &[u8],
    revised_prompt: Option<&str>,
) -> Result<Attachment, String> {
    if bytes.len() as u64 > MAX_ATTACHMENT_BYTES {
        return Err("Generated image is too large to save".into());
    }
    let image = image::load_from_memory(bytes)
        .map_err(|err| format!("Generated image could not be decoded: {err}"))?;
    let width = image.width() as i64;
    let height = image.height() as i64;
    let name = format!("generated-{}.png", &new_id()[..8]);
    let (safe_name, path) = write_attachment_file(data_dir, &name, bytes)?;
    let _ = revised_prompt;
    Ok(Attachment {
        id: new_id(),
        conversation_id: String::new(),
        message_id: None,
        kind: "generated_image".to_string(),
        filename: safe_name,
        path: path.display().to_string(),
        mime: "image/png".to_string(),
        size_bytes: bytes.len() as i64,
        width: Some(width),
        height: Some(height),
        created_at: now_ms(),
    })
}

/// Convert clipboard RGBA pixels to PNG bytes ready for storage/vision input.
pub fn encode_rgba_png(width: usize, height: usize, rgba: &[u8]) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 || rgba.len() != width.saturating_mul(height).saturating_mul(4) {
        return Err("Clipboard image has invalid dimensions".into());
    }
    let mut bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut bytes);
    encoder
        .write_image(
            rgba,
            width as u32,
            height as u32,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|err| format!("Could not encode clipboard image: {err}"))?;
    Ok(bytes)
}

pub fn save_clipboard_image(
    data_dir: &Path,
    width: usize,
    height: usize,
    rgba: &[u8],
) -> Result<Attachment, String> {
    let bytes = encode_rgba_png(width, height, rgba)?;
    let name = format!("pasted-{}.png", &new_id()[..8]);
    let (safe_name, path) = write_attachment_file(data_dir, &name, &bytes)?;
    Ok(Attachment {
        id: new_id(),
        conversation_id: String::new(),
        message_id: None,
        kind: "image".to_string(),
        filename: safe_name,
        path: path.display().to_string(),
        mime: "image/png".to_string(),
        size_bytes: bytes.len() as i64,
        width: Some(width as i64),
        height: Some(height as i64),
        created_at: now_ms(),
    })
}

pub fn remove_attachment_file(attachment: &Attachment) {
    match fs::remove_file(&attachment.path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => eprintln!("hearth: could not remove attachment file: {err}"),
    }
}

/// Build provider payloads for the given stored attachments.
pub fn provider_inputs(attachments: &[Attachment]) -> Vec<AttachmentInput> {
    let mut inputs = Vec::new();
    for attachment in attachments {
        match attachment.kind.as_str() {
            "image" | "generated_image" | "pdf" => match fs::read(&attachment.path) {
                Ok(bytes) => inputs.push(AttachmentInput {
                    kind: if attachment.kind == "pdf" {
                        "pdf".to_string()
                    } else {
                        "image".to_string()
                    },
                    filename: attachment.filename.clone(),
                    mime: attachment.mime.clone(),
                    data_base64: Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
                    text: None,
                }),
                Err(err) => {
                    eprintln!(
                        "hearth: could not read attachment {}: {err}",
                        attachment.filename
                    );
                }
            },
            "text" => match fs::read_to_string(&attachment.path) {
                Ok(text) => {
                    let truncated = text.chars().take(MAX_TEXT_ATTACHMENT_BYTES).collect();
                    inputs.push(AttachmentInput {
                        kind: "text".to_string(),
                        filename: attachment.filename.clone(),
                        mime: "text/plain".to_string(),
                        data_base64: None,
                        text: Some(truncated),
                    });
                }
                Err(err) => {
                    eprintln!(
                        "hearth: could not read text attachment {}: {err}",
                        attachment.filename
                    );
                }
            },
            _ => {}
        }
    }
    inputs
}

pub fn format_size(bytes: i64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Decode an RGBA image at a bounded size for rendering in the transcript.
pub fn load_rgba_image(path: &Path, max_dimension: u32) -> Result<(usize, usize, Vec<u8>), String> {
    let bytes = fs::read(path).map_err(|err| format!("Could not read image: {err}"))?;
    let image =
        image::load_from_memory(&bytes).map_err(|err| format!("Could not decode image: {err}"))?;
    let image = if image.width() > max_dimension || image.height() > max_dimension {
        image.thumbnail(max_dimension, max_dimension)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok((width as usize, height as usize, rgba.into_raw()))
}

/// PNG bytes for a tiny valid image, useful for tests and clipboard fixtures.
pub fn decode_base64_png(encoded: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .map_err(|err| format!("Invalid base64 image data: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny_png() -> Vec<u8> {
        encode_rgba_png(
            2,
            2,
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
            ],
        )
        .unwrap()
    }

    #[test]
    fn prepares_image_pdf_and_text_attachments() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir_all(&source).unwrap();
        let image_path = source.join("pixel.png");
        fs::write(&image_path, tiny_png()).unwrap();
        let image = prepare_attachment(temp.path(), &image_path).unwrap();
        assert_eq!(image.kind, "image");
        assert_eq!(image.mime, "image/png");
        assert_eq!(image.width, Some(2));
        assert_eq!(image.height, Some(2));
        assert!(Path::new(&image.path).exists());
        assert!(image.filename.ends_with("pixel.png"));

        let pdf_path = source.join("doc.pdf");
        fs::write(&pdf_path, b"%PDF-1.4 test").unwrap();
        let pdf = prepare_attachment(temp.path(), &pdf_path).unwrap();
        assert_eq!(pdf.kind, "pdf");
        assert_eq!(pdf.mime, "application/pdf");

        let text_path = source.join("notes.md");
        fs::write(&text_path, "# Notes\nhello").unwrap();
        let text = prepare_attachment(temp.path(), &text_path).unwrap();
        assert_eq!(text.kind, "text");
        assert_eq!(text.mime, "text/plain");

        let inputs = provider_inputs(&[image.clone(), pdf, text]);
        assert_eq!(inputs.len(), 3);
        assert_eq!(inputs[0].kind, "image");
        assert!(inputs[0].data_base64.is_some());
        assert_eq!(inputs[1].kind, "pdf");
        assert!(inputs[1].data_base64.is_some());
        assert_eq!(inputs[2].kind, "text");
        assert_eq!(inputs[2].text.as_deref(), Some("# Notes\nhello"));

        remove_attachment_file(&image);
        assert!(!Path::new(&image.path).exists());
    }

    #[test]
    fn rejects_unsupported_corrupt_and_oversized_files() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source");
        fs::create_dir_all(&source).unwrap();
        let exe = source.join("program.exe");
        fs::write(&exe, b"MZ").unwrap();
        assert!(
            prepare_attachment(temp.path(), &exe)
                .unwrap_err()
                .contains("Unsupported")
        );

        let corrupt = source.join("broken.png");
        fs::write(&corrupt, b"not an image").unwrap();
        assert!(
            prepare_attachment(temp.path(), &corrupt)
                .unwrap_err()
                .contains("decoded")
        );

        let big = source.join("big.txt");
        fs::write(&big, vec![b'a'; MAX_TEXT_ATTACHMENT_BYTES + 1]).unwrap();
        assert!(
            prepare_attachment(temp.path(), &big)
                .unwrap_err()
                .contains("too large")
        );
    }

    #[test]
    fn clipboard_png_roundtrip_and_generated_images() {
        let temp = tempfile::tempdir().unwrap();
        let png = tiny_png();
        let attachment = save_clipboard_image(temp.path(), 2, 2, &[0; 16]).unwrap();
        assert_eq!(attachment.kind, "image");
        assert_eq!(attachment.width, Some(2));
        let decoded = load_rgba_image(Path::new(&attachment.path), 64).unwrap();
        assert_eq!((decoded.0, decoded.1), (2, 2));
        assert_eq!(png, tiny_png());
        assert!(encode_rgba_png(0, 1, &[]).is_err());

        let generated = save_generated_image(temp.path(), &png, Some("a prompt")).unwrap();
        assert!(generated.is_generated_image());
        assert_eq!(generated.width, Some(2));
        assert!(load_rgba_image(Path::new(&generated.path), 64).is_ok());
    }
}
