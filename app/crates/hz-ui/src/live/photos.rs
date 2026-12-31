//! Photos of the live app ([`crate::photo::PhotoSource`]): a server key goes through `CaptureService.GetPhoto`
//! (320 px for lists, 1280 for the viewer; the window-wide cache of [`crate::photo::Photos`] asks once per key and
//! edge); the inbox's cards of photos that are still on the phone use local keys: `asset:<library id>` (exported
//! by the platform at the edge asked for) and `file:<path>` (a picked or shared image waiting for the network).

use std::{
    path::PathBuf,
    sync::{Arc, OnceLock},
    time::Duration,
};

use anyhow::{Context as _, anyhow};
use futures::future::BoxFuture;
use gpui::ImageFormat;
use hz_core::{Core, pb};

use crate::photo::{PhotoBytes, PhotoSource};

/// The key of a library photo not uploaded yet.
pub fn asset_key(asset_id: &str) -> String {
    format!("asset:{asset_id}")
}

/// The key of an image file of the app's cache (picked, captured, shared) not uploaded yet.
pub fn file_key(path: &std::path::Path) -> String {
    format!("file:{}", path.display())
}

/// The format of encoded image bytes, by their magic (the API says `mime`, local files do not).
pub fn format_of(bytes: &[u8], mime: &str) -> ImageFormat {
    match mime {
        "image/png" => return ImageFormat::Png,
        "image/webp" => return ImageFormat::Webp,
        "image/jpeg" | "image/jpg" => return ImageFormat::Jpeg,
        _ => {}
    }
    match hz_core::photos::sniff_mime(bytes) {
        "image/png" => ImageFormat::Png,
        "image/webp" => ImageFormat::Webp,
        _ => ImageFormat::Jpeg,
    }
}

/// Photos of the server and of the phone. The core arrives after the window is built: until then a fetch waits
/// for it (a few seconds at most) instead of failing, so no tile is cached as broken during the splash.
pub struct LivePhotos {
    core: Arc<OnceLock<Core>>,
}

impl LivePhotos {
    pub fn new(core: Arc<OnceLock<Core>>) -> Self {
        Self { core }
    }
}

async fn core_of(cell: &OnceLock<Core>) -> anyhow::Result<Core> {
    for _ in 0..100 {
        if let Some(c) = cell.get() {
            return Ok(c.clone());
        }
        hz_core::rt::on_rt(tokio::time::sleep(Duration::from_millis(100))).await;
    }
    Err(anyhow!("the core is not ready"))
}

impl PhotoSource for LivePhotos {
    fn fetch(&self, key: &str, max_edge: u32) -> BoxFuture<'static, anyhow::Result<PhotoBytes>> {
        let cell = self.core.clone();
        let key = key.to_string();
        Box::pin(async move {
            // A card without a photo (a text draft): its tile draws the placeholder, nobody is asked.
            if key.is_empty() {
                return Err(anyhow!("no photo"));
            }
            if let Some(path) = key.strip_prefix("file:") {
                let path = PathBuf::from(path);
                let bytes = hz_core::rt::on_rt(async move { std::fs::read(&path) })
                    .await
                    .with_context(|| format!("read {key}"))?;
                return Ok(PhotoBytes {
                    format: format_of(&bytes, ""),
                    bytes,
                });
            }
            let core = core_of(&cell).await?;
            if let Some(id) = key.strip_prefix("asset:") {
                let photos = core.platform.photos.clone();
                let id = id.to_string();
                let bytes = hz_core::rt::on_rt(async move {
                    let e = photos
                        .export(id, max_edge.max(64), 0.8)
                        .await
                        .map_err(|e| anyhow!("export: {e}"))?;
                    let bytes = std::fs::read(&e.path);
                    let _ = std::fs::remove_file(&e.path);
                    bytes.map_err(|e| anyhow!("read export: {e}"))
                })
                .await?;
                return Ok(PhotoBytes {
                    format: format_of(&bytes, ""),
                    bytes,
                });
            }
            // A container's thumbnail asks for its part of the photo (`#crop=…`, ADR-0005); a server without
            // crops sends the whole photo.
            let (photo_key, crop) = hz_core::containers::Crop::split_key(&key);
            let req = pb::GetPhotoRequest {
                key: photo_key.to_string(),
                max_edge: max_edge as i32,
                crop: crop.map(|c| c.to_pb()),
            };
            let resp = match core
                .api
                .unary(req, |c, r| async move { c.capture().get_photo(r).await })
                .await
            {
                Ok(r) => r,
                Err(e) => {
                    // A closed account or a lost login moves the gate from here too.
                    core.session.handle_error(&e).await;
                    return Err(anyhow!("GetPhoto: {:?} {:?}", e.code, e.reason));
                }
            };
            let bytes = resp.data.to_vec();
            if bytes.is_empty() {
                return Err(anyhow!("GetPhoto {key}: empty"));
            }
            Ok(PhotoBytes {
                format: format_of(&bytes, &resp.mime),
                bytes,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_follow_the_mime_or_the_magic() {
        assert_eq!(format_of(b"\x89PNG\r\n", ""), ImageFormat::Png);
        assert_eq!(format_of(b"\xff\xd8\xff", ""), ImageFormat::Jpeg);
        assert_eq!(format_of(b"RIFF\0\0\0\0WEBPVP8 ", ""), ImageFormat::Webp);
        assert_eq!(format_of(b"", "image/png"), ImageFormat::Png);
        assert_eq!(asset_key("A-1"), "asset:A-1");
        assert_eq!(file_key(std::path::Path::new("/c/p.jpg")), "file:/c/p.jpg");
    }

    #[test]
    fn local_files_are_read_without_a_core() {
        let dir = std::env::temp_dir().join(format!("hz-live-photos-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.png");
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nrest").unwrap();
        let src = LivePhotos::new(Arc::new(OnceLock::new()));
        let got = futures::executor::block_on(src.fetch(&file_key(&path), 320)).unwrap();
        assert_eq!(got.format, ImageFormat::Png);
        assert!(got.bytes.starts_with(b"\x89PNG"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
