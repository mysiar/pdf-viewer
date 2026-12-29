//! PDF operations that take a document as bytes and return the edited bytes.
//!
//! Page numbers are zero-based. `pages` slices must be in ascending order
//! without duplicates.

use super::DEFAULT_THUMBNAIL_ASPECT;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use pdfium_render::prelude::*;
use std::ffi::{c_int, c_ulong, c_void};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const A4_SHORT_SIDE: f32 = 595.276;
const A4_LONG_SIDE: f32 = 841.89;

fn pdf_error(error: PdfiumError) -> String {
    format!("PDF error: {error}")
}

fn load<'a>(pdfium: &'a Pdfium, bytes: &'a [u8]) -> Result<PdfDocument<'a>, String> {
    pdfium
        .load_pdf_from_byte_slice(bytes, None)
        .map_err(pdf_error)
}

fn check_page_limit(current: u16, added: usize) -> Result<(), String> {
    if usize::from(current) + added > usize::from(u16::MAX) {
        return Err("The PDF would have too many pages.".to_owned());
    }
    Ok(())
}

/// Returns the width/height ratio of every page.
pub(crate) fn page_aspects(pdfium: &Pdfium, bytes: &[u8]) -> Result<Vec<f32>, PdfiumError> {
    let pdf = pdfium.load_pdf_from_byte_slice(bytes, None)?;
    let pages = pdf.pages();
    Ok((0..pages.len())
        .map(|index| {
            pages
                .get(index)
                .ok()
                .map(|page| (page.width().value, page.height().value))
                .filter(|(width, height)| *width > 0.0 && *height > 0.0)
                .map_or(DEFAULT_THUMBNAIL_ASPECT, |(width, height)| width / height)
        })
        .collect())
}

/// Formats pages for display and for Pdfium, one-based, e.g. `2-4, 7`.
pub(crate) fn format_page_ranges(pages: &[u16]) -> String {
    pages
        .chunk_by(|a, b| a + 1 == *b)
        .map(|run| match run {
            [first, .., last] => format!("{}-{}", first + 1, last + 1),
            _ => (run[0] + 1).to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) fn delete_pages(
    pdfium: &Pdfium,
    bytes: &[u8],
    pages: &[u16],
) -> Result<Vec<u8>, String> {
    let pdf = load(pdfium, bytes)?;
    if pages.len() >= usize::from(pdf.pages().len()) {
        return Err("A PDF must keep at least one page.".to_owned());
    }
    // Back to front, so the remaining indices stay valid.
    for &page in pages.iter().rev() {
        pdf.pages()
            .get(page)
            .and_then(|page| page.delete())
            .map_err(pdf_error)?;
    }
    pdf.save_to_bytes().map_err(pdf_error)
}

pub(crate) fn rotate_pages(
    pdfium: &Pdfium,
    bytes: &[u8],
    pages: &[u16],
    clockwise: bool,
) -> Result<Vec<u8>, String> {
    use PdfPageRenderRotation::{Degrees180, Degrees270, Degrees90, None as Upright};

    let pdf = load(pdfium, bytes)?;
    for &index in pages {
        let mut page = pdf.pages().get(index).map_err(pdf_error)?;
        let rotation = match (page.rotation().map_err(pdf_error)?, clockwise) {
            (Upright, true) | (Degrees180, false) => Degrees90,
            (Degrees90, true) | (Degrees270, false) => Degrees180,
            (Degrees180, true) | (Upright, false) => Degrees270,
            (Degrees270, true) | (Degrees90, false) => Upright,
        };
        page.set_rotation(rotation);
    }
    pdf.save_to_bytes().map_err(pdf_error)
}

/// Copies the pages in a one-based range such as `1-3,5` into a new PDF.
pub(crate) fn extract_pages(pdfium: &Pdfium, bytes: &[u8], range: &str) -> Result<Vec<u8>, String> {
    let source = load(pdfium, bytes)?;
    let mut target = pdfium.create_new_pdf().map_err(pdf_error)?;
    target
        .pages_mut()
        .copy_pages_from_document(&source, &range.replace(' ', ""), 0)
        .map_err(pdf_error)?;
    target.save_to_bytes().map_err(pdf_error)
}

/// Inserts copies of `pages` as one block before page `at`.
pub(crate) fn duplicate_pages(
    pdfium: &Pdfium,
    bytes: &[u8],
    pages: &[u16],
    at: u16,
) -> Result<Vec<u8>, String> {
    let source = load(pdfium, bytes)?;
    let mut target = load(pdfium, bytes)?;
    check_page_limit(target.pages().len(), pages.len())?;
    target
        .pages_mut()
        .copy_pages_from_document(&source, &format_page_ranges(pages).replace(' ', ""), at)
        .map_err(pdf_error)?;
    target.save_to_bytes().map_err(pdf_error)
}

/// Inserts every page of `inserted` before page `at`.
pub(crate) fn insert_pdf(
    pdfium: &Pdfium,
    bytes: &[u8],
    inserted: &[u8],
    at: u16,
) -> Result<Vec<u8>, String> {
    let source = load(pdfium, inserted)?;
    let count = source.pages().len();
    if count == 0 {
        return Err("The PDF to insert has no pages.".to_owned());
    }
    let mut target = load(pdfium, bytes)?;
    check_page_limit(target.pages().len(), usize::from(count))?;
    target
        .pages_mut()
        .copy_page_range_from_document(&source, 0..=count - 1, at)
        .map_err(pdf_error)?;
    target.save_to_bytes().map_err(pdf_error)
}

/// Inserts an empty page, the size of page `like`, before page `at`.
pub(crate) fn insert_blank_page(
    pdfium: &Pdfium,
    bytes: &[u8],
    like: u16,
    at: u16,
) -> Result<Vec<u8>, String> {
    let mut pdf = load(pdfium, bytes)?;
    check_page_limit(pdf.pages().len(), 1)?;
    let size = {
        let page = pdf.pages().get(like).map_err(pdf_error)?;
        PdfPagePaperSize::Custom(page.width(), page.height())
    };
    pdf.pages_mut()
        .create_page_at_index(size, at)
        .map_err(pdf_error)?;
    pdf.save_to_bytes().map_err(pdf_error)
}

/// Inserts one page per image before page `at`.
pub(crate) fn insert_images(
    pdfium: &Pdfium,
    bytes: &[u8],
    images: &[PathBuf],
    at: u16,
) -> Result<Vec<u8>, String> {
    add_images(load(pdfium, bytes)?, images, at)
}

pub(crate) fn pdf_from_images(pdfium: &Pdfium, images: &[PathBuf]) -> Result<Vec<u8>, String> {
    add_images(pdfium.create_new_pdf().map_err(pdf_error)?, images, 0)
}

fn add_images(mut pdf: PdfDocument, images: &[PathBuf], at: u16) -> Result<Vec<u8>, String> {
    check_page_limit(pdf.pages().len(), images.len())?;
    for (path, index) in images.iter().zip(at..) {
        add_image_page(&mut pdf, path, index)
            .map_err(|e| format!("Could not add {}: {e}", path.display()))?;
    }
    pdf.save_to_bytes().map_err(pdf_error)
}

/// Adds a page with the proportions of the image, as large as fits on A4.
fn add_image_page(pdf: &mut PdfDocument, path: &Path, index: u16) -> Result<(), String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let reader = ImageReader::new(Cursor::new(&data))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let is_jpeg = reader.format() == Some(ImageFormat::Jpeg);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // Cameras store photos sideways with a rotation tag. The page can carry
    // that rotation, but not the rare mirrored variants.
    let page_rotation = match orientation {
        Orientation::NoTransforms => Some(PdfPageRenderRotation::None),
        Orientation::Rotate90 => Some(PdfPageRenderRotation::Degrees90),
        Orientation::Rotate180 => Some(PdfPageRenderRotation::Degrees180),
        Orientation::Rotate270 => Some(PdfPageRenderRotation::Degrees270),
        _ => None,
    };

    let (mut object, (width, height), rotation) = match page_rotation {
        // Embed the JPEG data as it is: no quality loss, and a small PDF.
        Some(rotation) if is_jpeg => (
            PdfPageImageObject::new_from_jpeg_reader(pdf, Cursor::new(&data)).map_err(pdf_error)?,
            decoder.dimensions(),
            rotation,
        ),
        _ => {
            let mut image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
            image.apply_orientation(orientation);
            (
                PdfPageImageObject::new(pdf, &image).map_err(pdf_error)?,
                (image.width(), image.height()),
                PdfPageRenderRotation::None,
            )
        }
    };

    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let (max_width, max_height) = if width > height {
        (A4_LONG_SIDE, A4_SHORT_SIDE)
    } else {
        (A4_SHORT_SIDE, A4_LONG_SIDE)
    };
    let scale = (max_width / width).min(max_height / height);
    // Extreme proportions must not produce a page that is almost a line.
    let (width, height) = ((width * scale).max(1.0), (height * scale).max(1.0));

    object.scale(width, height).map_err(pdf_error)?;
    let size = PdfPagePaperSize::Custom(PdfPoints::new(width), PdfPoints::new(height));
    let mut page = pdf
        .pages_mut()
        .create_page_at_index(size, index)
        .map_err(pdf_error)?;
    page.objects_mut()
        .add_image_object(object)
        .map_err(pdf_error)?;
    page.set_rotation(rotation);
    Ok(())
}

/// Matches Pdfium's `FPDF_FILEWRITE`, followed by our own buffer.
#[repr(C)]
struct FileWriter {
    version: c_int,
    write_block: unsafe extern "C" fn(*mut FileWriter, *const c_void, c_ulong) -> c_int,
    output: Vec<u8>,
}

unsafe extern "C" fn write_block(
    writer: *mut FileWriter,
    data: *const c_void,
    size: c_ulong,
) -> c_int {
    if writer.is_null() || (data.is_null() && size > 0) {
        return 0;
    }
    if size > 0 {
        // SAFETY: Pdfium passes back the pointer given to FPDF_SaveAsCopy, and
        // `data` points to `size` readable bytes for the length of this call.
        unsafe {
            let block = std::slice::from_raw_parts(data.cast::<u8>(), size as usize);
            (*writer).output.extend_from_slice(block);
        }
    }
    1
}

/// Moves `pages` as one block, so that the first of them becomes page `to`.
///
/// `pdfium-render` has no safe wrapper for moving pages. Copying and deleting
/// them instead would break links and bookmarks that point to those pages.
pub(crate) fn move_pages(
    pdfium: &Pdfium,
    bytes: &[u8],
    pages: &[u16],
    to: u16,
) -> Result<Vec<u8>, String> {
    let bindings = pdfium.bindings();
    let indices: Vec<c_int> = pages.iter().map(|&page| c_int::from(page)).collect();
    let mut writer = FileWriter {
        version: 1,
        write_block,
        output: Vec::new(),
    };

    let document = bindings.FPDF_LoadMemDocument64(bytes, None);
    if document.is_null() {
        return Err("PDF error: could not load the document.".to_owned());
    }
    // `bytes`, `indices` and `writer` all outlive the document handle.
    let moved = bindings.is_true(bindings.FPDF_MovePages(
        document,
        indices.as_ptr(),
        indices.len() as c_ulong,
        c_int::from(to),
    ));
    let saved =
        moved && bindings.is_true(bindings.FPDF_SaveAsCopy(document, (&raw mut writer).cast(), 0));
    bindings.FPDF_CloseDocument(document);

    if saved {
        Ok(writer.output)
    } else {
        Err("PDF error: could not move the pages.".to_owned())
    }
}
