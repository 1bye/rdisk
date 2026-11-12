//! Visible local icons are rasterized to one small bitmap at the platform boundary.

#[cfg(target_os = "macos")]
pub(crate) fn apply(
    view: &mut rdisk_ui::DiskView,
    ids: &[String],
    cx: &mut rake::gpui::Context<rdisk_ui::DiskView>,
) {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    use rake::gpui::{Image, ImageFormat};
    use std::sync::Arc;

    objc2::rc::autoreleasepool(|_| {
        let workspace = NSWorkspace::sharedWorkspace();
        for id in ids {
            let Some(path) = view.icon_path(id) else {
                continue;
            };
            let image = path.to_str().and_then(|path| {
                let native = workspace.iconForFile(&NSString::from_str(path));
                small_png(&native).map(|bytes| Arc::new(Image::from_bytes(ImageFormat::Png, bytes)))
            });
            view.set_icon(id.clone(), image, cx);
        }
    });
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
pub(crate) fn apply(
    view: &mut rdisk_ui::DiskView,
    ids: &[String],
    cx: &mut rake::gpui::Context<rdisk_ui::DiskView>,
) {
    for id in ids {
        view.set_icon(id.clone(), None, cx);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn native_folder_icon_is_a_single_small_png() {
        use objc2_app_kit::{NSBitmapImageRep, NSWorkspace};
        use objc2_foundation::{NSData, NSString};
        let fixture = tempfile::tempdir().expect("fixture folder");
        objc2::rc::autoreleasepool(|_| {
            let image = NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(
                fixture.path().to_str().expect("fixture path"),
            ));
            let png = super::small_png(&image).expect("rasterized PNG");
            assert!(png.len() < 32 * 1024, "icon encoded to {} bytes", png.len());
            assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
            let bitmap =
                NSBitmapImageRep::imageRepWithData(&NSData::with_bytes(&png)).expect("decode PNG");
            assert_eq!(bitmap.pixelsWide(), 44);
            assert_eq!(bitmap.pixelsHigh(), 44);
        });
    }
}
