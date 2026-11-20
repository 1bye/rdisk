//! Compact native layout, selection controls, and exact-plan confirmation.

use crate::glyph::{Glyph, glyph};
use crate::icon_cache::IconCache;
use crate::presentation::{ContentRow, ItemRow, age_note, cell_scale, content_rows, space_label};
use crate::{Intent, Phase, State, Theme};
use rake::gpui::{
    self, AppContext, Context, EventEmitter, FontWeight, Image, ImageFormat, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    px,
};
use rdisk_model::{Bytes, Category, CleanAction, Item, Tier, VolumeKind};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// A state-driven, single-window disk cleaner with retained expansion and focus state.
pub struct DiskView {
    state: State,
    expanded: BTreeSet<Category>,
    sidebar: bool,
    connecting: bool,
    host_input: String,
    host_focus: gpui::FocusHandle,
    add_host_focus: gpui::FocusHandle,
    host_cancel_focus: gpui::FocusHandle,
    host_connect_focus: gpui::FocusHandle,
    icons: BTreeMap<&'static str, Arc<Image>>,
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
    sheet_focus: [gpui::FocusHandle; 5],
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
        let assets: [(&str, &[u8]); 8] = [
            (
                "file-code",
                include_bytes!("../../../assets/icons/file-code.svg"),
            ),
            ("cube", include_bytes!("../../../assets/icons/cube.svg")),
            (
                "sparkles",
                include_bytes!("../../../assets/icons/sparkles.svg"),
            ),
            ("layers", include_bytes!("../../../assets/icons/layers.svg")),
            ("file", include_bytes!("../../../assets/icons/file.svg")),
            (
                "download",
                include_bytes!("../../../assets/icons/download.svg"),
            ),
            (
                "hourglass",
                include_bytes!("../../../assets/icons/hourglass.svg"),
            ),
            (
                "drive-ssd",
                include_bytes!("../../../assets/icons/drive-ssd.svg"),
            ),
        ];
        let assets = assets.into_iter().chain([
            (
                "drive-hdd",
                include_bytes!("../../../assets/icons/drive-hdd.svg").as_slice(),
            ),
            (
                "sidebar",
                include_bytes!("../../../assets/icons/sidebar.svg").as_slice(),
            ),
        ]);
        let mut view = Self {
            state,
            expanded: BTreeSet::from([Category::Developer, Category::AgentSessions]),
            sidebar: true,
            connecting: false,
            host_input: String::new(),
            host_focus: cx.focus_handle(),
            add_host_focus: cx.focus_handle(),
            host_cancel_focus: cx.focus_handle(),
            host_connect_focus: cx.focus_handle(),
            icons: assets
                .map(|(name, bytes)| {
                    (
                        name,
                        Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec())),
                    )
                })
                .collect(),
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
        view.rebuild_rows(true, cx);
        view
    }

    /// Replaces the presentation snapshot; expansion survives streaming size updates.
    pub fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        let new_root = self.state.host != state.host || self.state.root != state.root;
        let same_membership =
            !new_root && crate::presentation::same_row_membership(&self.state, &state);
        self.state = state;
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
        if !same_membership
            || !self
                .rows
                .windows(2)
                .all(|pair| pair[0].kind.is_ordered_before(&pair[1].kind, &self.state))
        {
            self.rebuild_rows(new_root, cx);
        }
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
        let entries: Vec<_> = content_rows(&self.state, &self.expanded)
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
        self.list = self.list.clone().with_uniform_item_height(px(28.));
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

    fn toggle_category(&mut self, category: Category, cx: &mut Context<Self>) {
        if !self.expanded.insert(category) {
            self.expanded.remove(&category);
        }
        self.rebuild_rows(false, cx);
        cx.notify();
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
        let content=match kind {
            ContentRow::Category(category)=>self.category(category,cx),
            ContentRow::Item(indices)=>{
                let id=self.state.items[indices[0]].id.clone();
                if self.state.host=="local" && !self.file_icons.contains(&id) {
                    self.pending_icons.insert(id);
                    if !self.icons_queued {
                        self.icons_queued=true;
                        cx.defer_in(window,|this,_,cx| {
                            this.icons_queued=false;
                            cx.emit(Intent::LoadIcons(std::mem::take(&mut this.pending_icons).into_iter().collect()));
                        });
                    }
                }
                let first = index > 0 && matches!(self.rows[index-1].kind, ContentRow::Category(_));
                let last = !self.rows.get(index+1).is_some_and(|row| matches!(row.kind, ContentRow::Item(_)));
                let item = self.item(&ItemRow{items:indices.iter().map(|index|&self.state.items[*index]).collect()},cx);
                let mut group = gpui::div().bg(rake::theme::current::<Theme>().inset);
                if first { group = group.pt(px(4.)); }
                if last { group = group.pb(px(4.)).border_b_1().border_color(rake::theme::current::<Theme>().divider); }
                group.child(item).into_any_element()
            },
            ContentRow::PreviousUndo=>rake::view! {
                <div class="flex-row items-center gap-2 mx-4 my-2 p-2 rounded" style={|s|s.bg(rake::theme::current::<Theme>().inset)}>
                    <p class="flex-1" style={|s|s.text_size(px(11.5)).text_color(rake::theme::current::<Theme>().muted)}>"A previous clean can be restored from Trash."</p>
                    <button id="undo-previous" disabled={self.state.busy()} class="p-1" on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Undo))}>"Undo previous clean"</button>
                </div>
            }.into_any_element(),
            ContentRow::Permission=>rake::view! {
                <section id="disk-access-notice" role={gpui::accesskit::Role::Status} aria-label="Some folders are protected"
                    class="flex-row items-center mx-4 my-2 rounded-lg"
                    style={|s|s.gap(px(10.)).p(px(12.)).bg(rake::theme::current::<Theme>().notice_surface)}>
                    {glyph(Glyph::Warning,20.,rake::theme::current::<Theme>().notice_ink)}
                    <div class="flex-1 min-w-0" style={|s|s.gap(px(3.))}>
                        <p wrap style={|s|s.text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(rake::theme::current::<Theme>().notice_ink)}>"Some folders are protected"</p>
                        <p wrap style={|s|s.text_size(px(11.)).text_color(rake::theme::current::<Theme>().notice_ink)}>"Grant Full Disk Access, then scan again to include them."</p>
                    </div>
                    <button id="allow-disk-access" aria-label="Open Settings for Full Disk Access"
                        style={|s|s.flex_shrink_0().h(px(30.)).px(px(10.)).rounded(px(6.)).bg(rake::theme::current::<Theme>().surface).border_1().border_color(rake::theme::current::<Theme>().notice_border).text_color(rake::theme::current::<Theme>().notice_ink).text_size(px(11.5)).font_weight(FontWeight::MEDIUM).focus_visible(|s|s.border_2().border_color(rake::theme::current::<Theme>().focus))}
                        on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::AllowDiskAccess))}>"Open Settings"</button>
                </section>
            }.into_any_element(),
            ContentRow::Empty=>rake::view! {
                <p class="p-4" wrap style={|s|s.text_color(rake::theme::current::<Theme>().muted)}>{if self.state.busy() {"Looking for package caches and old build output…"} else if !self.state.message.is_empty() {self.state.message.as_str()} else {"No matching files on this disk. Select another disk or add an SSH host."}}</p>
            }.into_any_element(),
            ContentRow::Skipped(index)=>{
                let skipped=&self.state.report.as_ref().expect("report row").skipped[index];
                rake::view! {<p wrap class="px-4 py-2" style={|s|s.font_family("Geist Mono").text_size(px(11.)).text_color(rake::theme::current::<Theme>().muted)}>{format!("{} — {}",skipped.path.display(),skipped.reason)}</p>}.into_any_element()
            },
        };
        gpui::div()
            .id(SharedString::from(format!("virtual-{key}")))
            .track_focus(&focus)
            .role(gpui::accesskit::Role::ListItem)
            .aria_position_in_set(index + 1)
            .aria_size_of_set(self.rows.len())
            .child(content)
            .into_any_element()
    }

    fn icon(&self, name: &str, size: f32) -> gpui::AnyElement {
        self.icons
            .get(name)
            .map(|icon| {
                gpui::img(icon.clone())
                    .w(px(size))
                    .h(px(size))
                    .into_any_element()
            })
            .unwrap_or_else(|| gpui::div().w(px(size)).h(px(size)).into_any_element())
    }

    fn checkbox(
        &self,
        id: String,
        category: Category,
        label: String,
        selection: (Vec<String>, usize),
        item: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let (ids, selected) = selection;
        let theme = *rake::theme::current::<Theme>();
        let color = theme.category(category);
        let on = selected != ids.len();
        let mixed = selected > 0 && on;
        let size = if item { 13. } else { 15. };
        rake::view! {
            <button id={SharedString::from(id)} aria-label={label} disabled={self.state.busy() || self.state.plan.is_some() || ids.is_empty()}
                role={gpui::accesskit::Role::CheckBox}
                style={move |s| {let s=s.w(px(24.)).h(px(24.)).items_center().aria_toggled(if mixed {gpui::accesskit::Toggled::Mixed} else if selected>0 {gpui::accesskit::Toggled::True} else {gpui::accesskit::Toggled::False}).focus_visible(|s|s.border_1().border_color(theme.accent).rounded(px(4.))); if item {s.justify_center()} else {s.justify_start()}}}
                on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::Select {ids:ids.clone(),on}))}>
                <div style={move |s|s.w(px(size)).h(px(size)).rounded(px(4.)).border(px(1.5)).border_color(if selected>0 {color} else {theme.control_border}).bg(if selected>0 {color} else {theme.surface}).text_color(theme.surface).items_center().justify_center()}>
                    {if mixed {glyph(Glyph::Dash,10.,theme.surface)} else if selected>0 {glyph(Glyph::Check,if item {9.} else {10.},theme.surface)} else {gpui::div().into_any_element()}}
                </div>
            </button>
        }.into_any_element()
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let mut groups = Vec::new();
        let mut hosts: Vec<_> = self.state.hosts.iter().collect();
        hosts.sort_by_key(|(id, _)| id.as_str() != "local");
        for (host_id, host) in hosts {
            let mut disks = Vec::new();
            for (index, volume) in host.volumes.iter().enumerate() {
                let selected = &self.state.host == host_id && self.state.root == volume.mount;
                let scanning = selected && self.state.phase == Phase::Scanning;
                let host_id = host_id.clone();
                let root = volume.mount.clone();
                let name = volume.name.clone();
                let ratio = if volume.capacity.0 == 0 {
                    0.
                } else {
                    (volume.capacity.0.saturating_sub(volume.free.0)) as f32
                        / volume.capacity.0 as f32
                };
                let medium = match volume.kind {
                    VolumeKind::Ssd => "SSD",
                    VolumeKind::Hdd => "HDD",
                    VolumeKind::Network => "NET",
                    VolumeKind::Unknown => "DISK",
                };
                let color = if scanning {
                    theme.medium(volume.kind)
                } else {
                    theme.hdd
                };
                let drive = if volume.kind == VolumeKind::Hdd {
                    "drive-hdd"
                } else {
                    "drive-ssd"
                };
                disks.push(rake::view! {
                    <button id={SharedString::from(format!("disk-{host_id}-{index}"))} aria-label={format!("Open {}",volume.name)} disabled={self.state.busy() || self.state.plan.is_some()}
                        style={move |s|s.w_full().flex_row().items_center().gap(px(10.)).pt(px(4.)).pr(px(9.)).pb(px(4.)).pl(px(4.)).rounded(px(10.)).border_1().border_color(if selected {theme.card_border} else {theme.sidebar}).bg(if selected {theme.surface} else {theme.sidebar}).aria_selected(selected).shadow(if selected {vec![gpui::BoxShadow {inset:false,color:gpui::Hsla::from(theme.ink.opacity(0.06)),offset:gpui::point(px(0.),px(1.)),blur_radius:px(2.),spread_radius:px(0.)}]} else {vec![]}).focus_visible(|s|s.border_color(theme.accent))}
                        on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::OpenDisk {host:host_id.clone(),root:root.clone(),name:name.clone()}))}>
                        <div class="relative" style={|s|s.w(px(26.)).h(px(26.)).flex_shrink_0()}>
                            {gpui::img(Arc::clone(&self.icons[drive])).w(px(26.)).h(px(26.)).grayscale(!scanning)}
                            <span class="absolute" style={move |s|s.bottom(px(-2.)).right(px(-6.)).h(px(13.)).text_size(px(7.)).line_height(px(10.)).font_weight(FontWeight::SEMIBOLD).bg(color).text_color(theme.surface).border_1().border_color(theme.surface).rounded(px(3.)).px(px(3.))}>{medium}</span>
                        </div>
                        <div class="flex-1 min-w-0" style={|s|s.gap(px(4.))}>
                            <p ellipsis style={|s|s.font_weight(FontWeight::MEDIUM)}>{volume.name.clone()}</p>
                            <div class="flex-row w-full" style={|s|s.h(px(4.)).gap(px(2.))}>
                                <div style={move |s|s.h_full().flex_grow(ratio.max(0.0001)).flex_basis(px(0.)).rounded(px(2.)).bg(color)}/>
                                <div style={move |s|s.h_full().flex_grow((1.-ratio).max(0.0001)).flex_basis(px(0.)).rounded(px(2.)).bg(theme.track)}/>
                            </div>
                            <div tooltip={tooltip(format!("{} free of {}",volume.free,volume.capacity))} class="flex-row min-w-0 overflow-hidden" style={|s|s.items_baseline().text_size(px(11.5)).text_color(theme.muted)}>
                                <p style={|s|s.flex_shrink_0().font_family("Geist Mono").text_size(px(11.)).text_color(theme.secondary)}>{space_label(volume.free)}</p>
                                <p style={|s|s.flex_shrink_0()}>" free of "</p>
                                <p style={|s|s.flex_shrink_0().font_family("Geist Mono").text_size(px(11.))}>{space_label(volume.capacity)}</p>
                            </div>
                        </div>
                    </button>
                }.into_any_element());
            }
            groups.push(rake::view! {
                <section id={SharedString::from(format!("host-{}",host.machine.id))} style={|s|s.gap(px(4.))}>
                    <header class="flex-row items-center" style={|s|s.gap(px(6.)).px(px(16.)).pb(px(2.)).text_size(px(11.5)).text_color(theme.muted)}>
                        <p ellipsis class="flex-1 min-w-0" style={|s|s.font_weight(FontWeight::MEDIUM).text_color(theme.secondary)}>{host.machine.name.clone()}</p>
                        <span>{if host.machine.ssh.is_some() {"SSH"} else {"Local"}}</span>
                    </header>
                    {gpui::div().flex().flex_col().gap(px(2.)).px(px(8.)).children(disks)}
                </section>
            }.into_any_element());
        }
        rake::view! {
            <aside style={|s|s.w(px(216.)).flex_shrink_0().bg(theme.sidebar).border_r_1().border_color(theme.border)}>
                <header class="flex-row items-center justify-end" style={|s|s.h(px(52.)).pl(px(16.)).pr(px(12.)).flex_shrink_0()}>
                    <button id="hide-sidebar" aria-label="Hide sidebar" style={|s|s.w(px(28.)).h(px(28.)).rounded(px(6.)).items_center().justify_center().focus_visible(|s|s.border_1().border_color(theme.accent))} on:click={cx.listener(|this,_,_,cx|{this.sidebar=false;cx.notify();})}>{self.icon("sidebar",17.)}</button>
                </header>
                <div id="machine-list" class="flex-1 overflow-y-scroll">{gpui::div().flex().flex_col().gap(px(14.)).children(groups)}</div>
                <button id="add-host" focus={&self.add_host_focus} disabled={self.state.busy() || self.state.plan.is_some()} style={|s|s.m(px(8.)).h(px(32.)).rounded(px(8.)).border_1().border_color(theme.dashed).border_dashed().flex_row().items_center().justify_center().gap(px(6.)).text_size(px(12.)).text_color(theme.secondary).focus_visible(|s|s.border_color(theme.accent))} aria-label="Add disk or SSH host"
                    on:click={cx.listener(|this,_,window,cx|{this.connecting=true;this.host_input.clear();this.host_focus.focus(window,cx);cx.notify();})}>{glyph(Glyph::Plus,12.,theme.secondary)}"Add disk or SSH host"</button>
            </aside>
        }.into_any_element()
    }

    fn cell_bar(&self, width: f32) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        if let Some(report) = &self.state.report
            && !report.restored
        {
            let total = report.freed.0.saturating_add(report.trashed.0);
            let ratio = if total == 0 {
                0.
            } else {
                report.freed.0 as f32 / total as f32
            };
            return rake::view! {
                <section class="px-4 pb-4" style={|s|s.gap(px(10.))} aria-label="Cleaned space and recoverable Trash">
                    <div class="w-full" style={|s|s.h(px(30.)).rounded(px(4.)).overflow_hidden().bg(theme.chip)}>
                        <div style={move |s|s.h_full().w(gpui::relative(ratio)).rounded(px(4.)).bg(theme.success)}/>
                    </div>
                    <div class="flex-row items-center gap-2" style={|s|s.text_size(px(11.5))}>
                        <span style={|s|s.w(px(8.)).h(px(8.)).rounded(px(3.)).bg(theme.success)}/><span>"Freed by tools"</span><span style={|s|s.font_family("Geist Mono")}>{report.freed.to_string()}</span>
                        <span style={|s|s.w(px(8.)).h(px(8.)).rounded(px(3.)).bg(theme.chip)}/><span>"In Trash"</span><span style={|s|s.font_family("Geist Mono")}>{report.trashed.to_string()}</span>
                    </div>
                </section>
            }.into_any_element();
        }
        let totals = Category::ALL.map(|category| {
            self.state
                .items
                .iter()
                .filter(|i| i.category == category && i.cleanable())
                .fold(0u64, |n, i| n.saturating_add(i.bytes.0))
        });
        let scale = cell_scale(&totals, width);
        let cell_bytes = scale.saturating_mul(1_000_000_000);
        let empty = !self.state.items.iter().any(Item::cleanable);
        let mut cells = Vec::new();
        let mut legends = Vec::new();
        for (index, category) in Category::ALL.into_iter().enumerate() {
            let total = totals[index];
            if total == 0 && !empty {
                continue;
            }
            let chosen = self
                .state
                .items
                .iter()
                .filter(|i| {
                    i.category == category
                        && i.cleanable()
                        && self.state.selection.0.contains(&i.id)
                })
                .fold(0u64, |n, i| n.saturating_add(i.bytes.0));
            let count = if total == 0 {
                0
            } else {
                crate::presentation::cell_count(total, cell_bytes)
            };
            let color = theme.category(category);
            let has_previous = !cells.is_empty();
            for i in 0..count {
                let picked = chosen.saturating_add(cell_bytes / 2) / cell_bytes;
                cells.push(
                    gpui::div()
                        .relative()
                        .flex_1()
                        .min_w(px(0.))
                        .h(px(30.))
                        .ml(px(if has_previous && i == 0 { 4. } else { 0. }))
                        .rounded(px(4.))
                        .overflow_hidden()
                        .bg(if i < picked {
                            color
                        } else {
                            color.opacity(0.2)
                        })
                        .into_any_element(),
                );
            }
            let short = match category {
                Category::PackageCaches => "Packages",
                Category::AgentSessions => "Agents",
                Category::TemporaryFiles => "Temp",
                _ => category.label(),
            };
            legends.push(rake::view! {
                <div id={SharedString::from(format!("legend-{category:?}"))} tooltip={tooltip(format!("{}: {} chosen / {} total",category.label(),Bytes(chosen),Bytes(total)))} class="flex-row items-center" style={|s|s.gap(px(6.)).text_size(px(11.5)).text_color(theme.secondary)}>
                    <span style={move |s|s.w(px(8.)).h(px(8.)).rounded(px(3.)).bg(color)}/>
                    <span>{short}</span>
                    <span style={|s|s.font_family("Geist Mono").text_color(theme.muted)}>{format!("{}/{}",chosen.saturating_add(500_000_000)/1_000_000_000,if total == 0 {0} else {crate::presentation::cell_count(total,1_000_000_000)})}</span>
                </div>
            }.into_any_element());
        }
        if empty {
            cells.extend((0..(width / 7.).floor().max(1.) as usize).map(|_| {
                gpui::div()
                    .flex_1()
                    .h(px(30.))
                    .rounded(px(4.))
                    .bg(theme.chip)
                    .into_any_element()
            }));
        }
        rake::view! {
            <section class="px-4" style={|s|s.pb(px(16.)).gap(px(10.))} aria-label="Selected and kept space by category">
                <div id="cell-bar" tooltip={tooltip(format!("Each cell represents {scale} GB. Solid color is selected; tinted color is kept."))} aria-label={format!("Disk cleanup summary, {scale} GB per cell")} class="flex-row w-full" style={|s|s.h(px(30.)).gap(px(2.)).overflow_hidden()}>{gpui::div().w_full().flex().flex_row().gap(px(2.)).children(cells)}</div>
                {gpui::div().flex().flex_row().flex_wrap().gap_y(px(6.)).gap_x(px(16.)).children(legends)}
            </section>
        }.into_any_element()
    }

    fn item(&self, row: &ItemRow<'_>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let item = row.items[0];
        let selected = row
            .items
            .iter()
            .filter(|i| i.cleanable() && self.state.selection.0.contains(&i.id))
            .count();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let note = if item.cleanable() {
            age_note(item, now)
        } else {
            "Read only".to_owned()
        };
        let icon = self
            .file_icons
            .get(&item.id)
            .map(|image| {
                gpui::img(image.clone())
                    .w(px(22.))
                    .h(px(22.))
                    .into_any_element()
            })
            .unwrap_or_else(|| self.icon(item.category.icon(), 22.));
        let chip = row.chip();
        let language = match item.rule.as_str() {
            "rust" | "cargo-shared" => "RS",
            "javascript" => "JS",
            "swift" => "SW",
            "python" => "PY",
            "jvm" => "JV",
            "worktree" => "GIT",
            _ => "",
        };
        let theme = *rake::theme::current::<Theme>();
        let bytes = if item.cleanable() || item.docker_usage.is_empty() {
            space_label(row.bytes())
        } else {
            String::new()
        };
        let line = list_row([
            gpui::div().into_any_element(),
            self.checkbox(format!("select-{}",item.id),item.category,format!("Select {}: {}",item.name,chip),(row.items.iter().filter(|i| i.cleanable()).map(|i|i.id.clone()).collect(),selected),true,cx),
            rake::view! {
                <div class="flex-row items-center min-w-0 w-full" style={|s|s.gap(px(8.))}>
                    <div class="relative" style={|s|s.w(px(22.)).h(px(22.)).flex_shrink_0()}>
                        {icon}
                        if !language.is_empty() {
                            <span class="absolute" style={|s|s.bottom(px(-3.)).right(px(-5.)).min_w(px(12.)).h(px(11.)).text_size(px(7.)).line_height(px(9.)).font_weight(FontWeight::SEMIBOLD).bg(theme.badge(language)).text_color(theme.surface).border_1().border_color(theme.surface).rounded(px(3.)).px(px(2.)).text_align(gpui::TextAlign::Center)}>{language}</span>
                        }
                    </div>
                    <p ellipsis tooltip={tooltip(item.path.display().to_string())} class="flex-1 min-w-0" style={|s|s.text_size(px(12.5))}>{item.name.clone()}</p>
                </div>
            }.into_any_element(),
            rake::view! {
                <div class="w-full min-w-0 flex-row items-center overflow-hidden">
                    if !language.is_empty() {
                        <p ellipsis tooltip={tooltip(format!("{}\n{}",row.items.iter().map(|i|i.path.display().to_string()).collect::<Vec<_>>().join("\n"),item.regenerate))} class="min-w-0" style={|s|s.font_family("Geist Mono").text_size(px(10.5)).px(px(6.)).py(px(1.)).rounded(px(5.)).bg(theme.chip).text_color(theme.secondary)}>{chip}</p>
                    }
                </div>
            }.into_any_element(),
            rake::view! {<p style={move |s|s.w(px(76.)).text_size(px(11.)).text_color(if item.stale {theme.tier(Tier::Rebuild)} else {theme.hdd})}>{note}</p>}.into_any_element(),
            rake::view! {<p style={|s|s.w_full().font_family("Geist Mono").text_size(px(12.)).text_color(theme.secondary).text_align(gpui::TextAlign::Right)}>{bytes}</p>}.into_any_element(),
            gpui::div().into_any_element(),
        ],28.).id(SharedString::from(format!("row-{}",item.id))).bg(theme.inset).into_any_element();
        if item.docker_usage.is_empty() {
            return line;
        }

        let details = item.docker_usage.iter().map(|usage| {
            let count = match (usage.active, usage.total) {
                (Some(active), Some(total)) => format!("{active} of {total} active"),
                (Some(active), None) => format!("{active} active"),
                (None, Some(total)) => format!("{total} total"),
                (None, None) => String::new(),
            };
            let size = usage.bytes.map_or_else(|| "Unknown".to_owned(), space_label);
            rake::view! {
                <div class="flex-row items-center" style={|s|s.h(px(22.)).gap(px(12.)).text_size(px(11.5)).text_color(theme.secondary)}>
                    <p class="flex-1 min-w-0" ellipsis>{usage.storage.label()}</p>
                    <p style={|s|s.text_color(theme.muted)}>{count}</p>
                    <p style={|s|s.w(px(76.)).font_family("Geist Mono").text_align(gpui::TextAlign::Right)}>{size}</p>
                </div>
            }.into_any_element()
        });
        gpui::div()
            .flex()
            .flex_col()
            .child(line)
            .child(
                gpui::div()
                    .id(SharedString::from(format!("docker-usage-{}", item.id)))
                    .aria_label("Docker-reported storage usage")
                    .flex()
                    .flex_col()
                    .pl(px(66.))
                    .pr(px(38.))
                    .pb(px(6.))
                    .children(details),
            )
            .into_any_element()
    }

    fn dismiss_host_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.connecting = false;
        self.add_host_focus.focus(window, cx);
        cx.notify();
    }

    fn connect_host(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.connecting || self.host_input.is_empty() || self.state.busy() {
            return;
        }
        cx.emit(Intent::Connect(self.host_input.clone()));
        self.dismiss_host_dialog(window, cx);
    }

    fn host_dialog(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let can_connect = !self.host_input.is_empty() && !self.state.busy();
        let dialog = rake::view! {
            <section id="add-host-dialog" role={gpui::accesskit::Role::Dialog} aria-label="Add disk or SSH host"
                style={|s|s.w_full().p(px(20.)).gap(px(14.)).rounded(px(12.)).border_1().border_color(theme.card_border).bg(theme.surface).text_color(theme.ink).shadow_lg()}>
                <p style={|s|s.text_size(px(16.)).font_weight(FontWeight::MEDIUM)}>"Add disk or SSH host"</p>
                <p wrap style={|s|s.text_size(px(12.)).text_color(theme.muted)}>"Connect an SSH host to browse its mounted disks."</p>
                <div style={|s|s.gap(px(6.))}>
                    <p style={|s|s.text_size(px(12.)).font_weight(FontWeight::MEDIUM)}>"SSH host"</p>
                    <button id="ssh-host" focus={&self.host_focus} aria-label="SSH host" role={gpui::accesskit::Role::TextInput}
                        style={|s|s.w_full().h(px(34.)).px(px(10.)).flex_row().items_center().justify_start().border_1().border_color(theme.control_border).rounded(px(6.)).font_family("Geist Mono").text_size(px(12.)).aria_value(self.host_input.clone()).focus_visible(|s|s.border_color(theme.accent))}
                        on:key-down={cx.listener(|this,event:&gpui::KeyDownEvent,window,cx| {
                            match event.keystroke.key.as_str() {
                                "backspace"=>{this.host_input.pop();},
                                "enter"=>this.connect_host(window,cx),
                                "v" if event.keystroke.modifiers.secondary(cx)=>{if let Some(text)=cx.read_from_clipboard().and_then(|i|i.text()) {this.host_input=text.trim().chars().filter(|c|c.is_ascii_alphanumeric()||"._-@:[]".contains(*c)).take(255).collect();}},
                                _ if !event.keystroke.modifiers.platform && !event.keystroke.modifiers.control && this.host_input.len()<255 && event.keystroke.key_char.as_deref().unwrap_or(&event.keystroke.key).len()==1=>{let key=event.keystroke.key_char.as_deref().unwrap_or(&event.keystroke.key);if key.bytes().all(|b|b.is_ascii_alphanumeric()||b"._-@:[]".contains(&b)) {this.host_input.push_str(key);}},
                                _=>return,
                            }
                            window.prevent_default();cx.stop_propagation();cx.notify();
                        })}>{if self.host_input.is_empty() {"user@host".to_owned()} else {format!("{}│",self.host_input)}}</button>
                </div>
                <p wrap style={|s|s.text_size(px(11.)).text_color(theme.muted)}>"Uses your SSH configuration and agent. The rdisk agent is uploaded if needed."</p>
                <div class="flex-row justify-end gap-2">
                    <button id="cancel-add-host" focus={&self.host_cancel_focus}
                        style={|s|s.h(px(30.)).px(px(12.)).rounded(px(8.)).border_1().border_color(theme.control_border).focus_visible(|s|s.border_color(theme.accent))}
                        on:click={cx.listener(|this,_,window,cx|this.dismiss_host_dialog(window,cx))}>"Cancel"</button>
                    <button id="connect-ssh" focus={&self.host_connect_focus} disabled={!can_connect}
                        style={move |s|s.h(px(30.)).px(px(12.)).rounded(px(8.)).bg(if can_connect {theme.accent} else {theme.chip}).text_color(if can_connect {theme.surface} else {theme.muted}).font_weight(FontWeight::MEDIUM).focus_visible(|s|s.border_2().border_color(theme.focus))}
                        on:click={cx.listener(|this,_,window,cx|this.connect_host(window,cx))}>"Connect"</button>
                </div>
            </section>
        };
        gpui::div()
            .id("add-host-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim)
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.dismiss_host_dialog(window, cx),
                    "tab" => {
                        let handles = [
                            &this.host_focus,
                            &this.host_cancel_focus,
                            &this.host_connect_focus,
                        ];
                        let count = if this.host_input.is_empty() || this.state.busy() {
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
                    .on_mouse_down_out(cx.listener(
                        |this, event: &gpui::MouseDownEvent, window, cx| {
                            if event.button == gpui::MouseButton::Left {
                                this.dismiss_host_dialog(window, cx);
                                cx.stop_propagation();
                            }
                        },
                    ))
                    .child(crate::modal::modal(dialog)),
            )
            .into_any_element()
    }

    fn plan_sheet(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(plan) = &self.state.plan else {
            return gpui::div().into_any_element();
        };
        let theme = *rake::theme::current::<Theme>();
        let mut groups = Vec::new();
        for (index, tier) in [Tier::Safe, Tier::Rebuild, Tier::Review]
            .into_iter()
            .enumerate()
        {
            let items: Vec<_> = plan.items.iter().filter(|i| i.tier == tier).collect();
            let total = Bytes(items.iter().fold(0u64, |n, i| n.saturating_add(i.bytes.0)));
            let expanded = self.plan_groups.contains(&index);
            let label = match tier {
                Tier::Safe => "Safe",
                Tier::Rebuild => "Rebuild",
                Tier::Review => "Review",
            };
            groups.push(rake::view! {
                <section id={SharedString::from(format!("plan-tier-{index}"))}>
                    <button id={SharedString::from(format!("plan-expand-{index}"))} focus={&self.sheet_focus[index]} aria-label={format!("{label} paths")} aria-expanded={expanded}
                        style={move |s|s.w_full().h(px(36.)).flex_row().justify_start().gap(px(8.)).border_b_1().border_color(theme.divider).focus_visible(|s|s.bg(theme.inset))}
                        on:click={cx.listener(move |this,_,_,cx|{if !this.plan_groups.insert(index) {this.plan_groups.remove(&index);}cx.notify();})}>
                        {glyph(Glyph::Chevron(expanded),12.,theme.muted)}
                        <span class="flex-1" style={move |s|s.font_weight(FontWeight::MEDIUM).text_color(theme.tier(tier))}>{label}</span>
                        <span style={|s|s.font_family("Geist Mono").text_size(px(12.5))}>{total.to_string()}</span>
                    </button>
                    if expanded {
                        for item in items {
                            <div id={SharedString::from(format!("plan-path-{}",item.id))} class="gap-1 py-2" style={|s|s.border_b_1().border_color(theme.divider)}>
                                <p wrap style={|s|s.font_family("Geist Mono").text_size(px(11.5))}>{item.path.display().to_string()}</p>
                                <p style={|s|s.text_size(px(11.)).text_color(theme.muted)}>{format!("{} · {}",item.bytes,if matches!(item.action,CleanAction::Trash) {"Move to Trash"} else {"Permanent tool cleaner"})}</p>
                            </div>
                        }
                    }
                </section>
            }.into_any_element());
        }
        let id = plan.id.clone();
        let sheet = rake::view! {
                <section id="clean-plan-sheet" role={gpui::accesskit::Role::Dialog} aria-label="Review clean plan"
                    style={|s|s.w(px(560.)).max_w(gpui::relative(0.94)).max_h_full().p(px(16.)).gap(px(12.)).rounded(px(12.)).border_1().border_color(theme.card_border).bg(theme.surface).text_color(theme.ink).font_family("Geist").text_size(px(13.)).font_weight(FontWeight::NORMAL).shadow_lg()}
                    on:key-down={cx.listener(|this,event:&gpui::KeyDownEvent,window,cx| {
                        match event.keystroke.key.as_str() {
                            "escape"=>cx.emit(Intent::DismissPlan),
                            "tab"=>{
                                let current=this.sheet_focus.iter().position(|f|f.is_focused(window)).unwrap_or(3);
                                let next=(current+if event.keystroke.modifiers.shift {4} else {1})%5;
                                this.sheet_focus[next].focus(window,cx);
                            },
                            _=>return,
                        }
                        window.prevent_default();cx.stop_propagation();
                    })}>
                    <header class="flex-row items-center gap-2">
                        <p class="flex-1" style={|s|s.font_weight(FontWeight::MEDIUM).text_size(px(15.))}>"Review clean plan"</p>
                        <p style={|s|s.font_family("Geist Mono").text_size(px(12.5))}>{plan.bytes.to_string()}</p>
                    </header>
                    <p wrap style={|s|s.text_size(px(12.)).text_color(theme.muted)}>"Only these paths will be cleaned. Trash moves can be undone; tool cleaners are permanent."</p>
                    <div id="plan-paths" class="min-h-0 overflow-y-scroll" style={|s|s.max_h(px(300.))}>{gpui::div().flex().flex_col().children(groups)}</div>
                    <div class="flex-row items-center justify-end gap-2">
                        <button id="dismiss-plan" focus={&self.sheet_focus[3]} style={|s|s.h(px(30.)).px(px(12.)).rounded(px(8.)).border_1().border_color(theme.control_border).focus_visible(|s|s.border_color(theme.accent))}
                            on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::DismissPlan))}>"Cancel"</button>
                        <button id="confirm-clean" focus={&self.sheet_focus[4]} disabled={self.state.busy()} style={|s|s.h(px(30.)).px(px(12.)).rounded(px(8.)).bg(theme.accent).text_color(theme.surface).font_weight(FontWeight::MEDIUM).focus_visible(|s|s.border_2().border_color(theme.focus))}
                            on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::Clean(id.clone())))}>"Confirm Clean"</button>
                    </div>
                </section>
        };
        gpui::div()
            .id("plan-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(52.))
            .pb(px(16.))
            .bg(theme.scrim)
            .occlude()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.stop_propagation()),
            )
            .child(crate::modal::modal(sheet))
            .into_any_element()
    }

    fn category(&self, category: Category, cx: &mut Context<Self>) -> gpui::AnyElement {
        let items: Vec<_> = self
            .state
            .items
            .iter()
            .filter(|i| i.category == category)
            .collect();
        let ids: Vec<_> = items
            .iter()
            .filter(|i| i.cleanable())
            .map(|i| i.id.clone())
            .collect();
        let selected = ids
            .iter()
            .filter(|id| self.state.selection.0.contains(*id))
            .count();
        let bytes = Bytes(items.iter().fold(0u64, |n, i| n.saturating_add(i.bytes.0)));
        let expanded = self.expanded.contains(&category);
        let tier = if items
            .iter()
            .any(|i| i.cleanable() && i.tier == Tier::Review)
        {
            Tier::Review
        } else if items.iter().any(|i| i.tier == Tier::Rebuild) {
            Tier::Rebuild
        } else {
            Tier::Safe
        };
        let (risk, risk_color) = if ids.is_empty() {
            ("", rake::theme::current::<Theme>().muted)
        } else if self.state.cleaning == Some(category) {
            ("CLEANING", rake::theme::current::<Theme>().accent)
        } else {
            match tier {
                Tier::Safe => ("SAFE", rake::theme::current::<Theme>().tier(Tier::Safe)),
                Tier::Rebuild => (
                    "REBUILD",
                    rake::theme::current::<Theme>().tier(Tier::Rebuild),
                ),
                Tier::Review => ("REVIEW", rake::theme::current::<Theme>().tier(Tier::Review)),
            }
        };
        let theme = *rake::theme::current::<Theme>();
        list_row([
            self.checkbox(format!("select-{category:?}"),category,format!("Select {}",category.label()),(ids,selected),false,cx),
            self.icon(category.icon(),26.),
            rake::view! {
                <button id={SharedString::from(format!("expand-{category:?}"))} aria-label={format!("{} details",category.label())} aria-expanded={expanded} disabled={self.state.plan.is_some() || items.is_empty()} class="w-full min-w-0 flex-row" style={|s|s.items_baseline().gap(px(8.)).justify_start().focus_visible(|s|s.bg(theme.inset))}
                    on:click={cx.listener(move |this,_,_,cx|this.toggle_category(category,cx))}>
                    <p style={|s|s.flex_shrink_0().font_weight(FontWeight::MEDIUM).text_size(px(13.5))}>{category.label()}</p>
                    <p ellipsis class="min-w-0" style={|s|s.text_color(theme.muted).text_size(px(12.))}>{rdisk_rules::category_description(category)}</p>
                </button>
            }.into_any_element(),
            gpui::div().into_any_element(),
            rake::view! {<span style={move |s|s.text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(risk_color)}>{risk}</span>}.into_any_element(),
            rake::view! {<p style={|s|s.w_full().font_family("Geist Mono").text_size(px(12.5)).text_align(gpui::TextAlign::Right)}>{space_label(bytes)}</p>}.into_any_element(),
            rake::view! {<button id={SharedString::from(format!("chevron-{category:?}"))} aria-label={format!("Toggle {} details",category.label())} aria-expanded={expanded} disabled={self.state.plan.is_some() || items.is_empty()} style={|s|s.w_full().h(px(28.)).items_center().justify_end().focus_visible(|s|s.border_1().border_color(theme.accent))} on:click={cx.listener(move |this,_,_,cx|this.toggle_category(category,cx))}>{glyph(Glyph::Chevron(expanded),11.,theme.disclosure)}</button>}.into_any_element(),
        ],37.).id(SharedString::from(format!("category-{category:?}"))).border_b_1().border_color(theme.divider).into_any_element()
    }
}

impl Render for DiskView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI clears height hints on the first layout and whenever width changes.
        // Restore estimates after that layout so unvisited rows remain scrollable.
        cx.defer_in(window, |this, _, cx| {
            let width = this.list.viewport_bounds().size.width;
            if width != this.list_width {
                this.list_width = width;
                this.list = this.list.clone().with_uniform_item_height(px(28.));
                cx.notify();
            }
        });
        let next_plan = self.state.plan.as_ref().map(|p| p.id.clone());
        if next_plan != self.sheet_plan {
            if next_plan.is_some() {
                self.connecting = false;
                self.sheet_focus[3].focus(window, cx);
            } else if self.sheet_plan.is_some() {
                self.clean_focus.focus(window, cx);
            }
            self.sheet_plan = next_plan;
        }
        let busy = self.state.busy();
        let quick_results = self.state.scan_mode == rdisk_model::ScanMode::Quick
            && self.state.phase == Phase::Ready;
        let can_deep_scan = !self.state.root.as_os_str().is_empty()
            && !busy
            && (self.state.scan_mode == rdisk_model::ScanMode::Quick
                || matches!(self.state.phase, Phase::Idle | Phase::Failed));
        let chosen = self.state.selection.bytes(&self.state.items);
        // Native macOS window controls remain in the title row when the sidebar is hidden.
        let titlebar_inset = if cfg!(target_os = "macos") && !self.sidebar {
            96.
        } else {
            16.
        };
        let status = match self.state.phase {
            Phase::Idle => "Ready to scan",
            Phase::Scanning => "Scanning…",
            Phase::Cleaning => "Cleaning…",
            Phase::Cleaned => "Cleanup complete",
            Phase::Failed => "Request failed",
            Phase::Ready if self.state.items.is_empty() => "No cleanable items found",
            Phase::Ready => "Ready to clean",
        };
        rake::view! {
            <main id="rdisk" class="size-full flex-row relative" tab-navigation style={|s|s.bg(rake::theme::current::<Theme>().surface).text_color(rake::theme::current::<Theme>().ink).font_family("Geist").text_size(px(13.)).font_weight(FontWeight::NORMAL).font_features(gpui::FontFeatures(Arc::new(vec![("tnum".into(),1)]))).line_height(gpui::relative(1.35))}>
                if self.sidebar { {self.sidebar(cx)} }
                <section class="flex-1 min-w-0">
                    <header class="flex-row items-center px-4" style={move |s|s.gap(px(12.)).h(px(52.)).pl(px(titlebar_inset)).flex_shrink_0()}>
                        if !self.sidebar {<button id="show-sidebar" aria-label="Show sidebar" class="px-2" on:click={cx.listener(|this,_,_,cx|{this.sidebar=true;cx.notify();})}>{self.icon("sidebar",17.)}</button>}
                        <p ellipsis class="flex-1 min-w-0" style={|s|s.text_size(px(15.)).font_weight(FontWeight::MEDIUM)}>{self.state.disk_name.clone()}</p>
                        if quick_results {
                            <p id="quick-results" style={|s|s.text_size(px(11.)).text_color(rake::theme::current::<Theme>().muted)}>"Quick results"</p>
                        }
                        if !matches!(self.state.phase,Phase::Idle|Phase::Scanning|Phase::Failed) && (self.state.phase!=Phase::Ready || self.state.report.is_some()) {
                        <p ellipsis style={|s|s.max_w(px(190.)).text_size(px(11.)).text_color(rake::theme::current::<Theme>().muted)}>{if let Some(report)=&self.state.report {if report.restored {format!("Restored {} items",report.completed.len())} else {format!("{} freed · {} in Trash",report.freed,report.trashed)}} else if self.state.message.is_empty() {status.to_owned()} else {self.state.message.clone()}}</p>
                        }
                        if self.state.report.as_ref().is_some_and(|r|r.undo_available) {
                            <button id="undo" disabled={busy} style={|s|s.text_size(px(11.5)).p(px(4.))} on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Undo))}>"Undo"</button>
                        }
                        if can_deep_scan {
                            <button id="deep-scan" disabled={self.state.plan.is_some()}
                                style={|s|s.h(px(30.)).px(px(10.)).rounded(px(8.)).border_1().border_color(rake::theme::current::<Theme>().control_border).focus_visible(|s|s.border_2().border_color(rake::theme::current::<Theme>().focus))}
                                on:click={cx.listener(|this,_,_,cx|cx.emit(Intent::Scan {host:this.state.host.clone(),root:this.state.root.clone(),name:this.state.disk_name.clone(),mode:rdisk_model::ScanMode::Deep}))}>"Deep Scan"</button>
                        }
                        if self.state.phase==Phase::Scanning {
                            <button id="cancel-scan" focus={&self.clean_focus} aria-label="Stop scanning"
                                style={|s|s.h(px(30.)).px(px(14.)).rounded(px(8.)).bg(rake::theme::current::<Theme>().danger).text_color(rake::theme::current::<Theme>().surface).font_weight(FontWeight::MEDIUM).focus_visible(|s|s.border_2().border_color(rake::theme::current::<Theme>().focus))}
                                on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Cancel))}>"Stop"</button>
                        } else if matches!(self.state.phase,Phase::Idle|Phase::Failed) {
                            <button id="scan" focus={&self.clean_focus} aria-label="Scan selected disk" disabled={self.state.root.as_os_str().is_empty()}
                                style={|s|s.h(px(30.)).px(px(14.)).rounded(px(8.)).bg(rake::theme::current::<Theme>().accent).text_color(rake::theme::current::<Theme>().surface).font_weight(FontWeight::MEDIUM).focus_visible(|s|s.border_2().border_color(rake::theme::current::<Theme>().focus))}
                                on:click={cx.listener(|this,_,_,cx|cx.emit(Intent::Scan {host:this.state.host.clone(),root:this.state.root.clone(),name:this.state.disk_name.clone(),mode:rdisk_model::ScanMode::Quick}))}>"Scan"</button>
                        } else {
                        <button id="clean" focus={&self.clean_focus} aria-label="Review clean plan"
                            disabled={busy || self.state.plan.is_some() || self.state.selection.0.is_empty()}
                            style={|s|s.h(px(30.)).px(px(14.)).rounded(px(8.)).bg(rake::theme::current::<Theme>().accent).text_color(rake::theme::current::<Theme>().surface).font_weight(FontWeight::NORMAL).focus_visible(|s|s.border_2().border_color(rake::theme::current::<Theme>().focus))}
                            on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::Plan))}>
                            {format!("Clean {}",space_label(chosen))}
                        </button>
                        }
                    </header>
                    if self.state.phase==Phase::Failed && !self.state.items.is_empty() {
                        <p id="request-error" wrap role={gpui::accesskit::Role::Status}
                            class="mx-4 mb-2 rounded-lg"
                            tooltip={tooltip(self.state.message.clone())}
                            style={|s|s.max_h(px(84.)).overflow_hidden().p(px(10.)).bg(rake::theme::current::<Theme>().notice_surface).text_size(px(12.)).text_color(rake::theme::current::<Theme>().notice_ink)}>{self.state.message.clone()}</p>
                    }
                    {self.cell_bar((f32::from(window.viewport_size().width)-if self.sidebar {216.} else {0.}-32.).max(1.))}
                    <div id="content" class="flex-1 min-h-0" focus={&self.list_focus} role={gpui::accesskit::Role::List} aria-label="Scan results"
                        on:key-down={cx.listener(|this,event:&gpui::KeyDownEvent,window,cx| {
                            if event.keystroke.modifiers.modified() {return;}
                            let page=this.list.viewport_bounds().size.height.max(px(28.));
                            match event.keystroke.key.as_str() {
                                "up"=>this.list.scroll_by(px(-28.)),
                                "down"=>this.list.scroll_by(px(28.)),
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

                </section>
                if self.connecting { {self.host_dialog(cx)} }
                if self.state.plan.is_some() { {self.plan_sheet(cx)} }
            </main>
        }
    }
}

fn list_row(children: [gpui::AnyElement; 7], height: f32) -> gpui::Div {
    const TRACKS: [Option<f32>; 7] = [
        Some(24.),
        Some(30.),
        None,
        Some(104.),
        Some(64.),
        Some(70.),
        Some(22.),
    ];
    gpui::div()
        .flex()
        .flex_row()
        .items_center()
        .w_full()
        .h(px(height))
        .px(px(16.))
        .children(children.into_iter().zip(TRACKS).map(|(child, width)| {
            let track = gpui::div().flex().flex_row().items_center().min_w(px(0.));
            let track = if let Some(width) = width {
                track.w(px(width)).flex_shrink_0()
            } else {
                track.flex_1()
            };
            track.child(child)
        }))
}

struct Hint(String);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        rake::view! {<p wrap class="p-2 rounded-md border" style={|s|s.max_w(px(380.)).bg(rake::theme::current::<Theme>().surface).text_color(rake::theme::current::<Theme>().ink).text_size(px(11.))}>{self.0.clone()}</p>}
    }
}
fn tooltip(text: String) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    move |_, cx| cx.new(|_| Hint(text.clone())).into()
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
