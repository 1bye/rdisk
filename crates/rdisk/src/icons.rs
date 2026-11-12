//! Native file icons are resolved at the platform boundary, outside rdisk-ui.

#[cfg(target_os = "macos")]
pub(crate) fn apply(view: &mut rdisk_ui::DiskView, state: &rdisk_ui::State) {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::NSString;
    use rake::gpui::{Image, ImageFormat};
    use std::sync::Arc;
    if state.host != "local" {
        return;
    }
    let workspace = NSWorkspace::sharedWorkspace();
    for item in state.items.iter().take(500) {
        if view.has_icon(&item.id) {
            continue;
        }
        if let Some(path) = item.path.to_str() {
            let icon = workspace.iconForFile(&NSString::from_str(path));
            if let Some(data) = icon.TIFFRepresentation() {
                view.set_icon(
                    item.id.clone(),
                    Arc::new(Image::from_bytes(ImageFormat::Tiff, data.to_vec())),
                );
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn apply(_view: &mut rdisk_ui::DiskView, _state: &rdisk_ui::State) {}
