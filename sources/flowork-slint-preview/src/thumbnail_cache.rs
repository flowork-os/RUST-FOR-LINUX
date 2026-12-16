use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use std::{os::unix::fs::OpenOptionsExt, os::unix::fs::PermissionsExt};

use image::{ImageFormat, ImageReader};

const THUMBNAIL_EDGE: u32 = 256;
const MAX_SOURCE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 16_384;
const MAX_DECODE_BYTES: u64 = 64 * 1024 * 1024;

pub fn thumbnail_cache_root() -> io::Result<PathBuf> {
    let root = if let Some(cache_home) = std::env::var_os("XDG_CACHE_HOME") {
        let cache_home = PathBuf::from(cache_home);
        if !cache_home.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "XDG_CACHE_HOME must be an absolute path",
            ));
        }
        cache_home
    } else {
        let home = std::env::var_os("HOME")
            .ok_or_else(|| io::Error::other("HOME is not set for thumbnail cache"))?;
        PathBuf::from(home).join(".cache")
    };
    Ok(root.join("thumbnails").join("flowork"))
}

pub fn create_thumbnail(source: &Path) -> io::Result<PathBuf> {
    create_thumbnail_in(source, &thumbnail_cache_root()?)
}

fn create_thumbnail_in(source: &Path, cache_root: &Path) -> io::Result<PathBuf> {
    let source = fs::canonicalize(source)?;
    let metadata = fs::metadata(&source)?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "thumbnail source is not a regular file",
        ));
    }
    if metadata.len() > MAX_SOURCE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "thumbnail source exceeds the 32 MiB size limit",
        ));
    }

    let modified = metadata
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let cache_path = cache_root.join(format!(
        "{:016x}-{:016x}-{:016x}.png",
        stable_path_hash(&source),
        metadata.len(),
        modified.as_nanos()
    ));
    if cache_path.is_file() {
        return Ok(cache_path);
    }

    let mut reader = ImageReader::open(&source).and_then(|reader| {
        reader
            .with_guessed_format()
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    })?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        .thumbnail(THUMBNAIL_EDGE, THUMBNAIL_EDGE);

    fs::create_dir_all(cache_root)?;
    fs::set_permissions(cache_root, fs::Permissions::from_mode(0o700))?;
    let nonce = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?
        .as_nanos();
    let temporary_path = cache_path.with_extension(format!("{}-{nonce}.tmp", std::process::id()));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary_path)?;
    let write_result = write_png(image, file);
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary_path);
        return Err(error);
    }
    match fs::rename(&temporary_path, &cache_path) {
        Ok(()) => Ok(cache_path),
        Err(_error) if cache_path.is_file() => {
            fs::remove_file(&temporary_path)?;
            Ok(cache_path)
        }
        Err(error) => {
            let _ = fs::remove_file(&temporary_path);
            Err(error)
        }
    }
}

fn write_png(image: image::DynamicImage, file: File) -> io::Result<()> {
    let mut writer = BufWriter::new(file);
    image
        .write_to(&mut writer, ImageFormat::Png)
        .map_err(|error| io::Error::other(format!("could not encode thumbnail: {error}")))?;
    writer.flush()?;
    writer.get_ref().sync_all()
}

fn stable_path_hash(path: &Path) -> u64 {
    path.as_os_str()
        .as_encoded_bytes()
        .iter()
        .fold(0xcbf29ce484222325, |hash, byte| {
            (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GenericImageView, Rgb, RgbImage};
    use std::time::{SystemTime, UNIX_EPOCH};

    struct Fixture {
        root: PathBuf,
        source: PathBuf,
        cache: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let unique = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock should be after Unix epoch")
                .as_nanos();
            let root = std::env::temp_dir()
                .join(format!("flowork-thumbnail-{}-{unique}", std::process::id()));
            fs::create_dir_all(&root).expect("create thumbnail fixture");
            let source = root.join("source.png");
            RgbImage::from_pixel(512, 256, Rgb([12, 34, 56]))
                .save(&source)
                .expect("write fixture image");
            let cache = root.join("cache");
            Self {
                root,
                source,
                cache,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).expect("remove thumbnail fixture");
        }
    }

    #[test]
    fn generates_bounded_png_thumbnail_and_reuses_cache() {
        let fixture = Fixture::new();
        let thumbnail = create_thumbnail_in(&fixture.source, &fixture.cache)
            .expect("thumbnail should be generated");
        let decoded = image::open(&thumbnail).expect("cached thumbnail should decode");

        assert!(thumbnail.starts_with(&fixture.cache));
        assert_eq!(decoded.dimensions(), (256, 128));
        assert_eq!(
            fs::metadata(&fixture.cache).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&thumbnail).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            create_thumbnail_in(&fixture.source, &fixture.cache).unwrap(),
            thumbnail
        );
        assert_eq!(
            fs::read_dir(&fixture.cache).unwrap().count(),
            1,
            "cache hit must not create a second file"
        );
    }

    #[test]
    fn rejects_non_images_without_creating_cache_data() {
        let fixture = Fixture::new();
        fs::write(&fixture.source, b"not an image").expect("replace fixture with invalid data");

        assert_eq!(
            create_thumbnail_in(&fixture.source, &fixture.cache)
                .expect_err("invalid image must be rejected")
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert!(!fixture.cache.exists());
    }

    #[test]
    fn rejects_oversized_sources_before_decoding() {
        let fixture = Fixture::new();
        let file = OpenOptions::new()
            .write(true)
            .open(&fixture.source)
            .expect("open fixture");
        file.set_len(MAX_SOURCE_BYTES + 1)
            .expect("extend fixture beyond limit");

        assert_eq!(
            create_thumbnail_in(&fixture.source, &fixture.cache)
                .expect_err("oversized image must be rejected")
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
}
