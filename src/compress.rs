use std::fs::{self, File, Metadata};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use image::codecs::{gif::GifDecoder, jpeg::JpegEncoder, png, webp::WebPDecoder};
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};
use img_parts::{ImageEXIF, ImageICC};

use crate::{imageview, ops};

pub const NORMAL: u8 = 82;

#[derive(Clone, Copy)]
pub struct Options {
    pub quality: u8,
    pub webp: bool,
}

struct Item {
    path: PathBuf,
    original: Metadata,
    converted: bool,
    offset: u64,
    len: u64,
}

#[derive(Debug)]
pub struct PreviewRow {
    pub name: String,
    pub result: Result<Measurement, String>,
}

#[derive(Debug)]
pub struct Measurement {
    pub before: u64,
    pub after: u64,
    pub converted: bool,
}

// One private scratch file per dialog. OK publishes exactly the bytes measured in the preview.
pub struct Preview {
    scratch: File,
    items: Vec<Item>,
    pub details: Vec<PreviewRow>,
    pub before: u64,
    pub after: u64,
}

pub fn supported(path: &Path) -> bool {
    matches!(ImageFormat::from_path(path), Ok(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
        | ImageFormat::Bmp | ImageFormat::Gif | ImageFormat::Tiff))
}

fn still_image(file: &mut BufReader<File>, format: ImageFormat) -> Result<(), Box<dyn std::error::Error>> {
    let multiple = match format {
        ImageFormat::Png => png::PngDecoder::with_limits(&mut *file, imageview::limits())?.is_apng()?,
        ImageFormat::WebP => WebPDecoder::new(&mut *file)?.has_animation(),
        ImageFormat::Tiff => tiff::decoder::Decoder::new(&mut *file)?.more_images(),
        ImageFormat::Gif => {
            let mut gif = GifDecoder::new(&mut *file)?;
            gif.set_limits(imageview::limits())?;
            let mut frames = gif.into_frames();
            frames.next().ok_or("Empty GIF")??;
            frames.next().transpose()?.is_some()
        }
        _ => return Ok(()),
    };
    if multiple {
        return Err("Animated or multi-page image. Only still images are supported.".into());
    }
    file.rewind()?;
    Ok(())
}

fn encode(path: &Path, options: Options) -> Result<(Metadata, bool, Vec<u8>), Box<dyn std::error::Error>> {
    if !supported(path) {
        return Err("Unsupported file type.".into());
    }
    let file = File::options().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)?;
    let original = file.metadata()?;
    if !original.is_file() || original.len() > imageview::MAX_BYTES {
        return Err("Choose a regular image file up to 48 MiB.".into());
    }
    let reader = ImageReader::new(BufReader::new(file)).with_guessed_format()?;
    let format = reader.format().ok_or("Unrecognized image data")?;
    if format != ImageFormat::from_path(path)? {
        return Err("The image data doesn’t match a supported file extension.".into());
    }
    let convert = format != ImageFormat::WebP && (options.webp || !matches!(format, ImageFormat::Jpeg | ImageFormat::Png));
    let mut input = reader.into_inner();
    still_image(&mut input, format)?;
    let mut reader = ImageReader::with_format(input, format);
    reader.limits(imageview::limits());
    let mut decoder = reader.into_decoder()?;
    let (width, height) = decoder.dimensions();
    let mut limits = imageview::limits();
    limits.reserve(decoder.total_bytes())?;
    if convert || format == ImageFormat::WebP {
        if width > 16_383 || height > 16_383 {
            return Err("WebP supports at most 16,383 pixels per side.".into());
        }
        if decoder.color_type() != image::ColorType::Rgba8 {
            limits.reserve_buffer(width, height, image::ColorType::Rgba8)?;
        }
    }
    decoder.set_limits(limits)?;
    let exif = decoder.exif_metadata()?;
    let icc = decoder.icc_profile()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    if exif.is_none() {
        image.apply_orientation(orientation);
    }
    let mut bytes = Vec::new();
    if convert || format == ImageFormat::WebP {
        let rgba = image.into_rgba8();
        let encoded = webp::Encoder::from_rgba(&rgba, rgba.width(), rgba.height())
            .encode_simple(false, options.quality.into()).map_err(|err| format!("WebP encoding failed: {err:?}"))?;
        if exif.is_some() || icc.is_some() {
            let mut webp = img_parts::webp::WebP::from_bytes(encoded.to_vec().into())?;
            webp.set_icc_profile(icc.map(Into::into));
            webp.set_exif(exif.map(Into::into));
            webp.encoder().write_to(&mut bytes)?;
        } else {
            bytes.extend_from_slice(&encoded);
        }
    } else if format == ImageFormat::Jpeg {
        let encoder = JpegEncoder::new_with_quality(&mut bytes, options.quality);
        write_image(&image, encoder, icc, exif)?;
    } else {
        let level = 9 - options.quality / 30;
        let encoder = png::PngEncoder::new_with_quality(&mut bytes, png::CompressionType::Level(level), png::FilterType::Adaptive);
        write_image(&image, encoder, icc, exif)?;
    }
    Ok((original, convert, bytes))
}

fn write_image(image: &DynamicImage, mut encoder: impl ImageEncoder, icc: Option<Vec<u8>>, exif: Option<Vec<u8>>) -> image::ImageResult<()> {
    if let Some(profile) = icc {
        encoder.set_icc_profile(profile).map_err(image::ImageError::Unsupported)?;
    }
    if let Some(data) = exif {
        encoder.set_exif_metadata(data).map_err(image::ImageError::Unsupported)?;
    }
    image.write_with_encoder(encoder)
}

impl Preview {
    pub fn build(paths: &[PathBuf], options: Options, cancelled: impl Fn() -> bool) -> io::Result<Self> {
        if !(1..=100).contains(&options.quality) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Choose a quality between 1 and 100."));
        }
        let mut preview = Self { scratch: tempfile::tempfile()?, items: Vec::new(), details: Vec::new(), before: 0, after: 0 };
        for path in paths {
            if cancelled() {
                break;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let (original, converted, bytes) = match encode(path, options) {
                Ok(result) => result,
                Err(err) => {
                    preview.details.push(PreviewRow { name, result: Err(err.to_string()) });
                    continue;
                }
            };
            let len = bytes.len() as u64;
            if cancelled() {
                break;
            }
            let result = Ok(Measurement { before: original.len(), after: len, converted });
            preview.details.push(PreviewRow { name, result });
            if len >= original.len() {
                continue;
            }
            preview.scratch.write_all(&bytes)?;
            preview.before += original.len();
            preview.items.push(Item { path: path.clone(), original, converted, offset: preview.after, len });
            preview.after += len;
        }
        Ok(preview)
    }

    pub fn count(&self) -> usize {
        self.items.len()
    }

    pub fn replacements(&self) -> usize {
        self.items.iter().filter(|item| !item.converted).count()
    }

    pub fn save(mut self, replace: bool, cancelled: impl Fn() -> bool) -> (usize, Vec<String>) {
        let mut saved = 0;
        let mut details = Vec::new();
        for item in self.items {
            if cancelled() {
                break;
            }
            match item.publish(&mut self.scratch, replace && !item.converted, &cancelled) {
                Ok(path) => {
                    saved += 1;
                    details.push(format!("Saved {}", path.display()));
                }
                Err(err) => details.push(format!("Couldn’t save {}: {err}", item.path.display())),
            }
        }
        (saved, details)
    }
}

impl Item {
    fn publish(&self, scratch: &mut File, replace: bool, cancelled: &impl Fn() -> bool) -> io::Result<PathBuf> {
        let mut dest = self.path.clone();
        let target = if replace {
            if self.original.nlink() > 1 || self.original.uid() != unsafe { libc::geteuid() } {
                return Err(io::Error::other("Multiple hard links or a different owner. Create a copy instead."));
            }
            ops::Target::new(&dest)?
        } else {
            let mut name = self.path.file_stem().unwrap_or_default().to_owned();
            name.push("-compressed.");
            name.push(if self.converted { std::ffi::OsStr::new("webp") } else { self.path.extension().unwrap_or_default() });
            dest.set_file_name(name);
            ops::Target::new_copy(&dest)?
        };
        ops::require_unchanged(&self.path, &self.original)?;
        scratch.seek(SeekFrom::Start(self.offset))?;
        let mut temp = ops::temporary_file(&dest, 0o600)?;
        if io::copy(&mut scratch.take(self.len), &mut temp)? != self.len {
            return Err(io::Error::other("Incomplete preview. Try again."));
        }
        temp.as_file().set_permissions(fs::Permissions::from_mode(self.original.mode() & 0o777))?;
        temp.as_file().sync_all()?;
        let metadata = temp.as_file().metadata()?;
        let mut partial = temp.into_temp_path();
        if let Err(err) = ops::require_unchanged(&partial, &metadata) {
            partial.disable_cleanup(true);
            return Err(err);
        }
        if cancelled() {
            return Err(io::Error::other("Cancelled"));
        }
        ops::require_unchanged(&self.path, &self.original)?;
        target.commit(&partial)?;
        Ok(dest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};

    const DEFAULT: Options = Options { quality: NORMAL, webp: false };

    fn pixels() -> RgbaImage {
        RgbaImage::from_fn(160, 120, |x, y| Rgba([x as u8, y as u8, (x * y) as u8, if x < 5 { 0 } else { 255 }]))
    }

    #[test]
    fn preview_matches_saved_copies_and_conversions_never_replace() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["a.bmp", "b.tiff", "c.gif"].map(|name| dir.path().join(name));
        for path in &paths {
            pixels().save(path).unwrap();
        }
        let originals = paths.each_ref().map(|path| fs::read(path).unwrap());
        let preview = Preview::build(&paths, DEFAULT, || false).unwrap();
        assert_eq!(preview.count(), 3, "{:?}", preview.details);
        assert_eq!(preview.replacements(), 0);
        let total = preview.after;
        assert!(total < preview.before);
        let (saved, details) = preview.save(true, || false);
        assert_eq!(saved, 3, "{details:?}");
        let mut actual = 0;
        for (i, name) in ["a", "b", "c"].iter().enumerate() {
            assert_eq!(fs::read(&paths[i]).unwrap(), originals[i]);
            let copy = dir.path().join(format!("{name}-compressed.webp"));
            assert_eq!(image::image_dimensions(&copy).unwrap(), (160, 120));
            actual += fs::metadata(&copy).unwrap().len();
        }
        assert_eq!(total, actual);
    }

    #[test]
    fn jpeg_quality_and_metadata_survive_preview_and_replace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("photo.JPG");
        let exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let encoder = JpegEncoder::new_with_quality(File::create(&path).unwrap(), 100);
        let image = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(pixels()).into_rgb8());
        write_image(&image, encoder, Some(vec![7; 128]), Some(exif.to_vec())).unwrap();
        let paths = std::slice::from_ref(&path);
        let preview = Preview::build(paths, DEFAULT, || false).unwrap();
        assert_eq!(preview.count(), 1, "{:?}", preview.details);
        let smaller = Preview::build(paths, Options { quality: 20, webp: false }, || false).unwrap();
        assert!(smaller.after > 0 && smaller.after < preview.after);
        let webp = Preview::build(paths, Options { webp: true, ..DEFAULT }, || false).unwrap();
        assert_eq!(webp.save(true, || false).0, 1);
        let len = preview.after;
        assert_eq!(preview.save(true, || false).0, 1);
        assert_eq!(fs::metadata(&path).unwrap().len(), len);
        for file in [path, dir.path().join("photo-compressed.webp")] {
            let mut decoder = ImageReader::open(file).unwrap().into_decoder().unwrap();
            assert_eq!(decoder.exif_metadata().unwrap().unwrap(), exif);
            assert_eq!(decoder.icc_profile().unwrap().unwrap(), vec![7; 128]);
        }
    }

    #[test]
    fn png_is_lossless_and_stale_or_cancelled_previews_cannot_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.png");
        let image = pixels();
        let encoder = png::PngEncoder::new_with_quality(File::create(&path).unwrap(), png::CompressionType::Uncompressed, png::FilterType::NoFilter);
        DynamicImage::ImageRgba8(image.clone()).write_with_encoder(encoder).unwrap();
        let preview = || Preview::build(std::slice::from_ref(&path), DEFAULT, || false).unwrap();
        let original = fs::read(&path).unwrap();
        assert_eq!(preview().save(true, || true).0, 0);
        assert_eq!(preview().save(false, || false).0, 1);
        let dest = dir.path().join("test-compressed.png");
        assert_eq!(image::open(&dest).unwrap().into_rgba8(), image);
        fs::write(&dest, "existing").unwrap();
        assert_eq!(preview().save(false, || false).0, 0);
        assert_eq!(fs::read(&dest).unwrap(), b"existing");
        assert_eq!(fs::read(&path).unwrap(), original);
        let stale = preview();
        fs::write(&path, "changed after preview").unwrap();
        assert_eq!(stale.save(true, || false).0, 0);
        assert_eq!(fs::read(&path).unwrap(), b"changed after preview");
    }

    #[test]
    fn skips_animated_damaged_and_non_shrinking_images() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["anim.gif", "bad.jpg", "tiny.png"].map(|name| dir.path().join(name));
        let mut gif = GifEncoder::new(File::create(&paths[0]).unwrap());
        gif.encode_frame(Frame::new(pixels())).unwrap();
        gif.encode_frame(Frame::new(pixels())).unwrap();
        drop(gif);
        fs::write(&paths[1], b"bad").unwrap();
        RgbaImage::new(1, 1).save(&paths[2]).unwrap();
        let (_, _, compressed) = encode(&paths[2], DEFAULT).unwrap();
        fs::write(&paths[2], compressed).unwrap();
        let preview = Preview::build(&paths, DEFAULT, || false).unwrap();
        assert_eq!(preview.count(), 0, "{:?}", preview.details);
        assert!(preview.details[0].result.as_ref().unwrap_err().contains("Animated"));
        assert!(preview.details[1].result.as_ref().unwrap_err().contains("Unrecognized"));
        let tiny = preview.details[2].result.as_ref().unwrap();
        assert!(tiny.after >= tiny.before);
    }

    #[test]
    fn webp_keeps_transparency_and_can_be_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("alpha.webp");
        let image = pixels();
        let bytes = webp::Encoder::from_rgba(&image, image.width(), image.height()).encode_lossless();
        fs::write(&path, &*bytes).unwrap();
        let preview = Preview::build(std::slice::from_ref(&path), DEFAULT, || false).unwrap();
        assert_eq!(preview.replacements(), 1, "{:?}", preview.details);
        assert_eq!(preview.save(true, || false).0, 1);
        let saved = image::open(&path).unwrap().into_rgba8();
        assert_eq!(saved.dimensions(), image.dimensions());
        assert!(saved.pixels().zip(image.pixels()).all(|(a, b)| a[3] == b[3]));
    }
}
