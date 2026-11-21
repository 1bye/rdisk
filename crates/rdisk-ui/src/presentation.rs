//! Pure layout calculations and project grouping; authoritative items remain unchanged.

use rdisk_model::{Bytes, Item};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ContentRow {
    PreviousUndo,
    Item(Vec<usize>),
    Empty,
    Skipped(usize),
    Freed,
    Trashed,
    Completed,
    CompletedPath(usize),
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
            other => format!("{other:?}"),
        }
    }
}

pub(crate) fn same_row_membership(previous: &crate::State, next: &crate::State) -> bool {
    previous.phase == next.phase
        && (previous.items.is_empty() == next.items.is_empty())
        && (previous.undo_available && previous.report.is_none())
            == (next.undo_available && next.report.is_none())
        && (next.phase != crate::Phase::Cleaned || previous.report == next.report)
        && previous.items.len() == next.items.len()
        && previous.items.iter().zip(&next.items).all(|(a, b)| {
            a.id == b.id && a.rule == b.rule && a.path == b.path && a.category == b.category
        })
}

/// Rebuilt on snapshots/expansion, never while the list is merely scrolling.
#[cfg(test)]
pub(crate) fn content_rows(
    state: &crate::State,
    category: rdisk_model::Category,
    excluded: Option<&BTreeSet<String>>,
    completed_open: bool,
) -> Vec<ContentRow> {
    filtered_content_rows(state, category, excluded, completed_open, None)
}

pub(crate) fn filtered_content_rows(
    state: &crate::State,
    category: rdisk_model::Category,
    excluded: Option<&BTreeSet<String>>,
    completed_open: bool,
    filter: Option<&BTreeSet<String>>,
) -> Vec<ContentRow> {
    if state.phase == crate::Phase::Cleaned && filter.is_none() {
        let Some(report) = &state.report else {
            return Vec::new();
        };
        let mut rows: Vec<_> = (0..report.skipped.len()).map(ContentRow::Skipped).collect();
        if !report.restored {
            if report.freed.0 > 0 {
                rows.push(ContentRow::Freed);
            }
            if report.trashed.0 > 0 {
                rows.push(ContentRow::Trashed);
            }
        }
        if !report.completed.is_empty() {
            rows.push(ContentRow::Completed);
            if completed_open {
                rows.extend((0..report.completed.len()).map(ContentRow::CompletedPath));
            }
        }
        return rows;
    }
    let mut rows = Vec::new();
    if state.undo_available && state.report.is_none() {
        rows.push(ContentRow::PreviousUndo);
    }
    let positions: BTreeMap<_, _> = state
        .items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            filter.map_or(item.category == category, |ids| ids.contains(&item.id))
                && !excluded.is_some_and(|ids| ids.contains(&item.id))
        })
        .map(|(index, item)| (item.id.as_str(), index))
        .collect();
    let items: Vec<_> = positions
        .values()
        .map(|index| &state.items[*index])
        .collect();
    rows.extend(project_rows(&items).into_iter().map(|group| {
        ContentRow::Item(
            group
                .items
                .iter()
                .map(|item| positions[item.id.as_str()])
                .collect(),
        )
    }));
    if items.is_empty() {
        rows.push(ContentRow::Empty);
    }
    rows
}

#[derive(Clone, Copy, Default)]
pub(crate) struct CategoryTotal {
    pub bytes: u64,
    pub selected_bytes: u64,
    pub found_bytes: u64,
    pub eligible: usize,
    pub selected: usize,
}

pub(crate) fn category_totals(
    state: &crate::State,
    excluded: Option<&BTreeSet<String>>,
) -> [CategoryTotal; 7] {
    use rdisk_model::Category;
    let mut totals = [CategoryTotal::default(); 7];
    for item in &state.items {
        if !excluded.is_some_and(|ids| ids.contains(&item.id)) {
            let index = Category::ALL
                .iter()
                .position(|category| *category == item.category)
                .expect("all categories are accounted for");
            let total = &mut totals[index];
            total.bytes = total.bytes.saturating_add(item.bytes.0);
            if item.cleanable() {
                total.eligible += 1;
                total.found_bytes = total.found_bytes.saturating_add(item.bytes.0);
                if state.selection.0.contains(&item.id) {
                    total.selected += 1;
                    total.selected_bytes = total.selected_bytes.saturating_add(item.bytes.0);
                }
            }
        }
    }
    totals
}

pub(crate) fn review_groups(plan: &rdisk_model::CleanPlan) -> [ItemRow<'_>; 2] {
    let (trash, tools) = plan
        .items
        .iter()
        .partition(|item| matches!(item.action, rdisk_model::CleanAction::Trash));
    [ItemRow { items: trash }, ItemRow { items: tools }]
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

pub(crate) fn age(activity: u64, now: u64) -> String {
    let days = now.saturating_sub(activity) / 86_400;
    let (count, unit) = if days >= 365 {
        (days / 365, "year")
    } else if days >= 30 {
        (days / 30, "month")
    } else {
        (days, "day")
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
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
        assert_eq!(age(0, 400 * 86_400), "1 year");
    }

    #[test]
    fn cleanup_rows_omit_empty_totals() {
        let state = crate::State {
            phase: crate::Phase::Cleaned,
            report: Some(rdisk_model::CleanReport {
                trashed: Bytes(100),
                ..Default::default()
            }),
            ..Default::default()
        };
        let rows = content_rows(&state, Category::Developer, None, false);
        assert_eq!(rows, vec![ContentRow::Trashed]);
    }

    #[test]
    fn reference_summary_keeps_readable_sizes() {
        assert_eq!(space_label(Bytes(1_250_000_000)), "1.3 GB");
        assert_eq!(space_label(Bytes(800_000_000)), "0.80 GB");
        assert_eq!(space_label(Bytes(420_000_000)), "0.42 GB");
        assert_eq!(space_label(Bytes(2_000_000_000_000)), "2 TB");
        assert_eq!(space_label(Bytes(1_100_000_000_000)), "1.1 TB");
        assert_eq!(space_label(Bytes(1024)), "1.0 KB");
    }
}
