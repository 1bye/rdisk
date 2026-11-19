//! Pure layout calculations and project grouping; authoritative items remain unchanged.

use rdisk_model::{Bytes, Item};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ContentRow {
    PreviousUndo,
    Permission,
    Category(rdisk_model::Category),
    Item(Vec<usize>),
    Empty,
    Skipped(usize),
}

impl ContentRow {
    pub fn is_ordered_before(&self, next: &Self, state: &crate::State) -> bool {
        let (Self::Item(a), Self::Item(b)) = (self, next) else {
            return true;
        };
        let bytes = |indices: &[usize]| {
            indices.iter().fold(0u64, |total, index| {
                total.saturating_add(state.items[*index].bytes.0)
            })
        };
        bytes(b)
            .cmp(&bytes(a))
            .then_with(|| state.items[a[0]].name.cmp(&state.items[b[0]].name))
            .is_le()
    }

    pub fn key(&self, state: &crate::State) -> String {
        match self {
            Self::Item(indices) => format!("item-{}", state.items[indices[0]].id),
            Self::Skipped(index) => format!(
                "skipped-{}",
                state.report.as_ref().expect("report row").skipped[*index]
                    .path
                    .display()
            ),
            other => format!("{other:?}"),
        }
    }
}

pub(crate) fn same_row_membership(previous: &crate::State, next: &crate::State) -> bool {
    previous.needs_disk_access == next.needs_disk_access
        && (previous.items.is_empty() && previous.phase != crate::Phase::Idle)
            == (next.items.is_empty() && next.phase != crate::Phase::Idle)
        && (previous.undo_available && previous.report.is_none())
            == (next.undo_available && next.report.is_none())
        && previous
            .report
            .iter()
            .flat_map(|r| &r.skipped)
            .map(|s| &s.path)
            .eq(next.report.iter().flat_map(|r| &r.skipped).map(|s| &s.path))
        && previous.items.len() == next.items.len()
        && previous.items.iter().zip(&next.items).all(|(a, b)| {
            a.id == b.id && a.rule == b.rule && a.path == b.path && a.category == b.category
        })
}

/// Rebuilt on snapshots/expansion, never while the list is merely scrolling.
pub(crate) fn content_rows(
    state: &crate::State,
    expanded: &BTreeSet<rdisk_model::Category>,
) -> Vec<ContentRow> {
    let mut rows = Vec::new();
    if state.undo_available && state.report.is_none() {
        rows.push(ContentRow::PreviousUndo);
    }
    if state.needs_disk_access {
        rows.push(ContentRow::Permission);
    }
    let positions: BTreeMap<_, _> = state
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| (item.id.as_str(), index))
        .collect();
    for category in rdisk_model::Category::ALL {
        let items: Vec<_> = state
            .items
            .iter()
            .filter(|item| item.category == category)
            .collect();
        if items.is_empty() && !state.items.is_empty() {
            continue;
        }
        rows.push(ContentRow::Category(category));
        if expanded.contains(&category) {
            rows.extend(project_rows(&items).into_iter().map(|group| {
                ContentRow::Item(
                    group
                        .items
                        .iter()
                        .map(|item| positions[item.id.as_str()])
                        .collect(),
                )
            }));
        }
    }
    if state.items.is_empty() && state.phase != crate::Phase::Idle {
        rows.push(ContentRow::Empty);
    }
    if let Some(report) = &state.report {
        rows.extend((0..report.skipped.len()).map(ContentRow::Skipped));
    }
    rows
}

pub(crate) struct ItemRow<'a> {
    pub items: Vec<&'a Item>,
}

impl ItemRow<'_> {
    pub fn bytes(&self) -> Bytes {
        Bytes(
            self.items
                .iter()
                .fold(0u64, |sum, item| sum.saturating_add(item.bytes.0)),
        )
    }

    pub fn chip(&self) -> String {
        let names: BTreeSet<_> = self
            .items
            .iter()
            .filter_map(|i| i.path.file_name())
            .map(|n| n.to_string_lossy())
            .collect();
        names.into_iter().collect::<Vec<_>>().join(" · ")
    }
}

pub(crate) fn project_rows<'a>(items: &[&'a Item]) -> Vec<ItemRow<'a>> {
    let projects: BTreeSet<_> = rdisk_rules::catalog()
        .into_iter()
        .filter(|r| matches!(r.detector, rdisk_rules::Detector::Project { .. }))
        .map(|r| r.id)
        .collect();
    let mut groups: BTreeMap<(String, PathBuf), Vec<&Item>> = BTreeMap::new();
    for &item in items {
        let path = if projects.contains(item.rule.as_str()) {
            item.path.parent().unwrap_or(&item.path)
        } else {
            &item.path
        };
        groups
            .entry((item.rule.clone(), path.to_owned()))
            .or_default()
            .push(item);
    }
    let mut rows: Vec<_> = groups
        .into_values()
        .map(|items| ItemRow { items })
        .collect();
    rows.sort_by(|a, b| {
        b.bytes()
            .0
            .cmp(&a.bytes().0)
            .then_with(|| a.items[0].name.cmp(&b.items[0].name))
    });
    rows
}

pub(crate) fn age_note(item: &Item, now: u64) -> String {
    if item.rule == "worktree" {
        return "Merged".into();
    }
    let Some(activity) = item.activity else {
        return if item.stale {
            "Stale · age unknown"
        } else {
            "Age unknown"
        }
        .into();
    };
    let days = now.saturating_sub(activity) / 86_400;
    if !item.stale && days == 0 {
        return "Active today".into();
    }
    let age = if days >= 365 {
        format!("{} y", days / 365)
    } else if days >= 30 {
        format!("{} mo", days / 30)
    } else {
        format!("{days} d")
    };
    format!("{} {age}", if item.stale { "Stale" } else { "Active" })
}

/// Design labels use GB for the summary and TB for large volume capacities.
pub(crate) fn space_label(bytes: Bytes) -> String {
    if bytes.0 >= 1_000_000_000_000 {
        let amount = format!("{:.1}", bytes.0 as f64 / 1_000_000_000_000.);
        format!("{} TB", amount.trim_end_matches(".0"))
    } else if (10_000_000..1_000_000_000).contains(&bytes.0) {
        format!("{:.2} GB", bytes.0 as f64 / 1_000_000_000.)
    } else if bytes.0 >= 1_000_000_000 {
        let tenths = bytes.0.saturating_add(50_000_000) / 100_000_000;
        format!("{}.{:01} GB", tenths / 10, tenths % 10)
    } else {
        bytes.to_string()
    }
}

/// Rounded visual cells; exact byte values remain in the item and tooltip.
pub(crate) fn cell_count(bytes: u64, unit: u64) -> u64 {
    bytes
        .saturating_add(unit / 2)
        .checked_div(unit)
        .unwrap_or(0)
        .max(1)
}

/// Integer GB per cell; category rounding must fit alongside the inter-category gaps.
pub(crate) fn cell_scale(totals: &[u64], width: f32) -> u64 {
    let groups = totals.iter().filter(|n| **n > 0).count();
    if groups == 0 {
        return 1;
    }
    let capacity = (((width - 4. * groups.saturating_sub(1) as f32 + 2.) / 7.)
        .floor()
        .max(groups as f32)) as u64;
    let fits = |gb: u64| {
        totals
            .iter()
            .filter(|n| **n > 0)
            .map(|n| cell_count(*n, gb.saturating_mul(1_000_000_000)))
            .sum::<u64>()
            <= capacity
    };
    let mut low = 1;
    let mut high = totals
        .iter()
        .copied()
        .max()
        .unwrap_or(1)
        .div_ceil(1_000_000_000)
        .max(1);
    while low < high {
        let middle = low + (high - low) / 2;
        if fits(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

#[cfg(test)]
mod tests {
    use super::*;
    use rdisk_model::{Category, CleanAction, Identity, Tier};

    fn item(path: &str) -> Item {
        Item {
            id: path.into(),
            rule: "javascript".into(),
            path: path.into(),
            name: "web".into(),
            category: Category::Developer,
            tier: Tier::Rebuild,
            bytes: Bytes(100),
            activity: Some(0),
            stale: true,
            regenerate: String::new(),
            action: CleanAction::Trash,
            identity: Identity {
                device: 0,
                inode: 0,
                changed_ns: 0,
            },
            docker_usage: Vec::new(),
        }
    }

    #[test]
    fn project_row_keeps_all_exact_ids_paths_and_bytes() {
        let a = item("/fixture/web/node_modules");
        let b = item("/fixture/web/.next");
        let c = item("/fixture/other/dist");
        let rows = project_rows(&[&a, &b, &c]);
        assert_eq!(rows.len(), 2);
        let row = rows
            .iter()
            .find(|r| r.items.len() == 2)
            .expect("grouped project");
        assert_eq!(row.chip(), ".next · node_modules");
        assert_eq!(row.bytes(), Bytes(200));
        assert_eq!(
            row.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            vec![a.id.as_str(), b.id.as_str()]
        );
        assert_eq!(age_note(&a, 400 * 86_400), "Stale 1 y");
        let mut active = a.clone();
        active.stale = false;
        active.activity = Some(400 * 86_400);
        assert_eq!(age_note(&active, 400 * 86_400), "Active today");
    }

    #[test]
    fn reference_summary_keeps_one_gb_cells_and_readable_sizes() {
        let totals = [
            31_400_000_000,
            22_200_000_000,
            11_600_000_000,
            7_480_000_000,
            3_530_000_000,
            1_250_000_000,
            420_000_000,
        ];
        assert_eq!(cell_scale(&totals, 612.), 1);
        assert_eq!(
            totals
                .iter()
                .map(|n| cell_count(*n, 1_000_000_000))
                .sum::<u64>(),
            78
        );
        assert_eq!(space_label(Bytes(1_250_000_000)), "1.3 GB");
        assert_eq!(space_label(Bytes(800_000_000)), "0.80 GB");
        assert_eq!(space_label(Bytes(420_000_000)), "0.42 GB");
        assert_eq!(space_label(Bytes(2_000_000_000_000)), "2 TB");
        assert_eq!(space_label(Bytes(1_100_000_000_000)), "1.1 TB");
        assert_eq!(space_label(Bytes(1024)), "1.0 KB");
    }

    #[test]
    fn cells_fit_narrow_and_large_volumes_without_losing_categories() {
        let totals = [1_000_000_000_000, 90_000_000_000, 1, 40_000_000_000];
        for width in [300., 612., 1000.] {
            let scale = cell_scale(&totals, width);
            let count: u64 = totals
                .iter()
                .map(|n| cell_count(*n, scale * 1_000_000_000))
                .sum();
            assert!(count as f32 * 7. + 10. <= width, "{count} cells at {width}");
            assert!(scale > 1);
        }
        assert_eq!(cell_scale(&[1_000_000_000, 1], 612.), 1);
        assert_eq!(cell_scale(&[], 612.), 1);
    }
}
