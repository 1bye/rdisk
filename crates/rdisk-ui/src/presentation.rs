//! Pure layout calculations and project grouping; authoritative items remain unchanged.

use rdisk_model::{Bytes, Item};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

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
    groups
        .into_values()
        .map(|items| ItemRow { items })
        .collect()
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

/// Integer GB per cell; category rounding must fit alongside the inter-category gaps.
pub(crate) fn cell_scale(totals: &[u64], width: f32) -> u64 {
    let groups = totals.iter().filter(|n| **n > 0).count();
    if groups == 0 {
        return 1;
    }
    let capacity = (((width - 6. * groups.saturating_sub(1) as f32) / 8.)
        .floor()
        .max(groups as f32)) as u64;
    let fits = |gb: u64| {
        totals
            .iter()
            .filter(|n| **n > 0)
            .map(|n| n.div_ceil(gb.saturating_mul(1_000_000_000)))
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
    fn cells_fit_narrow_and_large_volumes_without_losing_categories() {
        let totals = [1_000_000_000_000, 90_000_000_000, 1, 40_000_000_000];
        for width in [300., 612., 1000.] {
            let scale = cell_scale(&totals, width);
            let count: u64 = totals
                .iter()
                .map(|n| n.div_ceil(scale * 1_000_000_000))
                .sum();
            assert!(count as f32 * 8. + 18. <= width, "{count} cells at {width}");
            assert!(scale > 1);
        }
        assert_eq!(cell_scale(&[1_000_000_000, 1], 612.), 1);
        assert_eq!(cell_scale(&[], 612.), 1);
    }
}
