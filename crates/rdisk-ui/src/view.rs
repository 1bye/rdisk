//! Compact native layout, selection controls, and exact-plan confirmation.

mod map;
mod navigation;

use crate::glyph::{Glyph, glyph, spinner};
use crate::icon_cache::IconCache;
use crate::matrix::{self, Band, dots};
use crate::motion;
use crate::presentation::{
    CategoryTotal, ContentRow, ItemRow, age, category_totals, review_groups, space_label,
};
use crate::{ConnectStep, Host, Intent, Phase, State, Theme};
use rake::gpui::{
    self, AnimationExt, AppContext, Context, EventEmitter, FontWeight, Image, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    prelude::FluentBuilder, px,
};
use rdisk_model::{Bytes, Category, CleanAction, CleanPlan, ScanMode, Tool, Volume};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

const ITEM_HEIGHT: f32 = 36.;
const MATRIX_ROWS: usize = 8;
const MATRIX_PADDING: f32 = 24.;

type DiskKey = (String, PathBuf);

#[derive(Clone, Copy)]
struct ScanSummary {
    finished: SystemTime,
    found: u64,
    selected: u64,
}

/// A state-driven, single-window disk cleaner with retained expansion and focus state.
pub struct DiskView {
    state: State,
    selection_revision: u64,
    pending_selection: BTreeMap<String, (u64, bool)>,
    category: Category,
    map_view: map::MapView,
    item_filter: Option<BTreeSet<String>>,
    totals: [CategoryTotal; 7],
    expanded_item: Option<String>,
    excluded: BTreeMap<DiskKey, BTreeSet<String>>,
    summaries: BTreeMap<DiskKey, ScanSummary>,
    access_notices: BTreeMap<DiskKey, (String, Option<usize>)>,
    home: bool,
    disk_menu: bool,
    disk_menu_closing: bool,
    completed_open: bool,
    connecting_closing: bool,
    connect_attempts: u32,
    closing_plan: Option<CleanPlan>,
    plan_collapsing: BTreeSet<usize>,
    collapsing_item: Option<String>,
    leaving_hosts: Vec<(String, Host)>,
    arriving_hosts: BTreeSet<String>,
    seen_hosts: BTreeSet<String>,
    map_slide_x: f32,
    eased_bands: [f64; 6],
    band_target: [f64; 6],
    band_animation: Option<gpui::Task<()>>,
    matrix_columns: usize,
    window_visibility: Option<gpui::Subscription>,
    window_visible: bool,
    back_focus: gpui::FocusHandle,
    disk_menu_focus: gpui::FocusHandle,
    home_disk_focus: BTreeMap<DiskKey, gpui::FocusHandle>,
    connecting: bool,
    connect_sent: Option<String>,
    host_input: String,
    host_focus: gpui::FocusHandle,
    add_host_focus: gpui::FocusHandle,
    host_cancel_focus: gpui::FocusHandle,
    host_connect_focus: gpui::FocusHandle,
    file_icons: IconCache,
    rows: Vec<VirtualRow>,
    list: gpui::ListState,
    list_width: gpui::Pixels,
    list_focus: gpui::FocusHandle,
    pending_icons: BTreeSet<String>,
    icons_queued: bool,
    #[cfg(test)]
    rendered_rows: BTreeSet<usize>,
    #[cfg(test)]
    row_rebuilds: usize,
    clean_focus: gpui::FocusHandle,
    sheet_focus: [gpui::FocusHandle; 4],
    sheet_plan: Option<String>,
    plan_groups: BTreeSet<usize>,
}

struct VirtualRow {
    key: String,
    kind: ContentRow,
    focus: gpui::FocusHandle,
}

impl EventEmitter<Intent> for DiskView {}

impl DiskView {
    /// Creates a view without touching the filesystem or starting any services.
    pub fn new(state: State, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            selection_revision: state.selection_revision,
            state,
            pending_selection: BTreeMap::new(),
            category: Category::Developer,
            map_view: map::MapView::new(cx),
            item_filter: None,
            totals: [CategoryTotal::default(); 7],
            expanded_item: None,
            excluded: BTreeMap::new(),
            summaries: BTreeMap::new(),
            access_notices: BTreeMap::new(),
            home: true,
            disk_menu: false,
            disk_menu_closing: false,
            completed_open: false,
            connecting_closing: false,
            connect_attempts: 0,
            closing_plan: None,
            plan_collapsing: BTreeSet::new(),
            collapsing_item: None,
            leaving_hosts: Vec::new(),
            arriving_hosts: BTreeSet::new(),
            seen_hosts: BTreeSet::new(),
            map_slide_x: 0.,
            eased_bands: [0.; 6],
            band_target: [0.; 6],
            band_animation: None,
            matrix_columns: 0,
            window_visibility: None,
            window_visible: true,
            back_focus: cx.focus_handle(),
            disk_menu_focus: cx.focus_handle(),
            home_disk_focus: BTreeMap::new(),
            connecting: false,
            connect_sent: None,
            host_input: String::new(),
            host_focus: cx.focus_handle(),
            add_host_focus: cx.focus_handle(),
            host_cancel_focus: cx.focus_handle(),
            host_connect_focus: cx.focus_handle(),
            file_icons: IconCache::default(),
            rows: Vec::new(),
            list: gpui::ListState::new(0, gpui::ListAlignment::Top, px(56.)),
            list_width: px(0.),
            list_focus: cx.focus_handle().tab_stop(true),
            pending_icons: BTreeSet::new(),
            icons_queued: false,
            #[cfg(test)]
            rendered_rows: BTreeSet::new(),
            #[cfg(test)]
            row_rebuilds: 0,
            clean_focus: cx.focus_handle(),
            sheet_focus: std::array::from_fn(|_| cx.focus_handle()),
            sheet_plan: None,
            plan_groups: BTreeSet::from([1]),
        };
        view.update_disk_focus(cx);
        view.update_totals();
        view.eased_bands = view.band_bytes().map(|bytes| bytes as f64);
        view.band_target = view.eased_bands;
        view.remember_disk();
        if view.state.phase != Phase::Scanning {
            view.rebuild_rows(true, cx);
        }
        view
    }

    /// Replaces the presentation snapshot; expansion survives streaming size updates.
    pub fn set_state(&mut self, mut state: State, cx: &mut Context<Self>) {
        let new_root = self.state.host != state.host || self.state.root != state.root;
        if new_root {
            self.pending_selection.clear();
        } else {
            self.pending_selection
                .retain(|_, (revision, _)| *revision > state.selection_revision);
            if !self.pending_selection.is_empty() {
                for item in state.items.iter().filter(|item| item.cleanable()) {
                    if let Some((_, on)) = self.pending_selection.get(&item.id) {
                        if *on {
                            state.selection.0.insert(item.id.clone());
                        } else {
                            state.selection.0.remove(&item.id);
                        }
                    }
                }
            }
        }
        let reveal_skips = state.phase == Phase::Cleaned
            && state.report.as_ref().is_some_and(|report| {
                !report.skipped.is_empty()
                    && (self.state.phase != Phase::Cleaned
                        || self.state.report.as_ref() != Some(report))
            });
        let reset = new_root || reveal_skips;
        let scanning = state.phase == Phase::Scanning;
        let same_membership =
            !scanning && !reset && crate::presentation::same_row_membership(&self.state, &state);
        if self.map_view.has_marks()
            && (self.state.selection != state.selection
                || (!same_membership
                    && (self.state.items.len() != state.items.len()
                        || self
                            .state
                            .items
                            .iter()
                            .zip(&state.items)
                            .any(|(a, b)| a.id != b.id || a.path != b.path))))
        {
            self.map_view.invalidate_marks();
        }
        if new_root {
            self.map_view.reset_paths();
            self.item_filter = None;
            self.category = Category::Developer;
            self.expanded_item = None;
        }
        if reset || state.phase != self.state.phase && state.phase == Phase::Cleaned {
            self.completed_open = false;
        }
        let inventory_changed = self
            .state
            .hosts
            .iter()
            .map(|(id, host)| (id, &host.volumes))
            .ne(state.hosts.iter().map(|(id, host)| (id, &host.volumes)));
        let removed_hosts: Vec<(String, Host)> = self
            .state
            .hosts
            .iter()
            .filter(|(id, _)| !state.hosts.contains_key(*id))
            .map(|(id, host)| (id.clone(), host.clone()))
            .collect();
        if self.state.plan.is_some() && state.plan.is_none() && !cx.reduce_motion() {
            // Recipe 06: retain the dismissed plan sheet for a QUICK close.
            self.closing_plan = self.state.plan.take();
            self.close_after(motion::QUICK, cx, |this, _| {
                if this.state.plan.is_none() {
                    this.closing_plan = None;
                }
            });
        }
        for (id, _) in &removed_hosts {
            self.seen_hosts.remove(id);
            self.arriving_hosts.remove(id);
        }
        if self.state.map.as_ref().is_some_and(|map| {
            state
                .map
                .as_ref()
                .is_none_or(|next| !Arc::ptr_eq(map, next))
        }) {
            let old_map = self.state.map.take();
            // Releasing the final snapshot reference can free the entire map tree.
            cx.background_executor()
                .spawn(async move { drop(old_map) })
                .detach();
        }
        self.state = state;
        if !cx.reduce_motion() && !removed_hosts.is_empty() {
            // Recipe 21: keep the vanished host group mounted for a GROW collapse.
            self.leaving_hosts.extend(removed_hosts);
            self.close_after(motion::GROW, cx, |this, _| this.leaving_hosts.clear());
        }
        let added: Vec<String> = self
            .state
            .hosts
            .keys()
            .filter(|id| !self.arriving_hosts.contains(*id) && !self.seen_hosts.contains(*id))
            .cloned()
            .collect();
        if !cx.reduce_motion() && !added.is_empty() {
            self.seen_hosts.extend(added.iter().cloned());
            self.arriving_hosts.extend(added);
            self.close_after(motion::GROW, cx, |this, _| {
                this.arriving_hosts.clear();
            });
        } else {
            self.seen_hosts.extend(added);
        }
        if inventory_changed {
            self.update_disk_focus(cx);
        }
        self.update_totals();
        self.remember_disk();
        if !self.file_icons.is_empty() && !same_membership {
            let ids = if new_root {
                BTreeSet::new()
            } else {
                self.state
                    .items
                    .iter()
                    .map(|item| item.id.as_str())
                    .collect()
            };
            for icon in self.file_icons.retain(&ids) {
                icon.remove_asset(cx);
            }
        }
        if scanning {
            if reset {
                self.clear_rows();
            }
        } else if !same_membership
            || !self
                .rows
                .windows(2)
                .all(|pair| pair[0].kind.is_ordered_before(&pair[1].kind, &self.state))
        {
            self.rebuild_rows(reset, cx);
        }
        self.ease_bands(cx);
        cx.notify();
    }

    /// Admits an icon lookup only for a current local item that is not cached.
    pub fn icon_path(&self, id: &str) -> Option<std::path::PathBuf> {
        if self.state.host != "local" || self.file_icons.contains(id) {
            return None;
        }
        self.state
            .items
            .iter()
            .find(|item| item.id == id)
            .map(|item| item.path.clone())
    }

    /// Retains a small native icon or a failed-lookup marker; evicts unused GPU assets.
    pub fn set_icon(&mut self, id: String, icon: Option<Arc<Image>>, cx: &mut Context<Self>) {
        for old in self.file_icons.insert(id, icon) {
            old.remove_asset(cx);
        }
    }

    /// Runs `finish` once after `duration`, used to drop retained closing
    /// state. Callers that need instant exits gate on reduce motion first.
    fn close_after(
        &mut self,
        duration: std::time::Duration,
        cx: &mut Context<Self>,
        finish: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(duration).await;
            this.update(cx, |this, cx| {
                finish(this, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Recipe 03: the disk switcher keeps its panel mounted for a QUICK close.
    fn close_disk_menu(&mut self, cx: &mut Context<Self>) {
        if self.disk_menu_closing || !self.disk_menu {
            return;
        }
        if cx.reduce_motion() {
            self.disk_menu = false;
            return;
        }
        self.disk_menu_closing = true;
        self.close_after(motion::SNAP, cx, |this, _| {
            this.disk_menu = false;
            this.disk_menu_closing = false;
        });
    }

    /// Current matrix band byte counts, in render order.
    fn band_bytes(&self) -> [u64; 6] {
        let (chosen, found) = self.cleaned_totals();
        let scan = self.state.phase == Phase::Scanning;
        let report = self
            .state
            .report
            .as_ref()
            .filter(|r| self.state.phase == Phase::Cleaned && !r.restored);
        let (freed, trashed) = report.map_or((0, 0), |r| (r.freed.0, r.trashed.0));
        let occupied = if report.is_some() || scan {
            found
        } else {
            found.saturating_sub(chosen)
        };
        let (capacity, free) = self
            .volume()
            .map_or((0, 0), |v| (v.capacity.0, v.free.0.min(v.capacity.0)));
        let selected = if scan || report.is_some() { 0 } else { chosen };
        let measured = selected
            .saturating_add(occupied)
            .saturating_add(freed)
            .saturating_add(trashed);
        let other = capacity.saturating_sub(free).saturating_sub(measured);
        [freed, trashed, selected, occupied, other, free]
    }

    fn matrix_visible(&self) -> bool {
        self.window_visible && !self.home && !self.map_view.active
    }

    fn matrix_signature(&self, bands: [f64; 6]) -> ([usize; 6], Option<usize>) {
        let bands = bands.map(|bytes| bytes.round() as u64);
        let total = bands.into_iter().fold(0u64, u64::saturating_add);
        let measured = bands[..4].iter().copied().fold(0u64, u64::saturating_add);
        let capacity = self.volume().map_or(0, |volume| volume.capacity.0);
        let mut end = 0u64;
        let ends = if capacity == 0 {
            [0; 6]
        } else {
            bands.map(|bytes| {
                end = end.saturating_add(bytes);
                matrix::band_end(end, total, self.matrix_columns * MATRIX_ROWS)
            })
        };
        let head = (self.state.phase == Phase::Scanning)
            .then(|| matrix::head_column(scan_progress(measured, capacity), self.matrix_columns));
        (ends, head)
    }

    fn snap_bands(&mut self) {
        self.band_animation = None;
        self.eased_bands = self.band_target;
    }

    fn ease_bands(&mut self, cx: &mut Context<Self>) {
        let target = self.band_bytes().map(|bytes| bytes as f64);
        if cx.reduce_motion()
            || !self.matrix_visible()
            || self.matrix_signature(target) == self.matrix_signature(self.eased_bands)
        {
            self.band_target = target;
            self.snap_bands();
            return;
        }
        if target == self.band_target {
            return;
        }

        self.band_target = target;
        let start = self.eased_bands;
        self.band_animation = Some(cx.spawn(async move |view, cx| {
            for step in 1..=6 {
                cx.background_executor().timer(motion::BAND).await;
                let finished = view
                    .update(cx, |view, cx| {
                        let previous = view.matrix_signature(view.eased_bands);
                        let finish = step == 6 || !view.matrix_visible() || cx.reduce_motion();
                        let progress = 1. - 0.6_f64.powi(step);
                        view.eased_bands = if finish {
                            target
                        } else {
                            std::array::from_fn(|i| start[i] + (target[i] - start[i]) * progress)
                        };
                        let current = view.matrix_signature(view.eased_bands);
                        let finish = finish || current == view.matrix_signature(target);
                        if finish {
                            view.snap_bands();
                        }
                        if current != previous && view.matrix_visible() {
                            cx.notify();
                        }
                        finish
                    })
                    .unwrap_or(true);
                if finished {
                    break;
                }
            }
        }));
    }

    fn clear_rows(&mut self) {
        let count = self.rows.len();
        self.rows.clear();
        self.list.splice_focusable(0..count, std::iter::empty());
        self.list.scroll_to(gpui::ListOffset::default());
    }

    fn rebuild_rows(&mut self, reset: bool, cx: &mut Context<Self>) {
        #[cfg(test)]
        {
            self.row_rebuilds += 1;
        }
        let top = self.list.logical_scroll_top();
        let anchor = (!reset)
            .then(|| self.rows.get(top.item_ix).map(|row| row.key.clone()))
            .flatten();
        let old_count = self.rows.len();
        let entries: Vec<_> = crate::presentation::filtered_content_rows(
            &self.state,
            self.category,
            self.excluded.get(&self.disk_key()),
            self.completed_open,
            self.item_filter.as_ref(),
        )
        .into_iter()
        .map(|kind| {
            let key = kind.key(&self.state);
            (key, kind)
        })
        .collect();
        let prefix = self
            .rows
            .iter()
            .zip(&entries)
            .take_while(|(old, (key, _))| old.key == *key)
            .count();
        let suffix = self.rows[prefix..]
            .iter()
            .rev()
            .zip(entries[prefix..].iter().rev())
            .take_while(|(old, (key, _))| old.key == *key)
            .count();
        let mut old: BTreeMap<_, _> = self
            .rows
            .drain(..)
            .map(|row| (row.key, row.focus))
            .collect();
        self.rows = entries
            .into_iter()
            .map(|(key, kind)| {
                let focus = old.remove(&key).unwrap_or_else(|| cx.focus_handle());
                VirtualRow { key, kind, focus }
            })
            .collect();
        if !reset && prefix == old_count && prefix == self.rows.len() {
            return;
        }
        self.list.splice_focusable(
            prefix..old_count - suffix,
            self.rows[prefix..self.rows.len() - suffix]
                .iter()
                .map(|row| Some(row.focus.clone())),
        );
        self.list = self.list.clone().with_uniform_item_height(px(ITEM_HEIGHT));
        let index = anchor.and_then(|key| self.rows.iter().position(|row| row.key == key));
        self.list.scroll_to(gpui::ListOffset {
            item_ix: index.unwrap_or(0),
            offset_in_item: if index.is_some() {
                top.offset_in_item
            } else {
                px(0.)
            },
        });
    }

    fn disk_key(&self) -> DiskKey {
        (self.state.host.clone(), self.state.root.clone())
    }

    fn volume(&self) -> Option<&Volume> {
        self.state
            .hosts
            .get(&self.state.host)?
            .volumes
            .iter()
            .filter(|volume| self.state.root.starts_with(&volume.mount))
            .max_by_key(|volume| volume.mount.components().count())
    }

    fn update_totals(&mut self) {
        self.totals = category_totals(&self.state, self.excluded.get(&self.disk_key()));
    }

    fn toggle_selection(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() || !self.state.can_select() {
            return;
        }
        let on = ids.iter().any(|id| !self.state.selection.0.contains(id));
        self.selection_revision += 1;
        let revision = self.selection_revision;
        for id in &ids {
            self.pending_selection.insert(id.clone(), (revision, on));
            if on {
                self.state.selection.0.insert(id.clone());
            } else {
                self.state.selection.0.remove(id);
            }
        }
        let (host, root) = self.disk_key();
        self.map_view.invalidate_marks();
        self.update_totals();
        self.remember_disk();
        self.ease_bands(cx);
        cx.emit(Intent::Select {
            host,
            root,
            revision,
            ids,
            on,
        });
        cx.notify();
    }

    fn remember_disk(&mut self) {
        let key = self.disk_key();
        if let Some(finished) = self.state.scan_finished_at
            && matches!(self.state.phase, Phase::Ready | Phase::Cleaned)
        {
            let (selected, found) = self.cleaned_totals();
            self.summaries.insert(
                key.clone(),
                ScanSummary {
                    finished,
                    found,
                    selected,
                },
            );
        }
        let map_protected = self
            .state
            .map_warnings
            .iter()
            .filter(|warning| permission_reason(&warning.reason))
            .count();
        if self.state.host == "local" && (self.state.needs_disk_access || map_protected > 0) {
            let count = self
                .state
                .warnings
                .iter()
                .filter(|warning| permission_reason(&warning.reason))
                .count();
            self.access_notices.insert(
                key,
                (
                    self.state.disk_name.clone(),
                    (count.max(map_protected) > 0
                        && self.state.warnings.len().max(self.state.map_warnings.len()) < 100)
                        .then_some(count.max(map_protected)),
                ),
            );
        } else if self.state.phase == Phase::Ready {
            self.access_notices.remove(&key);
        }
    }

    fn cleaned_totals(&self) -> (u64, u64) {
        self.totals
            .iter()
            .fold((0u64, 0u64), |(selected, found), total| {
                (
                    selected.saturating_add(total.selected_bytes),
                    found.saturating_add(total.found_bytes),
                )
            })
    }

    fn total_for(&self, category: Category) -> CategoryTotal {
        self.totals[Category::ALL
            .iter()
            .position(|entry| *entry == category)
            .expect("known category")]
    }

    fn activate_category(&mut self, category: Category, cx: &mut Context<Self>) {
        if self.category != category || self.item_filter.take().is_some() {
            self.item_filter = None;
            self.category = category;
            self.expanded_item = None;
            self.rebuild_rows(true, cx);
            cx.notify();
        }
    }

    fn toggle_item(&mut self, id: &str, index: usize, cx: &mut Context<Self>) {
        let previous = self.expanded_item.take();
        if previous.as_deref() == Some(id) {
            self.collapse_item(id, cx);
        } else {
            if let Some(previous) = &previous {
                self.collapse_item(previous, cx);
            }
            self.expanded_item = Some(id.to_owned());
            self.list.remeasure_items(index..index + 1);
        }
        if let Some(previous) = previous
            && let Some(index) = self
                .rows
                .iter()
                .position(|row| row.key.strip_prefix("item-") == Some(&previous))
        {
            self.list.remeasure_items(index..index + 1);
        }
        cx.notify();
    }

    fn exclude_items(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) {
        if self.state.busy() || self.state.plan.is_some() {
            return;
        }
        self.excluded
            .entry(self.disk_key())
            .or_default()
            .extend(ids.iter().cloned());
        self.expanded_item = None;
        self.map_view.invalidate_marks();
        self.update_totals();
        self.remember_disk();
        self.ease_bands(cx);
        self.rebuild_rows(false, cx);
        self.list_focus.focus(window, cx);
        cx.notify();
    }

    fn dismiss_host_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.connecting_closing {
            return;
        }
        self.connect_sent = None;
        self.add_host_focus.focus(window, cx);
        if self.connecting && !self.connecting_closing && !cx.reduce_motion() {
            // Recipe 06: retain the dialog for a QUICK close, then drop it.
            self.connecting_closing = true;
            self.close_after(motion::QUICK, cx, |this, _| {
                this.connecting = false;
                this.connecting_closing = false;
            });
        } else {
            self.connecting = false;
            self.connecting_closing = false;
        }
        cx.notify();
    }

    fn connect_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.connecting
            || self.connecting_closing
            || self.host_input.is_empty()
            || self.state.busy()
            || self.connect_progress().is_some_and(|c| c.error.is_none())
        {
            return;
        }
        self.connect_attempts += 1;
        self.connect_sent = Some(self.host_input.clone());
        cx.emit(Intent::Connect(self.host_input.clone()));
        self.host_cancel_focus.focus(window, cx);
        cx.notify();
    }

    /// Keeps an expanded item's details mounted while they collapse (recipe 21).
    fn collapse_item(&mut self, id: &str, cx: &mut Context<Self>) {
        if cx.reduce_motion() {
            return;
        }
        let id = id.to_owned();
        self.collapsing_item = Some(id.clone());
        self.close_after(motion::GROW, cx, move |this, _| {
            if this.collapsing_item.as_deref() == Some(&id) {
                this.collapsing_item = None;
            }
        });
    }

    /// Keeps a plan group's rows mounted while they collapse (recipe 21).
    fn collapse_plan_group(&mut self, index: usize, cx: &mut Context<Self>) {
        if cx.reduce_motion() || !self.plan_collapsing.insert(index) {
            return;
        }
        self.close_after(motion::GROW, cx, move |this, _| {
            this.plan_collapsing.remove(&index);
        });
    }

    fn connect_progress(&self) -> Option<crate::Connecting> {
        let host = self.connect_sent.as_ref()?;
        Some(
            self.state
                .connect
                .clone()
                .filter(|c| &c.host == host)
                .unwrap_or(crate::Connecting {
                    host: host.clone(),
                    step: ConnectStep::Connecting,
                    agent_bytes: None,
                    error: None,
                }),
        )
    }

    fn host_dialog(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let field_focused = self.host_focus.is_focused(window);
        let progress = self.connect_progress();
        let error = progress.as_ref().and_then(|c| c.error.clone());
        let failed = error.is_some();
        let running = progress.is_some() && !failed;
        let can_connect = !self.host_input.is_empty() && !self.state.busy() && !running;
        let steps = progress.as_ref().map(|c| {
            let installing = c.step == ConnectStep::Installing || c.agent_bytes.is_some();
            let size = c.agent_bytes.map(|bytes| space_label(Bytes(bytes)));
            [
                (ConnectStep::Connecting, if c.step > ConnectStep::Connecting || installing {format!("Connected to {}", c.host)} else {format!("Connecting to {}", c.host)}, None),
                (ConnectStep::Installing, if installing {"Installing rdisk agent".to_owned()} else {"Starting rdisk agent".to_owned()}, size),
                (ConnectStep::Listing, "Listing disks".to_owned(), None),
            ]
            .into_iter()
            .enumerate()
            .map(|(ix, (step, label, detail))| {
                let now = if c.step == ConnectStep::Connecting && installing {ConnectStep::Installing} else {c.step};
                let state = if now > step || (step == ConnectStep::Installing && now == ConnectStep::Listing) {2} else if now == step {1} else {0};
                let failed = state == 1 && c.error.is_some();
                // The check fades in when the spinner leaves.
                let icon = if state==1 && !failed {
                    spinner("step-spinner", 14.,1.5,theme.ink,theme.faint, window.is_visible() && !self.connecting_closing)
                } else {
                    let mark = rake::view! {
                        <div style={move |s|s.w(px(14.)).h(px(14.)).flex_shrink_0().rounded(px(7.)).items_center().justify_center()
                            .when(state==2,|s|s.bg(theme.ink))
                            .when(failed,|s|s.border(px(1.5)).border_color(theme.notice_ink))
                            .when(state==0,|s|s.border_1().border_color(theme.faint))}>
                            if state==2 {{glyph(Glyph::Check,9.,theme.surface)}}
                        </div>
                    };
                    if state == 2 {
                        motion::fade_in(mark, format!("step-check-{ix}"), motion::FAST).into_any_element()
                    } else {
                        mark.into_any_element()
                    }
                };
                // Recipe 04: the step label swaps when its text changes.
                let label_id = format!("step-label-{ix}-{label}");
                let label = motion::swap_in(
                    rake::view! {
                        <p class="flex-1" style={move |s|s.text_size(px(12.5)).text_color(match state {2=>theme.secondary,1=>theme.ink,_=>theme.muted})}>{label}</p>
                    },
                    label_id,
                );
                rake::view! {
                    <div class="flex-row items-center" style={|s|s.h(px(26.)).gap(px(10.))}>
                        {icon}
                        {label}
                        if let Some(detail)=detail.filter(|_|state==1) {
                            <p style={|s|s.font_family("Geist Mono").text_size(px(11.5)).text_color(theme.muted)}>{detail}</p>
                        }
                    </div>
                }.into_any_element()
            })
            .collect::<Vec<_>>()
        });
        let query = self.host_input.to_ascii_lowercase();
        let suggestions = self
            .state
            .suggested_hosts
            .iter()
            .filter(|host| !self.state.hosts.contains_key(&host.alias))
            .filter(|host| {
                query.is_empty()
                    || host.alias.to_ascii_lowercase().contains(&query)
                    || host.detail.to_ascii_lowercase().contains(&query)
            })
            .take(5)
            .map(|host| {
                let alias = host.alias.clone();
                rake::view! {
                    <button id={SharedString::from(format!("suggest-{}",host.alias))} aria-label={format!("Connect to {}",host.alias)}
                        class="flex-row items-center w-full" disabled={self.connecting_closing}
                        style={|s|s.h(px(34.)).px(px(10.)).gap(px(10.)).justify_start().rounded(px(8.)).font_family("Geist Mono").text_size(px(12.5)).hover(|s|s.bg(theme.chip))}
                        on:click={cx.listener(move |this,_,window,cx|{
                            this.host_input=alias.clone();
                            this.connect_sent=None;
                            this.connect_host(window,cx);
                        })}>
                        <p style={|s|s.text_color(theme.ink)}>{host.alias.clone()}</p>
                        <p ellipsis class="flex-1 min-w-0" style={|s|s.text_size(px(11.5)).text_color(theme.muted)}>{host.detail.clone()}</p>
                        {glyph(Glyph::Arrow,12.,theme.faint)}
                    </button>
                }.into_any_element()
            })
            .collect::<Vec<_>>();
        // Recipe 12: the field shakes when a connect attempt fails.
        let field = rake::view! {
            <button id="ssh-host" focus={&self.host_focus} aria-label="SSH host" role={gpui::accesskit::Role::TextInput}
                style={move |s|s.w_full().h(px(40.)).px(px(12.)).gap(px(8.)).flex_row().items_center().justify_start().rounded(px(9.)).bg(theme.surface)
                    .border_1().border_color(if failed {theme.notice_ink} else if field_focused {theme.secondary} else {theme.control_border})
                    .when(field_focused && !failed,|s|s.shadow(vec![gpui::BoxShadow {inset:false,color:gpui::Hsla::from(theme.ink.opacity(0.08)),offset:gpui::point(px(0.),px(0.)),blur_radius:px(0.),spread_radius:px(3.)}]))
                    .font_family("Geist Mono").text_size(px(13.)).aria_value(self.host_input.clone())}
                on:key-down={cx.listener(|this,event:&gpui::KeyDownEvent,window,cx| {
                    if this.connect_progress().is_some_and(|c|c.error.is_none()) {return;}
                    if this.connect_progress().is_some() && event.keystroke.key != "enter" {this.connect_sent=None;}
                    match event.keystroke.key.as_str() {
                        "backspace"=>{this.host_input.pop();},
                        "enter"=>this.connect_host(window,cx),
                        "v" if event.keystroke.modifiers.secondary(cx)=>{if let Some(text)=cx.read_from_clipboard().and_then(|i|i.text()) {this.host_input=text.trim().chars().filter(|c|c.is_ascii_alphanumeric()||"._-@:[]".contains(*c)).take(255).collect();}},
                        _ if !event.keystroke.modifiers.platform && !event.keystroke.modifiers.control && this.host_input.len()<255 && event.keystroke.key_char.as_deref().unwrap_or(&event.keystroke.key).len()==1=>{let key=event.keystroke.key_char.as_deref().unwrap_or(&event.keystroke.key);if key.bytes().all(|b|b.is_ascii_alphanumeric()||b"._-@:[]".contains(&b)) {this.host_input.push_str(key);}},
                        _=>return,
                    }
                    window.prevent_default();cx.stop_propagation();cx.notify();
                })}>
                <p style={|s|s.text_color(theme.muted)}>"ssh"</p>
                <div class="flex-row items-center min-w-0">
                    if !self.host_input.is_empty() {
                        <p ellipsis class="min-w-0">{self.host_input.clone()}</p>
                    }
                    if field_focused && !running {
                        <div style={|s|s.w(px(1.)).h(px(16.)).flex_shrink_0().bg(theme.ink)}/>
                    }
                    if self.host_input.is_empty() {
                        <p style={|s|s.text_color(theme.faint)}>"user@host"</p>
                    }
                </div>
            </button>
        };
        let field = if failed {
            motion::shake(field, format!("host-field-{}", self.connect_attempts)).into_any_element()
        } else {
            field.into_any_element()
        };
        // Recipe 21: the step list grows in when connection progress appears.
        let steps_h = steps
            .as_ref()
            .map_or(0., |rows| rows.len() as f32 * 28. + 18.);
        // Recipe 12: the amber note fades and rises in.
        let notice = error.map(|error| {
            motion::enter(
                rake::view! {
                    <div role={gpui::accesskit::Role::Status} class="flex-row" style={|s|s.mt(px(12.)).p(px(12.)).gap(px(8.)).rounded(px(9.)).bg(theme.notice_surface).items_start()}>
                        {glyph(Glyph::Warning,13.,theme.notice_ink)}
                        <p wrap class="flex-1 min-w-0" style={|s|s.text_size(px(12.5))}>{error.lines().next().unwrap_or_default()}</p>
                    </div>
                },
                format!("host-notice-{}", self.connect_attempts),
                motion::QUICK,
                motion::PX_4,
            )
        });
        let dialog = rake::view! {
            <section id="add-host-dialog" role={gpui::accesskit::Role::Dialog} aria-label="Add SSH host"
                style={|s|s.w_full().pt(px(22.)).px(px(24.)).pb(px(20.)).rounded(px(16.)).border_1().border_color(theme.control_border).bg(theme.inset).text_color(theme.ink).shadow_lg()}>
                <p style={|s|s.text_size(px(16.)).font_weight(FontWeight::MEDIUM).pb(px(16.))}>"Add SSH host"</p>
                {field}
                if let Some(steps)=steps {
                    {motion::grow(gpui::div().flex().flex_col().gap(px(2.)).pt(px(16.)).px(px(2.)).children(steps), "connect-steps", steps_h)}
                }
                if let Some(notice)=notice {
                    {notice}
                }
                if progress.is_none() && suggestions.is_empty() {
                    <p style={|s|s.pt(px(10.)).text_size(px(12.)).text_color(theme.muted)}>"Uses your SSH config and keys."</p>
                }
                if progress.is_none() && !suggestions.is_empty() {
                    <div id="suggested-hosts" role={gpui::accesskit::Role::List} aria-label="Suggested hosts" style={|s|s.pt(px(14.)).gap(px(2.))}>
                        <p style={|s|s.px(px(10.)).pb(px(4.)).text_size(px(11.)).text_color(theme.muted)}>"From ~/.ssh/config"</p>
                        {motion::fade_in(gpui::div().flex().flex_col().gap(px(2.)).children(suggestions),"suggested-list",motion::QUICK)}
                    </div>
                }
                <div class="flex-row items-center justify-end" style={|s|s.pt(px(20.)).gap(px(8.))}>
                    <button id="cancel-add-host" focus={&self.host_cancel_focus} disabled={self.connecting_closing}
                        style={|s|s.h(px(32.)).px(px(14.)).rounded(px(8.)).text_color(theme.secondary).hover(|s|s.text_color(theme.ink)).focus_visible(|s|s.border_1().border_color(theme.focus))}
                        on:click={cx.listener(|this,_,window,cx|this.dismiss_host_dialog(window,cx))}>"Cancel"</button>
                    <button id="connect-ssh" focus={&self.host_connect_focus} disabled={!can_connect || self.connecting_closing}
                        style={move |s|s.h(px(32.)).px(px(14.)).gap(px(8.)).flex_row().items_center().rounded(px(8.))
                            .bg(if can_connect {theme.ink} else {theme.chip}).text_color(if can_connect {theme.surface} else if running {theme.secondary} else {theme.muted})
                            .font_weight(if can_connect {FontWeight::MEDIUM} else {FontWeight::NORMAL}).focus_visible(|s|s.border_2().border_color(theme.focus))}
                        on:click={cx.listener(|this,_,window,cx|this.connect_host(window,cx))}>
                        if running {
                            {spinner("connect-spinner", 12.,1.5,theme.secondary,theme.faint, window.is_visible() && !self.connecting_closing)}
                            "Connecting"
                        } else if failed {
                            "Try again"
                        } else {
                            "Connect"
                        }
                    </button>
                </div>
            </section>
        };
        let dialog = crate::modal::modal(if self.connecting_closing {
            motion::leave(dialog, "add-host-close")
        } else {
            motion::enter(dialog, "add-host-open", motion::OPEN, motion::PX_6)
        });
        let overlay = gpui::div()
            .id("add-host-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim)
            // While closing, the surface ignores input so clicks pass through.
            .when(!self.connecting_closing, |overlay| {
                overlay
                    .occlude()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
            })
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.connecting_closing {
                    return;
                }
                match event.keystroke.key.as_str() {
                    "escape" => this.dismiss_host_dialog(window, cx),
                    "tab" => {
                        let handles = [
                            &this.host_focus,
                            &this.host_cancel_focus,
                            &this.host_connect_focus,
                        ];
                        let count = if this.host_input.is_empty()
                            || this.state.busy()
                            || this.connect_progress().is_some_and(|c| c.error.is_none())
                        {
                            2
                        } else {
                            3
                        };
                        let current = handles[..count]
                            .iter()
                            .position(|focus| focus.is_focused(window))
                            .unwrap_or(0);
                        let next = (current
                            + if event.keystroke.modifiers.shift {
                                count - 1
                            } else {
                                1
                            })
                            % count;
                        handles[next].focus(window, cx);
                    }
                    _ => return,
                }
                window.prevent_default();
                cx.stop_propagation();
            }))
            .child(
                gpui::div()
                    .w(px(420.))
                    .max_w(gpui::relative(0.94))
                    .when(!self.connecting_closing, |s| {
                        s.on_mouse_down_out(cx.listener(
                            |this, event: &gpui::MouseDownEvent, window, cx| {
                                if event.button == gpui::MouseButton::Left {
                                    this.dismiss_host_dialog(window, cx);
                                    cx.stop_propagation();
                                }
                            },
                        ))
                    })
                    .child(dialog),
            );
        if self.connecting_closing {
            motion::fade_out(overlay, "add-host-scrim-close").into_any_element()
        } else {
            motion::fade_in(overlay, "add-host-scrim", motion::FAST).into_any_element()
        }
    }

    fn disk_header(&self, inset: f32, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let ready = self.state.phase == Phase::Ready;
        let busy = self.state.busy();
        let can_deep_scan = !self.state.root.as_os_str().is_empty()
            && !busy
            && ((ready && self.state.scan_mode == ScanMode::Quick)
                || matches!(self.state.phase, Phase::Idle | Phase::Failed));
        let (chosen, _) = self.cleaned_totals();
        let (status, color) = match self.state.phase {
            _ if self.state.map_running => (
                format!("Mapping… {}%", self.state.map_percent),
                theme.secondary,
            ),
            Phase::Ready if self.state.refreshing_scan => {
                ("Updating scan…".to_owned(), theme.muted)
            }
            Phase::Scanning => ("Scanning…".to_owned(), theme.secondary),
            Phase::Cleaning => ("Cleaning…".to_owned(), theme.secondary),
            Phase::Cleaned => {
                if let Some(report) = &self.state.report {
                    if report.restored {
                        (self.state.message.clone(), theme.muted)
                    } else if report.freed.0 > 0 {
                        (
                            format!("{} freed", space_label(report.freed)),
                            theme.success,
                        )
                    } else if report.trashed.0 > 0 {
                        (
                            format!("{} moved to Trash", space_label(report.trashed)),
                            theme.success,
                        )
                    } else {
                        (self.state.message.clone(), theme.muted)
                    }
                } else {
                    (String::new(), theme.muted)
                }
            }
            _ => (
                self.volume()
                    .filter(|v| v.capacity.0 > 0)
                    .map_or_else(String::new, |v| format!("{} free", space_label(v.free))),
                theme.muted,
            ),
        };
        let working = busy;
        let status_el = rake::view! {<p ellipsis class="min-w-0 flex-1" role={gpui::accesskit::Role::Status} style={|s|s.text_size(px(12.5)).text_color(color)}>{status.clone()}</p>};
        let clean_label = gpui::div().child(format!("Clean {}", space_label(Bytes(chosen))));
        rake::view! {
            <header class="flex-row items-center" style={|s|s.gap(px(10.)).h(px(52.)).pl(px(inset)).pr(px(16.)).flex_shrink_0()}>
                <button id="back-home" aria-label="Back to Home" focus={&self.back_focus}
                    style={|s|s.w(px(28.)).h(px(28.)).flex_shrink_0().rounded(px(7.)).bg(theme.fill).hover(|s|s.bg(theme.chip)).focus_visible(|s|s.border_1().border_color(theme.focus))}
                    on:click={cx.listener(|this,_,window,cx|{
                        this.home=true;
                        this.close_disk_menu(cx);
                        if let Some(focus)=this.home_disk_focus.get(&this.disk_key()) {
                            focus.focus(window,cx);
                        } else {
                            this.add_host_focus.focus(window,cx);
                        }
                        cx.notify();
                    })}>{glyph(Glyph::Back,13.,theme.secondary)}</button>
                <button id="disk-menu" aria-label={format!("Switch disk, current disk {}",self.state.disk_name)} aria-expanded={self.disk_menu}
                    focus={&self.disk_menu_focus} disabled={busy || !self.can_switch_disks()}
                    style={|s|s.flex_row().min_w(px(0.)).max_w(px(210.)).gap(px(6.)).h(px(28.)).pl(px(4.)).pr(px(8.)).rounded(px(7.)).hover(|s|s.bg(theme.fill)).focus_visible(|s|s.border_1().border_color(theme.focus))}
                    on:click={cx.listener(|this,_,window,cx|this.open_disk_menu(window,cx))}>
                    <p ellipsis class="min-w-0" style={|s|s.text_color(theme.ink).text_size(px(15.)).font_weight(FontWeight::MEDIUM)}>{self.state.disk_name.clone()}</p>
                    {glyph(Glyph::Chevron(true),12.,theme.muted)}
                </button>
                <div id="disk-tabs" role={gpui::accesskit::Role::TabList} aria-label="Disk views"
                    class="flex-row items-center" style={|s|s.gap(px(2.)).p(px(3.)).flex_shrink_0().rounded(px(9.)).bg(theme.panel).border_1().border_color(theme.divider)}>
                    <button id="tab-clean" role={gpui::accesskit::Role::Tab}
                        style={|s|disk_tab(s,theme,!self.map_view.active)}
                        on:click={cx.listener(|this,_,_,cx|{
                            this.map_view.active=false;
                            this.close_disk_menu(cx);
                            cx.notify();
                        })}>
                        if !self.map_view.active {{tab_pill(theme.chip, motion::PX_6)}}
                        {glyph(Glyph::Sparkle,13.,if self.map_view.active {theme.muted} else {theme.ink})}"Clean"
                    </button>
                    <button id="tab-map" role={gpui::accesskit::Role::Tab} disabled={self.state.root.as_os_str().is_empty()}
                        style={|s|disk_tab(s,theme,self.map_view.active).debug_selector(||"tab-map".into())}
                        on:click={cx.listener(|this,_,window,cx| {
                            this.map_view.active=true;
                            this.close_disk_menu(cx);
                            if this.state.map.is_some() {this.map_view.keyboard.focus(window,cx);}
                            cx.notify();
                        })}>
                        if self.map_view.active {{tab_pill(theme.chip, -motion::PX_6)}}
                        {glyph(Glyph::Grid,13.,if self.map_view.active {theme.ink} else {theme.muted})}"Map"
                    </button>
                </div>
                if working {
                    {spinner("status-spinner",12.,1.5,color,theme.faint,window.is_visible())}
                }
                {status_el}
                if can_deep_scan && !self.map_view.active {
                    <button id="deep-scan" disabled={self.state.plan.is_some()} aria-label="Run a Deep Scan"
                        style={|s|s.h(px(30.)).px(px(8.)).flex_shrink_0().rounded(px(7.)).text_size(px(12.5)).text_color(theme.secondary).hover(|s|s.bg(theme.fill).text_color(theme.ink)).focus_visible(|s|s.border_1().border_color(theme.focus))}
                        on:click={cx.listener(|this,_,_,cx|this.scan(ScanMode::Deep,cx))}>"Deep Scan"</button>
                }
                if self.state.map_running {
                    <button id="cancel-map" focus={&self.clean_focus} aria-label="Stop mapping" style={|s|primary(s,theme)}
                        on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Cancel))}>"Stop"</button>
                } else if self.state.phase == Phase::Scanning {
                    <button id="cancel-scan" focus={&self.clean_focus} aria-label="Stop scanning" style={|s|outlined(s,theme)}
                        on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Cancel))}>"Stop"</button>
                } else if !self.map_view.active && matches!(self.state.phase, Phase::Idle | Phase::Failed | Phase::Cleaned) {
                    <button id="scan" focus={&self.clean_focus} aria-label="Scan selected disk" disabled={self.state.root.as_os_str().is_empty()}
                        style={|s|outlined(s,theme)}
                        on:click={cx.listener(|this,_,_,cx|this.scan(if this.state.phase==Phase::Cleaned {this.state.scan_mode} else {ScanMode::Quick},cx))}>{if self.state.phase==Phase::Cleaned {"Scan again"} else {"Scan"}}</button>
                } else if !self.map_view.active || ready {
                    <button id="clean" focus={&self.clean_focus} aria-label="Review clean plan"
                        disabled={busy || !ready || self.state.plan.is_some() || !self.totals.iter().any(|total|total.selected>0)}
                        style={|s|primary(s,theme).when(busy || !ready || chosen==0,|s|s.bg(theme.chip).text_color(theme.muted))}
                        on:click={cx.listener(|this,_,_,cx| {
                            let excluded=this.excluded.get(&this.disk_key()).into_iter().flatten().cloned().collect();
                            let (host,root)=this.disk_key();
                            cx.emit(Intent::Plan {host,root,excluded});
                        })}>{clean_label}</button>
                }
            </header>
        }.into_any_element()
    }

    fn disk_matrix(&self) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let scan = self.state.phase == Phase::Scanning;
        let report = self
            .state
            .report
            .as_ref()
            .filter(|r| self.state.phase == Phase::Cleaned && !r.restored);
        // Recipe 13: band widths chase `eased_bands`, which ease toward the
        // latest scan/clean results instead of jumping.
        let [freed, trashed, selected, occupied, other, free] =
            self.eased_bands.map(|bytes| bytes.max(0.).round() as u64);
        let measured = selected
            .saturating_add(occupied)
            .saturating_add(freed)
            .saturating_add(trashed);
        let capacity = self.volume().map_or(0, |volume| volume.capacity.0);
        let bands = [
            Band::new(freed, theme.success, 1.9),
            Band::new(trashed, theme.trash, 1.8),
            Band::new(selected, theme.ink, 1.8),
            Band::new(occupied, theme.muted, 1.8),
            Band {
                bytes: other,
                colors: if scan {
                    [theme.unmeasured; 4]
                } else {
                    theme.other
                },
                radius: if scan { 1.1 } else { 1.8 },
                hollow: false,
            },
            Band::new(free, theme.free, 1.2),
        ];
        let head = scan.then(|| scan_progress(measured, capacity));
        let matrix = if capacity > 0 {
            dots(theme, MATRIX_ROWS, bands, head).into_any_element()
        } else {
            dots(theme, MATRIX_ROWS, [], head).into_any_element()
        };
        rake::view! {
            <section id="disk-matrix" aria-label={if scan {"Measured scan results"} else {"Disk usage"}} style={|s|s.px(px(MATRIX_PADDING)).pt(px(4.)).pb(px(20.)).gap(px(10.)).flex_shrink_0()}>
                {matrix}
                if scan {
                    <p ellipsis class="w-full" style={|s|s.h(px(16.)).font_family("Geist Mono").text_size(px(11.)).text_color(theme.muted)}>{self.state.scan_path.as_ref().map_or_else(String::new,|path|path.display().to_string())}</p>
                } else {
                    <div class="flex-row items-center" style={|s|s.gap(px(16.)).text_color(theme.muted).text_size(px(11.5))}>
                        {legend(if report.is_some() {"Freed"} else {"Selected"},if report.is_some() {theme.success} else {theme.ink})}
                        {legend(if report.is_some() {"In Trash"} else {"Found"},if report.is_some() {theme.trash} else {theme.muted})}
                    </div>
                }
                if self.state.phase==Phase::Failed {
                    <p id="request-error" wrap role={gpui::accesskit::Role::Status} tooltip={tooltip(self.state.message.clone())}
                        style={|s|s.max_h(px(84.)).overflow_hidden().p(px(10.)).rounded(px(8.)).bg(theme.notice_surface).text_size(px(12.)).text_color(theme.notice_ink)}>{self.state.message.clone()}</p>
                }
            </section>
        }.into_any_element()
    }

    fn category_row(&self, category: Category, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let total = self.total_for(category);
        let active = self.category == category;
        let label = format!("Select {}", category.label());
        let size = space_label(Bytes(total.bytes));
        let size = size.strip_suffix(" GB").unwrap_or(&size);
        rake::view! {
            <div id={SharedString::from(format!("category-{category:?}"))} class="flex-row items-center relative"
                style={|s|s.h(px(32.)).gap(px(4.)).pl(px(8.)).pr(px(12.)).rounded(px(7.)).hover(|s|s.bg(theme.inset))}>
                if active {
                    {pill(theme.inset)}
                }
                {self.checkbox(format!("select-{category:?}"),label,(total.eligible,total.selected),false,cx.listener(move |this,_,_,cx| {
                    let excluded=this.excluded.get(&this.disk_key());
                    let ids=this.state.items.iter().filter(|item|item.category==category && item.cleanable() && !excluded.is_some_and(|ids|ids.contains(&item.id))).map(|item|item.id.clone()).collect();
                    this.toggle_selection(ids,cx);
                }))}
                <button id={SharedString::from(format!("expand-{category:?}"))} aria-label={format!("{} details",category.label())}
                    style={|s|s.flex_1().min_w(px(0.)).h_full().flex_row().justify_start().gap(px(6.)).aria_selected(active).rounded(px(5.)).focus_visible(|s|s.border_1().border_color(theme.focus))}
                    on:click={cx.listener(move |this,_,_,cx|this.activate_category(category,cx))}>
                    <p ellipsis class="flex-1 min-w-0" style={|s|s.text_size(px(12.5)).text_color(if active || total.selected>0 {theme.ink} else {theme.secondary})}>{category.label()}</p>
                    <p style={|s|s.flex_shrink_0().font_family("Geist Mono").text_size(px(12.)).text_color(if total.selected>0 {theme.ink} else {theme.muted})}>{size}</p>
                </button>
            </div>
        }.into_any_element()
    }

    fn checkbox(
        &self,
        id: String,
        label: String,
        selection: (usize, usize),
        item: bool,
        on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    ) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let (eligible, selected) = selection;
        let mixed = selected > 0 && selected != eligible;
        let size = if item { 13. } else { 8. };
        let filled = selected > 0 && (item || !mixed);
        let anim_id = id.clone();
        rake::view! {
            <button id={SharedString::from(id)} aria-label={label} disabled={!self.state.can_select() || eligible == 0}
                role={gpui::accesskit::Role::CheckBox}
                style={|s|s.size(px(24.)).flex_shrink_0().aria_toggled(if mixed {gpui::accesskit::Toggled::Mixed} else if selected>0 {gpui::accesskit::Toggled::True} else {gpui::accesskit::Toggled::False}).focus_visible(|s|s.border_1().border_color(theme.focus).rounded(px(4.))).debug_selector(||anim_id.clone())}
                on:click={on_click}>
                <div style={|s|s.w(px(size)).h(px(size)).rounded(px(4.)).border(px(if item {1.5} else {1.})).border_color(if selected>0 {theme.ink} else {theme.faint}).bg(if item && filled {theme.ink} else {theme.surface}).overflow_hidden().items_center().justify_center()}>
                    if mixed && !item {
                        <div class="self-start h-full" style={|s|s.w(px(3.)).bg(theme.ink)}/>
                    } else if selected>0 && item {
                        {motion::fade_in(gpui::div().child(glyph(if mixed {Glyph::Dash} else {Glyph::Check},9.,theme.surface)),format!("check-{anim_id}-{selected}"),motion::SNAP)}
                    } else if filled {
                        {motion::fade_in(gpui::div().size_full().bg(theme.ink),format!("fill-{anim_id}-{selected}"),motion::SNAP)}
                    }
                </div>
            </button>
        }.into_any_element()
    }

    fn render_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        #[cfg(test)]
        self.rendered_rows.insert(index);
        let row = &self.rows[index];
        let kind = row.kind.clone();
        let key = row.key.clone();
        let focus = row.focus.clone();
        let theme = *rake::theme::current::<Theme>();
        let content = match kind {
            ContentRow::Item(indices) => {
                let id = self.state.items[indices[0]].id.clone();
                if self.expanded_item.as_deref() == Some(&id) && self.state.host == "local" && !self.file_icons.contains(&id) {
                    self.pending_icons.insert(id);
                    if !self.icons_queued {
                        self.icons_queued = true;
                        cx.defer_in(window, |this, _, cx| {
                            this.icons_queued = false;
                            cx.emit(Intent::LoadIcons(std::mem::take(&mut this.pending_icons).into_iter().collect()));
                        });
                    }
                }
                self.item(&ItemRow { items: indices.iter().map(|index|&self.state.items[*index]).collect() },index,&focus,cx)
            }
            ContentRow::PreviousUndo => rake::view! {
                <div class="flex-row items-center" style={|s|s.gap(px(8.)).h(px(44.)).px(px(12.))}>
                    <p class="flex-1" style={|s|s.text_size(px(11.5)).text_color(theme.muted)}>"A previous clean can be restored from Trash."</p>
                    <button id="undo-previous" disabled={self.state.busy()} style={|s|outlined(s,theme)} on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Undo))}>"Undo previous clean"</button>
                </div>
            }.into_any_element(),
            ContentRow::Empty => rake::view! {
                <p wrap style={|s|s.p(px(12.)).text_color(theme.muted)}>{if self.state.phase==Phase::Idle {"Scan this disk to find cleanable items."} else {"No items in this category."}}</p>
            }.into_any_element(),
            ContentRow::Skipped(index) => self.skipped_row(index,cx),
            ContentRow::Freed | ContentRow::Trashed | ContentRow::Completed | ContentRow::CompletedPath(_) => self.report_row(kind, &focus, cx),
        };
        gpui::div()
            .id(SharedString::from(format!("virtual-{key}")))
            .role(gpui::accesskit::Role::ListItem)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(self.rows.len())
            .child(content)
            .into_any_element()
    }

    fn item(
        &self,
        row: &ItemRow<'_>,
        index: usize,
        focus: &gpui::FocusHandle,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let focus = focus.clone();
        let first = row.items[0];
        let total = row.bytes().0;
        let ids: Vec<_> = row
            .items
            .iter()
            .filter(|i| i.cleanable())
            .map(|i| i.id.clone())
            .collect();
        let selected = ids
            .iter()
            .filter(|id| self.state.selection.0.contains(*id))
            .count();
        let eligible = ids.len();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let last_activity = row
            .items
            .iter()
            .filter_map(|i| i.activity)
            .max()
            .map(|timestamp| age(timestamp, now));
        let open = self.expanded_item.as_deref() == Some(&first.id);
        let collapsing = self.collapsing_item.as_deref() == Some(&first.id);
        let details_id = first.id.clone();
        let reveal_id = first.id.clone();
        let exclude: Vec<_> = row.items.iter().map(|i| i.id.clone()).collect();
        let theme = *rake::theme::current::<Theme>();
        let chip = row.chip();
        let busy = self.state.busy() || self.state.plan.is_some();
        let size = || {
            let bytes = if first.docker_usage.is_empty() || first.cleanable() {
                space_label(Bytes(total))
            } else {
                String::new()
            };
            rake::view! {
                <p style={|s|s.w(px(72.)).flex_shrink_0().font_family("Geist Mono").text_size(px(12.)).text_align(gpui::TextAlign::Right).text_color(if selected>0 {theme.ink} else {theme.muted})}>{bytes}</p>
            }
        };
        let folder_rows = || {
            row.items.iter().map(|item| {
            let name = item.path.file_name().unwrap_or(item.path.as_os_str()).to_string_lossy().into_owned();
            let ratio = if total == 0 {0.} else {item.bytes.0 as f32 / total as f32};
            rake::view! {
                <div class="flex-row items-center" style={|s|s.gap(px(12.)).font_family("Geist Mono").text_size(px(11.5)).text_color(theme.secondary)}>
                    <div class="flex-row items-center" style={|s|s.w(px(118.)).gap(px(4.)).flex_shrink_0()}>
                        if item.id == first.id {
                            if let Some(icon)=self.file_icons.get(&item.id) {{gpui::img(icon.clone()).w(px(12.)).h(px(12.)).grayscale(true)}}
                        }
                        <p ellipsis class="min-w-0" tooltip={tooltip(item.path.display().to_string())}>{name}</p>
                    </div>
                    <div class="flex-1" style={|s|s.h(px(2.)).rounded(px(1.)).bg(theme.chip)}>
                        <div class="h-full" style={|s|s.w(gpui::relative(ratio)).bg(theme.secondary)}/>
                    </div>
                    <p style={|s|s.w(px(72.)).flex_shrink_0().text_align(gpui::TextAlign::Right)}>{space_label(item.bytes)}</p>
                </div>
            }
        }).collect::<Vec<_>>()
        };
        let docker_rows = || {
            first.docker_usage.iter().map(|usage| {
            let count = match (usage.active, usage.total) {
                (Some(active), Some(total)) => format!("{active} of {total} active"),
                (Some(active), None) => format!("{active} active"),
                (None, Some(total)) => format!("{total} total"),
                (None, None) => String::new(),
            };
            rake::view! {
                <div class="flex-row items-center" style={|s|s.h(px(22.)).gap(px(12.)).text_size(px(11.5)).text_color(theme.secondary)}>
                    <p class="flex-1 min-w-0" ellipsis>{usage.storage.label()}</p>
                    <p style={|s|s.text_color(theme.muted)}>{count}</p>
                    <p style={|s|s.w(px(72.)).font_family("Geist Mono").text_align(gpui::TextAlign::Right)}>{usage.bytes.map_or_else(||"Unknown".into(),space_label)}</p>
                </div>
            }
        }).collect::<Vec<_>>()
        };
        let details = (open || collapsing).then(|| {
            let details_h = row.items.len() as f32 * 22.
                + first.docker_usage.len() as f32 * 30.
                + if last_activity.is_some() { 22. } else { 0. }
                + 30.;
            let block = rake::view! {
                <div style={|s|s.pl(px(27.)).gap(px(7.))}>
                    {gpui::div().flex().flex_col().gap(px(7.)).children(folder_rows())}
                    if !first.docker_usage.is_empty() {
                        {gpui::div().id("docker-usage").aria_label("Docker-reported storage usage").flex().flex_col().children(docker_rows())}
                    }
                    if let Some(age)=&last_activity {
                        <p style={|s|s.text_size(px(11.5)).text_color(theme.muted)}>{format!("Last activity {age} ago")}</p>
                    }
                </div>
            };
            if collapsing {
                motion::shrink(block, format!("item-collapse-{}", first.id), details_h).into_any_element()
            } else {
                motion::grow(block, format!("item-expand-{}", first.id), details_h).into_any_element()
            }
        });
        rake::view! {
            <div id={SharedString::from(format!("row-{}",first.id))}
                style={|s|s.px(px(12.)).when(open,|s|s.my(px(2.)).pb(px(10.)).rounded(px(9.)).bg(theme.inset).gap(px(8.))).when(!open,|s|s.border_b_1().border_color(theme.divider))}>
                <div class="flex-row items-center" style={|s|s.h(px(if open {ITEM_HEIGHT} else {ITEM_HEIGHT-1.})).gap(px(8.))}>
                    {self.checkbox(format!("select-{}",first.id),format!("Select {}: {chip}",first.name),(eligible,selected),true,
                        cx.listener(move |this,_,_,cx|this.toggle_selection(ids.clone(),cx)))}
                    <button id="item-details" aria-label={format!("{} details",first.name)} aria-expanded={open} focus={&focus}
                        style={|s|s.h_full().flex_1().min_w(px(0.)).flex_row().justify_start().gap(px(8.)).rounded(px(5.)).focus_visible(|s|s.border_1().border_color(theme.focus))}
                        on:click={cx.listener(move |this,_,_,cx|this.toggle_item(&details_id,index,cx))}>
                        <p ellipsis class="min-w-0" style={|s|s.text_color(if selected>0 {theme.ink} else {theme.secondary})}>{first.name.clone()}</p>
                        <p ellipsis class="flex-1 min-w-0" style={|s|s.font_family("Geist Mono").text_size(px(11.)).text_color(theme.muted)}>{chip}</p>
                        if !open && first.stale {
                            if let Some(age)=&last_activity {
                                <p style={|s|s.flex_shrink_0().text_size(px(11.5)).text_color(theme.secondary)}>{format!("{age} old")}</p>
                            }
                        }
                        if !open {{size()}}
                    </button>
                    if open {
                        <div class="flex-row items-center" style={|s|s.gap(px(4.))}>
                            <div id="reveal-hint" tooltip={tooltip(if self.state.host=="local" && cfg!(target_os="macos") {"Reveal in Finder".into()} else {"Finder is available for local Mac volumes.".into()})}>
                                <button id="reveal" aria-label="Reveal in Finder" disabled={busy || self.state.host!="local" || !cfg!(target_os="macos")} style={|s|icon_button(s,theme)}
                                    on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::Reveal(reveal_id.clone())))}>{glyph(Glyph::Finder,13.,theme.secondary)}</button>
                            </div>
                            <button id="exclude" aria-label="Exclude" tooltip={tooltip("Exclude for this session".into())} disabled={busy} style={|s|icon_button(s,theme)}
                                on:click={cx.listener(move |this,_,window,cx|this.exclude_items(&exclude,window,cx))}>{glyph(Glyph::Exclude,13.,theme.secondary)}</button>
                        </div>
                        {size()}
                    }
                </div>
                if let Some(details)=details {
                    {details}
                }
            </div>
        }.into_any_element()
    }

    fn skipped_row(&self, index: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let skipped = &self.state.report.as_ref().expect("report row").skipped[index];
        let item = self
            .state
            .items
            .iter()
            .find(|item| item.path == skipped.path);
        let name = item.map_or_else(
            || {
                skipped
                    .path
                    .file_name()
                    .unwrap_or(skipped.path.as_os_str())
                    .to_string_lossy()
                    .into_owned()
            },
            |item| item.name.clone(),
        );
        let reason = skipped.reason.to_ascii_lowercase();
        let allow =
            self.state.host == "local" && cfg!(target_os = "macos") && permission_reason(&reason);
        let retry = reason.contains("in use")
            || reason.contains("changed")
            || reason.contains("scan again");
        let theme = *rake::theme::current::<Theme>();
        rake::view! {
            <div id={SharedString::from(format!("report-skip-{index}"))} class="flex-row items-center"
                style={|s|report_line(s,theme)}>
                {glyph(Glyph::Warning,13.,theme.notice_ink)}
                <p ellipsis class="min-w-0">{name}</p>
                <p ellipsis class="flex-1 min-w-0" tooltip={tooltip(format!("{}\n{}",skipped.path.display(),skipped.reason))}
                    style={|s|s.text_size(px(12.)).text_color(theme.muted)}>{skipped.reason.clone()}</p>
                if let Some(item)=item {
                    <p style={|s|s.font_family("Geist Mono").text_size(px(12.)).text_color(theme.muted)}>{space_label(item.bytes)}</p>
                }
                <div class="flex-row justify-end" style={|s|s.w(px(64.)).flex_shrink_0()}>
                    if allow {
                        <button id="allow" aria-label="Open Settings for Full Disk Access" style={|s|outlined(s,theme)}
                            on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::AllowDiskAccess))}>"Allow"</button>
                    } else if retry {
                        <button id="retry" style={|s|outlined(s,theme)}
                            on:click={cx.listener(|this,_,_,cx|this.scan(this.state.scan_mode,cx))}>"Retry"</button>
                    }
                </div>
            </div>
        }.into_any_element()
    }

    fn report_row(
        &self,
        kind: ContentRow,
        focus: &gpui::FocusHandle,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let report = self.state.report.as_ref().expect("report row");
        let theme = *rake::theme::current::<Theme>();
        match kind {
            ContentRow::Freed | ContentRow::Trashed => {
                let trash = kind == ContentRow::Trashed;
                let (label, bytes) = if trash {
                    ("Moved to Trash", report.trashed)
                } else {
                    ("Freed by package tools", report.freed)
                };
                rake::view! {
                    <div class="flex-row items-center" style={|s|report_line(s,theme)}>
                        {glyph(Glyph::Check,13.,if bytes.0>0 {theme.success} else {theme.muted})}
                        <p class="flex-1">{label}</p>
                        <p style={|s|s.font_family("Geist Mono").text_size(px(12.))}>{space_label(bytes)}</p>
                        <div class="flex-row justify-end" style={|s|s.w(px(64.)).flex_shrink_0()}>
                            if trash && report.undo_available {
                                <button id="undo" aria-label="Undo cleanup from Trash" style={|s|outlined(s,theme)}
                                    on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Undo))}>"Undo"</button>
                            }
                        </div>
                    </div>
                }.into_any_element()
            }
            ContentRow::Completed => {
                let focus = focus.clone();
                let target = if report.restored {
                    "restored"
                } else {
                    "cleaned"
                };
                let count = report.completed.len();
                rake::view! {
                    <button id="completed-expand" focus={&focus} aria-expanded={self.completed_open} class="flex-row w-full"
                        style={|s|s.h(px(40.)).px(px(12.)).justify_start().gap(px(6.)).text_size(px(12.)).text_color(theme.muted).focus_visible(|s|s.bg(theme.inset))}
                        on:click={cx.listener(|this,_,_,cx|{
                            this.completed_open = !this.completed_open;
                            this.rebuild_rows(false,cx);
                            cx.notify();
                        })}>
                        {glyph(Glyph::Chevron(self.completed_open),10.,theme.muted)}
                        {format!("{} {count} {target} {}",if self.completed_open {"Hide"} else {"Show"},if count==1 {"item"} else {"items"})}
                    </button>
                }.into_any_element()
            }
            ContentRow::CompletedPath(index) => {
                let path = report.completed[index].display().to_string();
                rake::view! {
                    <p ellipsis class="w-full" tooltip={tooltip(path.clone())}
                        style={|s|s.h(px(26.)).px(px(28.)).font_family("Geist Mono").text_size(px(11.5)).text_color(theme.secondary)}>{path}</p>
                }.into_any_element()
            }
            _ => unreachable!("non-report row passed to report renderer"),
        }
    }

    fn scan_overview(&self) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let (_, found) = self.cleaned_totals();
        rake::view! {
            <section id="scan-overview" class="flex-1 min-h-0 overflow-y-scroll" style={|s|s.px(px(24.))} aria-label="Found so far">
                <header class="flex-row" style={|s|s.items_baseline().h(px(32.)).px(px(12.)).gap(px(10.)).flex_shrink_0()}>
                    <p style={|s|s.text_size(px(14.)).font_weight(FontWeight::MEDIUM)}>"Found so far"</p>
                    <p style={|s|s.font_family("Geist Mono").text_size(px(12.)).text_color(theme.muted)}>{space_label(Bytes(found))}</p>
                </header>
                for (category,total) in Category::ALL.into_iter().zip(self.totals) {
                    <div id={SharedString::from(format!("live-{category:?}"))} class="flex-row items-center" style={|s|s.h(px(34.)).px(px(12.)).flex_shrink_0().border_b_1().border_color(theme.divider).text_color(if total.bytes>0 {theme.ink} else {theme.muted})}>
                        <p class="flex-1">{category.label()}</p>
                        <p style={|s|s.font_family("Geist Mono").text_size(px(12.))}>{if total.bytes>0 {space_label(Bytes(total.bytes))} else {"…".into()}}</p>
                    </div>
                }
                if self.state.needs_disk_access {
                    <p style={|s|s.px(px(12.)).py(px(8.)).text_color(theme.muted)}>"See Home for disk access."</p>
                }
            </section>
        }.into_any_element()
    }

    fn inventory(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let total = self.total_for(self.category);
        let selected = space_label(Bytes(total.selected_bytes));
        let amount = space_label(Bytes(total.bytes));
        let selected = if selected
            .split_once(' ')
            .zip(amount.split_once(' '))
            .is_some_and(|((_, a), (_, b))| a == b)
        {
            amount_without_unit(Bytes(total.selected_bytes))
        } else {
            selected
        };
        let filter = self.item_filter.is_some();
        let categories = Category::ALL
            .into_iter()
            .map(|category| self.category_row(category, cx))
            .collect::<Vec<_>>();
        rake::view! {
            <div id="inventory" class="flex-row flex-1 min-h-0">
                <aside id="categories" class="overflow-y-scroll min-h-0" aria-label="Categories"
                    style={|s|s.w(px(232.)).flex_shrink_0().pl(px(12.)).pb(px(6.)).gap(px(1.))}>
                    {gpui::div().flex().flex_col().gap(px(1.)).children(categories)}
                </aside>
                <section class="flex-1 min-w-0 min-h-0" style={|s|s.pl(px(16.)).pr(px(24.))}>
                    <header class="flex-row" style={|s|s.items_baseline().h(px(32.)).px(px(12.)).gap(px(10.)).flex_shrink_0()}>
                        if filter {
                            <p style={|s|s.text_size(px(14.)).font_weight(FontWeight::MEDIUM)}>"Map items"</p>
                            <button id="clear-map-filter" style={|s|outlined(s,theme)}
                                on:click={cx.listener(|this,_,_,cx|{
                                    this.item_filter=None;
                                    this.rebuild_rows(true,cx);
                                    cx.notify();
                                })}>"Show all"</button>
                        } else {
                            <p style={|s|s.text_size(px(14.)).font_weight(FontWeight::MEDIUM)}>{self.category.label()}</p>
                            {gpui::div().flex_shrink_0().font_family("Geist Mono").text_size(px(12.)).text_color(theme.muted).child(format!("{selected} of {amount}"))}
                        }
                    </header>
                    {self.virtual_list("Scan results",cx)}
                </section>
            </div>
        }.into_any_element()
    }

    fn virtual_list(&self, label: &'static str, cx: &mut Context<Self>) -> gpui::AnyElement {
        rake::view! {
        <div id="content" class="flex-1 min-h-0" focus={&self.list_focus} role={gpui::accesskit::Role::List} aria-label={label}
                        on:key-down={cx.listener(|this,event:&gpui::KeyDownEvent,window,cx| {
                            if event.keystroke.modifiers.modified() {return;}
                            let page=this.list.viewport_bounds().size.height.max(px(ITEM_HEIGHT));
                            match event.keystroke.key.as_str() {
                                "up"=>this.list.scroll_by(px(-ITEM_HEIGHT)),
                                "down"=>this.list.scroll_by(px(ITEM_HEIGHT)),
                                "pageup"=>this.list.scroll_by(-page),
                                "pagedown"=>this.list.scroll_by(page),
                                "home"=>this.list.scroll_to_reveal_item(0),
                                "end"=>this.list.scroll_to(gpui::ListOffset {item_ix:this.rows.len(),offset_in_item:px(0.)}),
                                _=>return,
                            }
                            window.prevent_default();cx.stop_propagation();cx.notify();
                        })}>
                        {gpui::list(self.list.clone(),cx.processor(|this,index,window,cx|this.render_row(index,window,cx))).w_full().h_full()}
                    </div>
        }.into_any_element()
    }

    fn plan_sheet(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        // `closing_plan` retains a dismissed sheet for its QUICK close (recipe 06).
        let closing = self.state.plan.is_none();
        let Some(plan) = self.state.plan.as_ref().or(self.closing_plan.as_ref()) else {
            return gpui::div().into_any_element();
        };
        let theme = *rake::theme::current::<Theme>();
        let can_clean = !plan.items.is_empty();
        let groups = review_groups(plan);
        let group_visible = groups.each_ref().map(|group| !group.items.is_empty());
        let sections = groups.into_iter().enumerate().filter(|(i,_)|group_visible[*i]).map(|(index,group)| {
            let trash = index == 0;
            let label = if trash {"Move to Trash"} else {"Package tools"};
            let note = if trash { format!("{} {}",group.items.len(),if group.items.len()==1 {"item"} else {"items"}) } else {"permanent".into()};
            let collapsing = self.plan_collapsing.contains(&index);
            let expanded = self.plan_groups.contains(&index);
            let total = group.bytes();
            let items = (expanded || collapsing).then(|| {
                // Recipe 21: the group body grows open and shrinks closed.
                let block = rake::view! {
                    <div style={|s|s.pl(px(21.)).pb(px(8.))}>
                        for item in &group.items {
                            <div id={SharedString::from(format!("plan-path-{}",item.id))} class="flex-row items-center"
                                style={|s|s.h(px(26.)).gap(px(8.)).font_family("Geist Mono").text_size(px(11.5))}>
                                <p ellipsis class="flex-1 min-w-0" tooltip={tooltip(format!("{}\n{}",tool_label(&item.action),item.path.display()))}
                                    style={|s|s.text_color(theme.secondary)}>{format!("{}{}",tool_label(&item.action),item.path.display())}</p>
                                <p style={|s|s.text_color(theme.muted).flex_shrink_0()}>{space_label(item.bytes)}</p>
                            </div>
                        }
                    </div>
                };
                let height = group.items.len() as f32 * 26. + 8.;
                if collapsing && !expanded {
                    motion::shrink(block, format!("plan-group-collapse-{index}"), height).into_any_element()
                } else {
                    motion::grow(block, format!("plan-group-expand-{index}"), height).into_any_element()
                }
            });
            rake::view! {
                <section id={SharedString::from(format!("plan-group-{index}"))}
                    style={|s|s.border_b_1().border_color(theme.divider)}>
                    <button id={SharedString::from(format!("plan-expand-{index}"))} focus={&self.sheet_focus[index]} aria-label={format!("{label}, {note}, {}",space_label(total))} aria-expanded={expanded} disabled={closing}
                        style={|s|s.w_full().h(px(42.)).flex_row().justify_start().gap(px(10.)).rounded(px(6.)).focus_visible(|s|s.bg(theme.chip))}
                        on:click={cx.listener(move |this,_,_,cx|{
                            if this.plan_groups.insert(index) {
                                this.plan_collapsing.remove(&index);
                            } else {
                                this.plan_groups.remove(&index);
                                this.collapse_plan_group(index,cx);
                            }
                            cx.notify();
                        })}>
                        {glyph(Glyph::Chevron(expanded || collapsing),11.,theme.muted)}
                        <p>{label}</p>
                        <p class="flex-1" style={|s|s.text_size(px(12.)).text_color(if trash {theme.muted} else {theme.notice_ink})}>{note}</p>
                        <p style={|s|s.font_family("Geist Mono").text_size(px(12.5))}>{space_label(total)}</p>
                    </button>
                    if let Some(items)=items {
                        {items}
                    }
                </section>
            }
        }).collect::<Vec<_>>();
        let id = plan.id.clone();
        let skip_summary = match plan.skipped.as_slice() {
            [] => String::new(),
            [skip] => format!(
                "{} skipped · {}",
                skip.path
                    .file_name()
                    .unwrap_or(skip.path.as_os_str())
                    .to_string_lossy(),
                skip.reason
            ),
            skips => format!("{} items skipped", skips.len()),
        };
        let skipped_details = plan
            .skipped
            .iter()
            .map(|skip| format!("{}: {}", skip.path.display(), skip.reason))
            .collect::<Vec<_>>()
            .join("\n");
        let sheet = rake::view! {
            <section id="clean-plan-sheet" role={gpui::accesskit::Role::Dialog} aria-label="Review clean plan"
                style={|s|s.w(px(480.)).max_w(gpui::relative(0.94)).max_h_full().pt(px(20.)).px(px(22.)).pb(px(18.)).rounded(px(14.)).border_1().border_color(theme.control_border).bg(theme.inset).text_color(theme.ink).shadow_lg()}
                on:key-down={cx.listener(move |this,event:&gpui::KeyDownEvent,window,cx| {
                    if this.state.plan.is_none() {return;}
                    match event.keystroke.key.as_str() {
                        "escape"=>cx.emit(Intent::DismissPlan),
                        "tab"=>{
                            let visible = [group_visible[0],group_visible[1],true,can_clean && !this.state.busy()];
                            let focuses: Vec<_> = this.sheet_focus.iter().zip(visible).filter(|(_,visible)|*visible).map(|(focus,_)|focus).collect();
                            let current=focuses.iter().position(|f|f.is_focused(window)).unwrap_or(0);
                            let next=(current+if event.keystroke.modifiers.shift {focuses.len()-1} else {1})%focuses.len();
                            focuses[next].focus(window,cx);
                        },
                        _=>return,
                    }
                    window.prevent_default();cx.stop_propagation();
                })}>
                <p style={|s|s.pb(px(10.)).font_weight(FontWeight::MEDIUM).text_size(px(17.))}>{format!("Clean {}",space_label(plan.bytes))}</p>
                <div id="plan-paths" class="min-h-0 overflow-y-scroll" style={|s|s.max_h(px(292.))}>
                    {gpui::div().flex().flex_col().children(sections)}
                </div>
                if !plan.skipped.is_empty() {
                    <div class="flex-row items-center" style={|s|s.gap(px(8.)).pt(px(12.)).text_size(px(12.)).text_color(theme.muted)}>
                        {glyph(Glyph::Warning,12.,theme.notice_ink)}
                        <p ellipsis class="flex-1 min-w-0" tooltip={tooltip(skipped_details)}>{skip_summary}</p>
                    </div>
                }
                <div class="flex-row items-center justify-end gap-2" style={|s|s.pt(px(18.)).flex_shrink_0()}>
                    <button id="dismiss-plan" focus={&self.sheet_focus[2]} disabled={closing} style={|s|outlined(s,theme)}
                        on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::DismissPlan))}>{if can_clean {"Cancel"} else {"Close"}}</button>
                    if can_clean {
                        <button id="confirm-clean" focus={&self.sheet_focus[3]} disabled={self.state.busy() || closing} style={|s|primary(s,theme)}
                            on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::Clean(id.clone())))}>"Clean"</button>
                    }
                </div>
            </section>
        };
        let sheet = crate::modal::modal(if closing {
            motion::leave(sheet, "plan-sheet-close")
        } else {
            motion::enter(sheet, "plan-sheet-open", motion::OPEN, motion::PX_6)
        });
        let overlay = gpui::div()
            .id("plan-backdrop")
            .absolute()
            .inset_0()
            .p(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim)
            // While closing, the surface ignores input so clicks pass through.
            .when(!closing, |overlay| {
                overlay
                    .occlude()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_scroll(|_, _, cx| cx.stop_propagation())
            })
            .child(sheet);
        if closing {
            motion::fade_out(overlay, "plan-scrim-close").into_any_element()
        } else {
            motion::fade_in(overlay, "plan-scrim", motion::FAST).into_any_element()
        }
    }
}

impl Render for DiskView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.window_visibility.is_none() {
            self.window_visibility = Some(cx.observe_window_visibility(
                window,
                |view, visibility, _, cx| {
                    view.window_visible = visibility.is_visible();
                    if view.window_visible {
                        cx.notify();
                    } else {
                        view.snap_bands();
                    }
                },
            ));
        }
        self.window_visible = window.is_visible();
        self.matrix_columns = matrix::columns(
            window.viewport_size().width - px(2. * MATRIX_PADDING),
            MATRIX_ROWS,
        );
        if !self.matrix_visible() || cx.reduce_motion() {
            self.snap_bands();
        }

        // GPUI clears height hints on the first layout and whenever width changes.
        // Restore estimates after that layout so unvisited rows remain scrollable.
        if !self.home && !self.map_view.active && self.state.phase != Phase::Scanning {
            cx.defer_in(window, |this, _, cx| {
                let width = this.list.viewport_bounds().size.width;
                if width != this.list_width {
                    this.list_width = width;
                    this.list = this.list.clone().with_uniform_item_height(px(ITEM_HEIGHT));
                    cx.notify();
                }
            });
        }
        if self.connecting
            && self.state.connect.as_ref().is_some_and(|c| {
                Some(&c.host) == self.connect_sent.as_ref() && c.step == ConnectStep::Done
            })
        {
            self.connect_sent = None;
            self.dismiss_host_dialog(window, cx);
        }
        let next_plan = self.state.plan.as_ref().map(|p| p.id.clone());
        if next_plan != self.sheet_plan {
            if next_plan.is_some() {
                self.connecting = false;
                self.home = false;
                self.disk_menu = false;
                self.plan_groups = BTreeSet::from([1]);
                self.sheet_focus[2].focus(window, cx);
            } else if self.sheet_plan.is_some() {
                self.clean_focus.focus(window, cx);
            }
            self.sheet_plan = next_plan;
        }
        // Native macOS window controls remain in the title row.
        let inset = if cfg!(target_os = "macos") { 96. } else { 16. };
        let theme = *rake::theme::current::<Theme>();
        rake::view! {
            <main id="rdisk" class="size-full relative" tab-navigation
                style={|s|s.bg(theme.surface).text_color(theme.ink).font_family("Geist").text_size(px(13.)).font_weight(FontWeight::NORMAL).line_height(gpui::relative(1.35))}
                on:key-down={cx.listener(|this,event:&gpui::KeyDownEvent,window,cx| {
                    if this.disk_menu && event.keystroke.key=="escape" {
                        this.close_disk_menu(cx);
                        this.disk_menu_focus.focus(window,cx);
                        window.prevent_default();cx.stop_propagation();cx.notify();
                    }
                })}>
                if self.home {
                    {motion::enter_x(gpui::div().size_full().child(self.home(inset,cx)), "page-home", motion::OPEN, -motion::PX_8)}
                } else {
                    {motion::enter_x(rake::view! {
                        <section id="disk" class="size-full min-h-0">
                            {self.disk_header(inset,window,cx)}
                            if self.map_view.active {
                                {self.map_panel(window,cx)}
                            } else {
                                {self.disk_matrix()}
                                if self.state.phase==Phase::Scanning {
                                    {self.scan_overview()}
                                } else if self.state.phase==Phase::Cleaned && self.item_filter.is_none() {
                                    <section class="flex-1 min-h-0" style={|s|s.px(px(24.))}>
                                        {self.virtual_list("Cleanup results",cx)}
                                    </section>
                                } else {
                                    {self.inventory(cx)}
                                }
                            }
                        </section>
                    }, "page-disk", motion::OPEN, motion::PX_8)}
                    if (self.disk_menu || self.disk_menu_closing) && (!self.state.busy() || self.state.refreshing_scan) {
                        {self.disk_menu(inset,cx)}
                    }
                }
                if self.connecting { {self.host_dialog(window,cx)} }
                if self.state.plan.is_some() || self.closing_plan.is_some() { {self.plan_sheet(cx)} }
            </main>
        }
    }
}

fn scan_progress(measured: u64, capacity: u64) -> f32 {
    (measured as f64 / capacity.max(measured).max(1) as f64) as f32
}

fn disk_tab<E: Styled + StatefulInteractiveElement + gpui::prelude::FluentBuilder>(
    style: E,
    theme: Theme,
    active: bool,
) -> E {
    style
        .aria_selected(active)
        .relative()
        .flex_row()
        .gap(px(7.))
        .h(px(26.))
        .pl(px(10.))
        .pr(px(12.))
        .rounded(px(6.))
        .text_size(px(12.5))
        .when(active, |s| s.font_weight(FontWeight::MEDIUM))
        .when(!active, |s| {
            s.text_color(theme.muted).hover(|s| s.bg(theme.fill))
        })
        .focus_visible(|s| s.border_1().border_color(theme.focus))
}

/// The raised pill inside the active tab or focused row.
fn pill(bg: gpui::Rgba) -> gpui::Div {
    gpui::div().absolute().inset_0().rounded(px(7.)).bg(bg)
}

/// Recipe 16: the raised pill inside the active tab springs in from the
/// direction of the tab it replaced (positive enters from the right).
fn tab_pill(bg: gpui::Rgba, from_x: f32) -> impl IntoElement {
    pill(bg).with_spring(
        "pill",
        gpui::SpringAnimation::new(motion::spring())
            .to(px(0.))
            .from(px(from_x)),
        |el, v| el.left(v),
    )
}

fn outlined<E: Styled + StatefulInteractiveElement>(style: E, theme: Theme) -> E {
    style
        .h(px(30.))
        .px(px(12.))
        .rounded(px(8.))
        .flex_shrink_0()
        .border_1()
        .border_color(theme.control_border)
        .hover(|s| s.bg(theme.fill))
        .focus_visible(|s| s.border_color(theme.focus))
}

fn primary<E: Styled + StatefulInteractiveElement>(style: E, theme: Theme) -> E {
    style
        .h(px(30.))
        .px(px(14.))
        .rounded(px(8.))
        .flex_shrink_0()
        .bg(theme.accent)
        .text_color(theme.surface)
        .font_weight(FontWeight::MEDIUM)
        .focus_visible(|s| s.border_2().border_color(theme.muted))
}

fn icon_button<E: Styled + StatefulInteractiveElement>(style: E, theme: Theme) -> E {
    style
        .w(px(26.))
        .h(px(26.))
        .rounded(px(6.))
        .flex_shrink_0()
        .bg(theme.chip)
        .hover(|s| s.bg(theme.control_border))
        .focus_visible(|s| s.border_1().border_color(theme.focus))
}

fn report_line<E: Styled>(style: E, theme: Theme) -> E {
    style
        .h(px(44.))
        .gap(px(12.))
        .px(px(12.))
        .flex_shrink_0()
        .border_b_1()
        .border_color(theme.divider)
}

fn legend(label: &'static str, color: gpui::Rgba) -> impl IntoElement {
    rake::view! {
        <div id={label} class="flex-row items-center" style={|s|s.gap(px(6.))}>
            <div style={|s|s.w(px(6.)).h(px(6.)).rounded(px(3.)).bg(color)}/>
            <p>{label}</p>
        </div>
    }
}

fn amount_without_unit(bytes: Bytes) -> String {
    let size = space_label(bytes);
    size.split_once(' ')
        .map_or_else(|| size.clone(), |(amount, _)| amount.to_owned())
}

fn permission_reason(reason: &str) -> bool {
    let reason = reason.to_ascii_lowercase();
    [
        "permission denied",
        "operation not permitted",
        "protected by macos",
        "macos blocked access",
    ]
    .iter()
    .any(|needle| reason.contains(needle))
}

fn tool_label(action: &CleanAction) -> &'static str {
    match action {
        CleanAction::Tool(Tool::Uv) => "uv cache clean · ",
        CleanAction::Tool(Tool::Pnpm) => "pnpm store prune · ",
        CleanAction::Tool(Tool::Docker) => "Docker prune · ",
        CleanAction::Tool(Tool::Simulators(_)) => "simctl delete · ",
        CleanAction::Tool(Tool::Rustup(_)) => "rustup toolchain uninstall · ",
        CleanAction::Tool(Tool::Worktree) => "git worktree remove · ",
        CleanAction::Inspect | CleanAction::Trash => "",
    }
}

struct Hint(String);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = *rake::theme::current::<Theme>();
        motion::enter(
            rake::view! {<p wrap class="p-2 rounded-md border" style={|s|s.max_w(px(380.)).bg(theme.inset).border_color(theme.control_border).text_color(theme.ink).text_size(px(11.))}>{self.0.clone()}</p>},
            "hint",
            motion::MICRO,
            motion::PX_4,
        )
    }
}
fn tooltip(text: String) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    move |_, cx| cx.new(|_| Hint(text.clone())).into()
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
