//! Layout A palette; views consume these tokens rather than literal colors.

use rake::gpui::{self, Rgba};
use rdisk_model::{Category, Tier, VolumeKind};

/// Light-theme surfaces, semantic inks, and badges installed by the application.
#[derive(Clone, Copy, rake::Theme)]
pub struct Theme {
    /// Window surface and inverse ink.
    pub surface: Rgba,
    /// Machine navigation surface.
    pub sidebar: Rgba,
    /// Expanded rows.
    pub inset: Rgba,
    /// Primary ink.
    pub ink: Rgba,
    /// Secondary ink and disconnected status.
    pub muted: Rgba,
    /// Category disclosure arrows.
    pub disclosure: Rgba,
    /// Sidebar border.
    pub border: Rgba,
    /// Category separators.
    pub divider: Rgba,
    /// Selected disk outline.
    pub card_border: Rgba,
    /// Unchecked control outline.
    pub control_border: Rgba,
    /// Primary action and SSD medium.
    pub accent: Rgba,
    /// Keyboard focus outline.
    pub focus: Rgba,
    /// Stop-scanning action.
    pub danger: Rgba,
    /// Protected-folder notice surface.
    pub notice_surface: Rgba,
    /// Protected-folder Settings button outline.
    pub notice_border: Rgba,
    /// Protected-folder notice text and icon.
    pub notice_ink: Rgba,
    /// Inset folder chips and empty usage tracks.
    pub chip: Rgba,
    /// Secondary text in capacity labels, legends and item sizes.
    pub secondary: Rgba,
    /// Empty disk usage track.
    pub track: Rgba,
    /// Dashed add-disk outline.
    pub dashed: Rgba,
    /// HDD and unknown medium.
    pub hdd: Rgba,
    /// Connected status and actual freed space.
    pub success: Rgba,
    /// Safe, Rebuild, Review inks.
    pub tiers: [Rgba; 3],
    /// Fixed category palette, in domain order.
    pub categories: [Rgba; 7],
    /// RS, JS, SW, PY, GIT badge backgrounds.
    pub badges: [Rgba; 5],
    /// Sheet backdrop and card shadow.
    pub scrim: Rgba,
}

rake::theme!(Theme);

impl Theme {
    pub(crate) fn category(&self, category: Category) -> Rgba {
        self.categories[Category::ALL
            .iter()
            .position(|c| *c == category)
            .unwrap_or(0)]
    }

    pub(crate) fn tier(&self, tier: Tier) -> Rgba {
        self.tiers[match tier {
            Tier::Safe => 0,
            Tier::Rebuild => 1,
            Tier::Review => 2,
        }]
    }

    pub(crate) fn medium(&self, kind: VolumeKind) -> Rgba {
        if kind == VolumeKind::Ssd {
            self.accent
        } else {
            self.hdd
        }
    }

    pub(crate) fn badge(&self, language: &str) -> Rgba {
        self.badges[match language {
            "JS" => 1,
            "SW" => 2,
            "PY" => 3,
            "GIT" => 4,
            _ => 0,
        }]
    }
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            surface: gpui::rgb(0xFFFFFF),
            sidebar: gpui::rgb(0xF6F6F8),
            inset: gpui::rgb(0xFBFBFC),
            ink: gpui::rgb(0x17181C),
            muted: gpui::rgb(0x7A7E88),
            disclosure: gpui::rgb(0x8B8F99),
            border: gpui::rgb(0xECECEF),
            divider: gpui::rgb(0xF0F0F2),
            card_border: gpui::rgb(0xE2E2E7),
            control_border: gpui::rgb(0xC4C6CD),
            accent: gpui::rgb(0x6D4ED8),
            focus: gpui::rgb(0xBCA9FF),
            danger: gpui::rgb(0xDC2626),
            notice_surface: gpui::rgb(0xFFF8E7),
            notice_border: gpui::rgb(0xE8C888),
            notice_ink: gpui::rgb(0x7A4B0C),
            chip: gpui::rgb(0xF2F2F5),
            secondary: gpui::rgb(0x4A4D57),
            track: gpui::rgb(0xE6E6EA),
            dashed: gpui::rgb(0xD4D5DB),
            hdd: gpui::rgb(0x6B6F7A),
            success: gpui::rgb(0x12B886),
            tiers: [
                gpui::rgb(0x0B7A59),
                gpui::rgb(0xB4410B),
                gpui::rgb(0x5B3FD6),
            ],
            categories: Category::ALL.map(|c| gpui::rgb(c.color())),
            badges: [
                gpui::rgb(0xC2410C),
                gpui::rgb(0x9A6B00),
                gpui::rgb(0xE8590C),
                gpui::rgb(0x3B82F6),
                gpui::rgb(0x5B3FD6),
            ],
            scrim: gpui::rgba(0x17181C38),
        }
    }
}
