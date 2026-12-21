//! Hearth — an offline, Rust-only native chat client with a deterministic local responder.
//!
//! Clean-room implementation: no third-party source, assets, copy, or network access.

use std::path::PathBuf;

pub mod app;
pub mod attachments;
pub mod audio;
pub mod commands;
pub mod config;
pub mod demo;
pub mod desktop;
pub mod export;
pub mod jobs;
pub mod markdown;
pub mod models;
pub mod providers;
pub mod retrieval;
pub mod search;
pub mod store;
pub mod theme;
pub mod voice;
pub mod widgets;

/// Resolve the Hearth data directory.
///
/// Priority: explicit CLI override, then `HEARTH_DATA_DIR`, then the platform data dir
/// (`~/.local/share/hearth` on Linux).
pub fn resolve_data_dir(cli_override: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = cli_override {
        return dir;
    }
    if let Some(dir) = std::env::var_os("HEARTH_DATA_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(dir);
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("hearth")
}

/// Render the original Hearth mark from the bundled SVG into RGBA icon bytes for the window.
pub fn load_icon() -> Option<egui::IconData> {
    let svg = include_str!("../assets/hearth.svg");
    let tree = resvg::usvg::Tree::from_str(
        svg,
        &resvg::usvg::Options::default(),
        &resvg::usvg::Resolvers::default(),
    )
    .ok()?;
    let size = 128u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::identity(),
        &mut pixmap.as_mut(),
    );
    let rgba = pixmap.take();
    Some(egui::IconData {
        rgba,
        width: size,
        height: size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_override_wins() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(resolve_data_dir(Some(dir.path().to_path_buf())), dir.path());
    }

    #[test]
    fn icon_renders_at_expected_size() {
        let icon = load_icon().expect("icon should render");
        assert_eq!(icon.width, 128);
        assert_eq!(icon.height, 128);
        assert_eq!(icon.rgba.len(), 128 * 128 * 4);
        assert!(icon.rgba.iter().any(|&b| b != 0));
    }
}
