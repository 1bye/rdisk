//! Visible local icons are rasterized to one small bitmap at the platform boundary.

use rake::gpui::Image;
use std::{path::Path, sync::Arc};

#[cfg(target_os = "macos")]
pub(crate) fn load(path: &Path) -> Option<Arc<Image>> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    use rake::gpui::ImageFormat;

    objc2::rc::autoreleasepool(|_| {
        let path = NSString::from_str(path.to_str()?);
        let native = NSWorkspace::sharedWorkspace().iconForFile(&path);
        small_png(&native).map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
    })
}

#[cfg(target_os = "macos")]
fn small_png(image: &objc2_app_kit::NSImage) -> Option<Vec<u8>> {
    use objc2::AllocAnyThread;
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBitmapImageRep, NSCompositingOperation, NSDeviceRGBColorSpace,
        NSGraphicsContext,
    };
    use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize};

    const PIXELS: isize = 44;
    // SAFETY: null planes request AppKit-owned storage; dimensions/strides describe
    // one fixed 44x44, 8-bit interleaved RGBA bitmap. The named color space is static.
    let bitmap = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),std::ptr::null_mut(),PIXELS,PIXELS,8,4,true,false,NSDeviceRGBColorSpace,PIXELS*4,32,
        )
    }?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&bitmap)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect_fromRect_operation_fraction(
        NSRect::new(
            NSPoint::new(0., 0.),
            NSSize::new(PIXELS as f64, PIXELS as f64),
        ),
        NSRect::ZERO,
        NSCompositingOperation::SourceOver,
        1.,
    );
    NSGraphicsContext::restoreGraphicsState_class();
    // SAFETY: the empty properties dictionary uses the encoder defaults and contains
    // no values of an unexpected Objective-C type. Only the small bitmap is encoded.
    unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .map(|data| data.to_vec())
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn load(_: &Path) -> Option<Arc<Image>> {
    None
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn native_folder_icon_is_a_single_small_png() {
        use objc2_app_kit::NSBitmapImageRep;
        use objc2_foundation::NSData;
        let fixture = tempfile::tempdir().expect("fixture folder");
        let icon = std::thread::spawn(move || super::load(fixture.path()))
            .join()
            .expect("icon worker")
            .expect("rasterized PNG");
        let png = &icon.bytes;
        objc2::rc::autoreleasepool(|_| {
            assert!(png.len() < 32 * 1024, "icon encoded to {} bytes", png.len());
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
            let bitmap =
                NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(png)).expect("decode PNG");
            assert_eq!(bitmap.pixelsWide(), 44);
            assert_eq!(bitmap.pixelsHigh(), 44);
        });
    }
}
