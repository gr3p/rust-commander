use std::collections::HashMap;
use std::fs::{self, File, Metadata};
use std::io::{self, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use image::codecs::{gif::GifDecoder, jpeg::JpegEncoder, png, webp::WebPDecoder};
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader};
use img_parts::{ImageEXIF, ImageICC};

use crate::{imageview, ops};

pub const NORMAL: u8 = 82;
/// Below this, JPEG and WebP start to show blocks and blur. The dialog warns there.
pub const LOW_QUALITY: u8 = 40;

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
    row: usize,
}

#[derive(Debug, Clone)]
pub struct PreviewRow {
    pub name: String,
    pub result: Result<Measurement, String>,
}

#[derive(Debug, Clone)]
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

/// What a save wrote. `before` and `after` cover only the images that were saved.
/// `results` holds one entry per image it tried: the row in `Preview::details` and the file written, or why not.
pub struct Saved {
    pub count: usize,
    pub before: u64,
    pub after: u64,
    pub results: Vec<(usize, Result<PathBuf, String>)>,
}

pub fn supported(path: &Path) -> bool {
    matches!(ImageFormat::from_path(path), Ok(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
        | ImageFormat::Bmp | ImageFormat::Gif | ImageFormat::Tiff))
}

struct Decoded {
    image: DynamicImage,
    exif: Option<Vec<u8>>,
    icc: Option<Vec<u8>>,
}

fn decode(mut file: BufReader<File>, format: ImageFormat, webp: bool) -> Result<Decoded, Box<dyn std::error::Error>> {
    const MULTIPLE: &str = "Animated or multi-page image. Only still images are supported.";
    let mut limits = imageview::limits();
    if webp {
        limits.max_image_width = Some(16_383);
        limits.max_image_height = Some(16_383);
    }
    let mut decoder: Box<dyn ImageDecoder> = match format {
        ImageFormat::Png => {
            let png = png::PngDecoder::with_limits(file, limits.clone())?;
            if png.is_apng()? { return Err(MULTIPLE.into()); }
            Box::new(png)
        }
        ImageFormat::WebP => {
            let webp = WebPDecoder::new(file)?;
            if webp.has_animation() { return Err(MULTIPLE.into()); }
            Box::new(webp)
        }
        ImageFormat::Tiff => {
            if tiff::decoder::Decoder::new(&mut file)?.more_images() { return Err(MULTIPLE.into()); }
            file.rewind()?;
            Box::new(image::codecs::tiff::TiffDecoder::new(file)?)
        }
        ImageFormat::Gif => {
            let mut gif = GifDecoder::new(file)?;
            limits.reserve(gif.total_bytes())?;
            gif.set_limits(limits)?;
            let icc = gif.icc_profile()?;
            let mut frames = gif.into_frames();
            let frame = frames.next().ok_or("Empty GIF")??;
            if frames.next().transpose()?.is_some() { return Err(MULTIPLE.into()); }
            return Ok(Decoded { image: DynamicImage::ImageRgba8(frame.into_buffer()), exif: None, icc });
        }
        ImageFormat::Jpeg => Box::new(image::codecs::jpeg::JpegDecoder::new(file)?),
        ImageFormat::Bmp => Box::new(image::codecs::bmp::BmpDecoder::new(file)?),
        _ => return Err("Unsupported file type.".into()),
    };
    let (width, height) = decoder.dimensions();
    limits.reserve(decoder.total_bytes())?;
    if webp && !matches!(decoder.color_type(), image::ColorType::Rgb8 | image::ColorType::Rgba8) {
        limits.reserve_buffer(width, height, image::ColorType::Rgba8)?;
    }
    decoder.set_limits(limits)?;
    let exif = decoder.exif_metadata()?;
    let icc = decoder.icc_profile()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    if exif.is_none() {
        image.apply_orientation(orientation);
    }
    Ok(Decoded { image, exif, icc })
}

fn encode(path: &Path, options: Options, cancelled: &impl Fn() -> bool) -> Result<(Metadata, bool, Vec<u8>), Box<dyn std::error::Error>> {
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
    let webp = options.webp || !matches!(format, ImageFormat::Jpeg | ImageFormat::Png);
    let Decoded { image, exif, icc } = decode(reader.into_inner(), format, webp)?;
    if cancelled() {
        return Err(io::Error::from(io::ErrorKind::Interrupted).into());
    }
    let size = (image.width(), image.height());
    let mut bytes = Vec::new();
    if webp {
        let quality = options.quality.into();
        let encoded = match image {
            DynamicImage::ImageRgb8(rgb) => webp::Encoder::from_rgb(&rgb, rgb.width(), rgb.height()).encode_simple(false, quality),
            other => {
                let rgba = other.into_rgba8();
                webp::Encoder::from_rgba(&rgba, rgba.width(), rgba.height()).encode_simple(false, quality)
            }
        };
        let encoded = encoded.map_err(|err| format!("WebP encoding failed: {err:?}"))?;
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
    if !opens_as(&bytes, if webp { ImageFormat::WebP } else { format }, size) {
        return Err("The compressed image did not open correctly, so it is not used.".into());
    }
    Ok((original, webp && format != ImageFormat::WebP, bytes))
}

// An original is only ever replaced by bytes that open again as a picture of the same size.
// JPEG decoders fill a cut-off file with gray, so a JPEG must also end with its end marker.
fn opens_as(bytes: &[u8], format: ImageFormat, size: (u32, u32)) -> bool {
    (format != ImageFormat::Jpeg || bytes.ends_with(&[0xFF, 0xD9]))
        && image::load_from_memory_with_format(bytes, format).is_ok_and(|image| (image.width(), image.height()) == size)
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
                return Err(io::ErrorKind::Interrupted.into());
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let result = encode(path, options, &cancelled);
            if cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let (original, converted, bytes) = match result {
                Ok(result) => result,
                Err(err) => {
                    preview.details.push(PreviewRow { name, result: Err(err.to_string()) });
                    continue;
                }
            };
            let len = bytes.len() as u64;
            let result = Ok(Measurement { before: original.len(), after: len, converted });
            preview.details.push(PreviewRow { name, result });
            if len >= original.len() {
                continue;
            }
            preview.scratch.write_all(&bytes)?;
            preview.before += original.len();
            let row = preview.details.len() - 1;
            preview.items.push(Item { path: path.clone(), original, converted, offset: preview.after, len, row });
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

    pub fn save(mut self, replace: bool, cancelled: impl Fn() -> bool) -> Saved {
        let mut saved = Saved { count: 0, before: 0, after: 0, results: Vec::new() };
        let mut names = HashMap::new();
        for item in self.items {
            if cancelled() {
                break;
            }
            match item.publish(&mut self.scratch, replace && !item.converted, &mut names, &cancelled) {
                Ok(path) => {
                    saved.count += 1;
                    saved.before += item.original.len();
                    saved.after += item.len;
                    saved.results.push((item.row, Ok(path)));
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted && cancelled() => break,
                Err(err) => saved.results.push((item.row, Err(err.to_string()))),
            }
        }
        saved
    }
}

impl Item {
    fn publish(&self, scratch: &mut File, replace: bool, names: &mut HashMap<PathBuf, usize>, cancelled: &impl Fn() -> bool) -> io::Result<PathBuf> {
        let mut dest = self.path.clone();
        let target = if replace {
            if self.original.nlink() > 1 || self.original.uid() != unsafe { libc::geteuid() } {
                return Err(io::Error::other("Multiple hard links or a different owner. Create a copy instead."));
            }
            ops::Target::new(&dest)?
        } else {
            let mut name = self.path.file_stem().unwrap_or_default().to_owned();
            name.push("-compressed.");
            let ext = if self.converted { std::ffi::OsStr::new("webp") } else { self.path.extension().unwrap_or_default() };
            name.push(ext);
            dest.set_file_name(name);
            // Count planned outputs, not files on disk. An existing copy must still be reported.
            let number = names.entry(dest.clone()).or_default();
            *number += 1;
            if *number > 1 {
                let mut numbered = dest.file_stem().unwrap_or_default().to_owned();
                numbered.push(format!("-{number}."));
                numbered.push(ext);
                dest.set_file_name(numbered);
            }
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
        if let Err(err) = ops::require_same_file(&partial, &metadata) {
            partial.disable_cleanup(true);
            return Err(err);
        }
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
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
    fn a_broken_or_resized_result_is_refused() {
        let mut jpeg = Vec::new();
        DynamicImage::ImageRgba8(pixels()).into_rgb8().write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, 80)).unwrap();
        assert!(opens_as(&jpeg, ImageFormat::Jpeg, (160, 120)));
        assert!(!opens_as(&jpeg, ImageFormat::Jpeg, (120, 160)));
        assert!(!opens_as(&jpeg[..jpeg.len() / 2], ImageFormat::Jpeg, (160, 120)));
    }

    #[test]
    fn same_stem_copies_are_numbered_only_within_the_batch() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["photo.bmp", "photo.tiff", "photo.gif"].map(|name| dir.path().join(name));
        for path in &paths {
            pixels().save(path).unwrap();
        }
        let first = dir.path().join("photo-compressed.webp");
        let second = dir.path().join("photo-compressed-2.webp");
        let third = dir.path().join("photo-compressed-3.webp");
        fs::write(&second, b"existing").unwrap();
        let Saved { count: saved, results, .. } = Preview::build(&paths, DEFAULT, || false).unwrap().save(true, || false);
        assert_eq!(saved, 2, "{results:?}");
        assert!(results[1].1.as_ref().unwrap_err().contains("already exists"));
        assert_eq!(results.iter().map(|(row, _)| *row).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(fs::read(&second).unwrap(), b"existing");
        assert!(first.is_file() && third.is_file());
        assert!(!dir.path().join("photo-compressed-4.webp").exists());
        let retry = Preview::build(&paths[..1], DEFAULT, || false).unwrap();
        assert_eq!(retry.save(false, || false).count, 0);
    }

    #[test]
    fn cancelled_preview_does_not_offer_a_partial_batch() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ["one.bmp", "two.bmp"].map(|name| dir.path().join(name));
        for path in &paths {
            pixels().save(path).unwrap();
        }
        let calls = std::cell::Cell::new(0);
        let preview = Preview::build(&paths, DEFAULT, || {
            calls.set(calls.get() + 1);
            calls.get() >= 3
        });
        assert!(matches!(preview, Err(err) if err.kind() == io::ErrorKind::Interrupted));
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
        let Saved { count: saved, results, .. } = preview.save(true, || false);
        assert_eq!(saved, 3, "{results:?}");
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
        assert_eq!(webp.save(true, || false).count, 1);
        let len = preview.after;
        assert_eq!(preview.save(true, || false).count, 1);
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
        assert_eq!(preview().save(true, || true).count, 0);
        let started = std::cell::Cell::new(false);
        let Saved { count: saved, results, .. } = preview().save(true, || started.replace(true));
        assert_eq!(saved, 0);
        assert!(results.is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(preview().save(false, || false).count, 1);
        let dest = dir.path().join("test-compressed.png");
        assert_eq!(image::open(&dest).unwrap().into_rgba8(), image);
        fs::write(&dest, "existing").unwrap();
        assert_eq!(preview().save(false, || false).count, 0);
        assert_eq!(fs::read(&dest).unwrap(), b"existing");
        assert_eq!(fs::read(&path).unwrap(), original);
        let stale = preview();
        fs::write(&path, "changed after preview").unwrap();
        assert_eq!(stale.save(true, || false).count, 0);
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
        let (_, _, compressed) = encode(&paths[2], DEFAULT, &|| false).unwrap();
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
        assert_eq!(preview.save(true, || false).count, 1);
        let saved = image::open(&path).unwrap().into_rgba8();
        assert_eq!(saved.dimensions(), image.dimensions());
        assert!(saved.pixels().zip(image.pixels()).all(|(a, b)| a[3] == b[3]));
    }
}
