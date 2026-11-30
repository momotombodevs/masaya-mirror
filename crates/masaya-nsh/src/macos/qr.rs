//! The pairing QR's modules from Core Image's `CIQRCodeGenerator`.

use std::ffi::c_void;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_core_foundation::{CGRect, CGSize};
use objc2_core_image::{CIContext, CIFilter, kCIFormatL8};
use objc2_foundation::{NSData, NSDictionary, NSString};

use crate::qr::QrModules;

/// Larger than any pairing payload needs (version 4 is 33 modules), so a broken image cannot
/// make the app allocate much.
const MAX_SIDE: usize = 177;

/// The modules of the QR of `payload`, with medium error correction.
pub(crate) fn qr_modules(payload: &str) -> Option<QrModules> {
    let message = NSData::with_bytes(payload.as_bytes());
    let level = NSString::from_str("M");
    let keys = [
        &*NSString::from_str("inputMessage"),
        &*NSString::from_str("inputCorrectionLevel"),
    ];
    let values: [&AnyObject; 2] = [&message, &level];
    let parameters = NSDictionary::from_slices(&keys, &values);
    // SAFETY: the parameters are the filter's documented `NSData` message and `NSString` level.
    let filter: Retained<CIFilter> = unsafe {
        CIFilter::filterWithName_withInputParameters(
            &NSString::from_str("CIQRCodeGenerator"),
            Some(&parameters),
        )
    }?;
    // SAFETY: plain property reads on a live filter and image.
    let image = unsafe { filter.outputImage() }?;
    let extent = unsafe { image.extent() };
    let width = extent.size.width as usize;
    let height = extent.size.height as usize;
    if width == 0 || width > MAX_SIDE || height != width {
        return None;
    }
    let mut pixels = vec![255u8; width * height];
    // SAFETY: `pixels` holds `height` rows of `width` one-byte L8 pixels, the bounds rendered.
    unsafe {
        let context = CIContext::context();
        context.render_toBitmap_rowBytes_bounds_format_colorSpace(
            &image,
            NonNull::new_unchecked(pixels.as_mut_ptr().cast::<c_void>()),
            width as isize,
            CGRect::new(extent.origin, CGSize::new(width as f64, height as f64)),
            kCIFormatL8,
            None,
        );
    }
    QrModules::from_luma(width, &pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finder_at(modules: &QrModules, left: usize, top: usize) -> bool {
        (0..7).all(|i| {
            modules.is_dark(left + i, top)
                && modules.is_dark(left + i, top + 6)
                && modules.is_dark(left, top + i)
                && modules.is_dark(left + 6, top + i)
        }) && !modules.is_dark(left + 1, top + 1)
            && modules.is_dark(left + 3, top + 3)
    }

    #[test]
    fn a_pairing_payload_becomes_an_upright_qr() {
        let modules = qr_modules("WIFI:T:ADB;S:masaya-abc123;P:Abcd23456789;;").unwrap();
        let size = modules.size();
        assert!((21..=MAX_SIDE).contains(&size), "{size}");
        let start = (0..size).find(|&i| modules.is_dark(i, i)).unwrap();
        let far = size - start - 7;
        assert!(finder_at(&modules, start, start), "top left");
        assert!(finder_at(&modules, far, start), "top right");
        assert!(finder_at(&modules, start, far), "bottom left");
        assert!(
            !finder_at(&modules, far, far),
            "a flipped code has a bottom-right finder"
        );
    }
}

#[cfg(test)]
mod diagnose_ci {
    use super::*;

    #[test]
    fn diagnose_qr_on_ci() {
        let message = NSData::with_bytes(b"WIFI:T:ADB;S:masaya-abc123;P:Abcd23456789;;");
        let level = NSString::from_str("M");
        let keys = [
            &*NSString::from_str("inputMessage"),
            &*NSString::from_str("inputCorrectionLevel"),
        ];
        let values: [&AnyObject; 2] = [&message, &level];
        let parameters = NSDictionary::from_slices(&keys, &values);
        // SAFETY: the filter's documented parameters, as in `qr_modules`.
        let filter = unsafe {
            CIFilter::filterWithName_withInputParameters(
                &NSString::from_str("CIQRCodeGenerator"),
                Some(&parameters),
            )
        };
        let Some(filter) = filter else {
            panic!("DIAG: no filter")
        };
        // SAFETY: property reads on a live filter and image.
        let Some(image) = (unsafe { filter.outputImage() }) else {
            panic!("DIAG: no output image")
        };
        let extent = unsafe { image.extent() };
        panic!("DIAG: extent {:?} {:?}", extent.origin, extent.size);
    }
}
