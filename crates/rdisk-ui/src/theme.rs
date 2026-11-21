//! Layout B palette; views consume these tokens rather than literal colors.

use rake::gpui::{self, Rgba};

/// Dark surfaces and semantic inks installed by the application.
#[derive(Clone, Copy, rake::Theme)]
pub struct Theme {
    /// Window surface and inverse ink.
    pub surface: Rgba,
    /// Grouped controls and inset surfaces.
    pub panel: Rgba,
    /// Expanded rows and sheets.
    pub inset: Rgba,
    /// Primary ink.
    pub ink: Rgba,
    /// Secondary text in capacity labels and item sizes.
    pub secondary: Rgba,
    /// Tertiary ink and metadata.
    pub muted: Rgba,
    /// Dim outlines and empty selection controls.
    pub faint: Rgba,
    /// Row separators.
    pub divider: Rgba,
    /// Outlined controls and sheet edges.
    pub control_border: Rgba,
    /// Primary action fill.
    pub accent: Rgba,
    /// Keyboard focus outline.
    pub focus: Rgba,
    /// Protected-folder notice surface.
    pub notice_surface: Rgba,
    /// Protected-folder notice text and icon.
    pub notice_ink: Rgba,
    /// Quiet control surface and icon tiles.
    pub fill: Rgba,
    /// Active controls and empty usage tracks.
    pub chip: Rgba,
    /// Actually freed space.
    pub success: Rgba,
    /// Recoverable space in Trash.
    pub trash: Rgba,
    /// Shades for occupied space outside the cleanup inventory.
    pub other: [Rgba; 4],
    /// Free space in the full-width matrix.
    pub free: Rgba,
    /// Free space in miniature Home strips.
    pub mini_free: Rgba,
    /// Unmeasured space while scanning.
    pub unmeasured: Rgba,
    /// Neutral disk map tiles.
    pub map_shades: [Rgba; 4],
    /// Fill for selected cleanup items in the map.
    pub map_selected: Rgba,
    /// Fill for found cleanup items in the map.
    pub map_found: Rgba,
    /// Sheet backdrop.
    pub scrim: Rgba,
}

rake::theme!(Theme);

impl Default for Theme {
    fn default() -> Self {
        Self {
            surface: gpui::rgb(0x0C0C0E),
            panel: gpui::rgb(0x111114),
            inset: gpui::rgb(0x18181C),
            ink: gpui::rgb(0xECECEF),
            secondary: gpui::rgb(0xB3B3BA),
            muted: gpui::rgb(0x74747D),
            faint: gpui::rgb(0x3B3B42),
            divider: gpui::rgb(0x1F1F24),
            control_border: gpui::rgb(0x2C2C32),
            accent: gpui::rgb(0xECECEF),
            focus: gpui::rgb(0xECECEF),
            notice_surface: gpui::rgb(0x2A2112),
            notice_ink: gpui::rgb(0xE8B04B),
            fill: gpui::rgb(0x1A1A1F),
            chip: gpui::rgb(0x26262C),
            success: gpui::rgb(0x5BD69A),
            trash: gpui::rgb(0x2F5C45),
            other: [0x2B2B31, 0x303037, 0x27272D, 0x35353C].map(gpui::rgb),
            free: gpui::rgb(0x151519),
            mini_free: gpui::rgb(0x202025),
            unmeasured: gpui::rgb(0x1D1D22),
            map_shades: [0x17171B, 0x1A1A1F, 0x151519, 0x1C1C21].map(gpui::rgb),
            map_selected: gpui::rgb(0xD8D8DD),
            map_found: gpui::rgb(0x24242A),
            scrim: gpui::rgba(0x00000099),
        }
    }
}
