//! EXIF metadata extraction behind the ExifExtractor port.

use std::path::Path;

pub fn extract_exif(path: &Path) -> phonekit_domain::ExifInfo {
    let mut info = phonekit_domain::ExifInfo::empty();
    let Ok(file) = std::fs::File::open(path) else {
        return info;
    };
    let mut buffered = std::io::BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut buffered) else {
        return info;
    };
    info.datetime_original = exif
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .and_then(|f| match &f.value {
            exif::Value::Ascii(v) => v
                .first()
                .map(|b| String::from_utf8_lossy(b).trim().to_string())
                .filter(|s| !s.is_empty()),
            _ => None,
        });
    let dim = |tag| {
        exif.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| match &f.value {
                exif::Value::Long(v) => v.first().copied(),
                exif::Value::Short(v) => v.first().map(|x| u32::from(*x)),
                _ => None,
            })
    };
    info.width = dim(exif::Tag::PixelXDimension);
    info.height = dim(exif::Tag::PixelYDimension);
    info
}

/// Port adapter for `phonekit_domain::ExifExtractor`.
pub struct KamadakExifExtractor;

impl phonekit_domain::ExifExtractor for KamadakExifExtractor {
    fn extract(&self, path: &Path) -> phonekit_domain::ExifInfo {
        extract_exif(path)
    }
}
