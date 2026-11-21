//! Compact native layout, selection controls, and exact-plan confirmation.

mod map;
mod navigation;

use crate::glyph::{Glyph, glyph};
use crate::icon_cache::IconCache;
use crate::matrix::{Band, dots};
use crate::presentation::{
    CategoryTotal, ContentRow, ItemRow, age, category_totals, review_groups, space_label,
};
use crate::{Intent, Phase, State, Theme};
use rake::gpui::{
    self, AppContext, Context, EventEmitter, FontWeight, Image, ImageFormat, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window,
    px,
};
use rdisk_model::{Bytes, Category, CleanAction, ScanMode, Tool, Volume};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

const ITEM_HEIGHT: f32 = 36.;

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
    completed_open: bool,
    back_focus: gpui::FocusHandle,
    disk_menu_focus: gpui::FocusHandle,
    home_disk_focus: BTreeMap<DiskKey, gpui::FocusHandle>,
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
        let assets: [(&str, &[u8]); 4] = [
            (
                "internal",
                include_bytes!("../../../assets/icons/b-internal.svg"),
            ),
            (
                "external",
                include_bytes!("../../../assets/icons/b-external.svg"),
            ),
            (
                "remote",
                include_bytes!("../../../assets/icons/b-remote.svg"),
            ),
            ("add", include_bytes!("../../../assets/icons/b-add.svg")),
        ];
        let theme = *rake::theme::current::<Theme>();
        let channel = |value: f32| (value * 255.).round() as u8;
        let stroke = format!(
            "#{:02x}{:02x}{:02x}",
            channel(theme.secondary.r),
            channel(theme.secondary.g),
            channel(theme.secondary.b)
        );
        let mut view = Self {
            state,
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
            completed_open: false,
            back_focus: cx.focus_handle(),
            disk_menu_focus: cx.focus_handle(),
            home_disk_focus: BTreeMap::new(),
            connecting: false,
            host_input: String::new(),
            host_focus: cx.focus_handle(),
            add_host_focus: cx.focus_handle(),
            host_cancel_focus: cx.focus_handle(),
            host_connect_focus: cx.focus_handle(),
            icons: assets
                .into_iter()
                .map(|(name, bytes)| {
                    (
                        name,
                        Arc::new(Image::from_bytes(
                            ImageFormat::Svg,
                            String::from_utf8_lossy(bytes)
                                .replace("currentColor", &stroke)
                                .into_bytes(),
                        )),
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
        view.update_disk_focus(cx);
        view.update_totals();
        view.remember_disk();
        view.rebuild_rows(true, cx);
        view
    }

    /// Replaces the presentation snapshot; expansion survives streaming size updates.
    pub fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        let new_root = self.state.host != state.host || self.state.root != state.root;
        let reveal_skips = state.phase == Phase::Cleaned
            && state.report.as_ref().is_some_and(|report| {
                !report.skipped.is_empty()
                    && (self.state.phase != Phase::Cleaned
                        || self.state.report.as_ref() != Some(report))
            });
        let reset = new_root || reveal_skips;
        let same_membership =
            !reset && crate::presentation::same_row_membership(&self.state, &state);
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
        self.state = state;
        if inventory_changed {
            self.update_disk_focus(cx);
        }
        self.update_totals();
        self.remember_disk();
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
            self.rebuild_rows(reset, cx);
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
        if previous.as_deref() != Some(id) {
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
        self.update_totals();
        self.remember_disk();
        self.rebuild_rows(false, cx);
        self.list_focus.focus(window, cx);
        cx.notify();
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
                style={|s|s.w_full().p(px(20.)).gap(px(14.)).rounded(px(12.)).border_1().border_color(theme.control_border).bg(theme.surface).text_color(theme.ink).shadow_lg()}>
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

    fn disk_header(&self, inset: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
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
        rake::view! {
            <header class="flex-row items-center" style={|s|s.gap(px(10.)).h(px(52.)).pl(px(inset)).pr(px(16.)).flex_shrink_0()}>
                <button id="back-home" aria-label="Back to Home" focus={&self.back_focus}
                    style={|s|s.w(px(28.)).h(px(28.)).flex_shrink_0().rounded(px(7.)).bg(theme.fill).hover(|s|s.bg(theme.chip)).focus_visible(|s|s.border_1().border_color(theme.focus))}
                    on:click={cx.listener(|this,_,window,cx|{
                        this.home=true;
                        this.disk_menu=false;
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
                            this.disk_menu=false;
                            cx.notify();
                        })}>
                        {glyph(Glyph::Sparkle,13.,if self.map_view.active {theme.muted} else {theme.ink})}"Clean"
                    </button>
                    <button id="tab-map" role={gpui::accesskit::Role::Tab} disabled={self.state.root.as_os_str().is_empty()}
                        style={|s|disk_tab(s,theme,self.map_view.active).debug_selector(||"tab-map".into())}
                        on:click={cx.listener(|this,_,window,cx| {
                            this.map_view.active=true;
                            this.disk_menu=false;
                            if this.state.map.is_some() {this.map_view.keyboard.focus(window,cx);}
                            cx.notify();
                        })}>
                        {glyph(Glyph::Grid,13.,if self.map_view.active {theme.ink} else {theme.muted})}"Map"
                    </button>
                </div>
                <p ellipsis class="min-w-0 flex-1" role={gpui::accesskit::Role::Status}
                    style={|s|s.text_size(px(12.5)).text_color(color)}>{status}</p>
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
                        disabled={!ready || self.state.plan.is_some() || !self.totals.iter().any(|total|total.selected>0)}
                        style={|s|primary(s,theme).when(!ready || chosen==0,|s|s.bg(theme.chip).text_color(theme.muted))}
                        on:click={cx.listener(|this,_,_,cx| {
                            let excluded=this.excluded.get(&this.disk_key()).into_iter().flatten().cloned().collect();
                            cx.emit(Intent::Plan {excluded});
                        })}>{format!("Clean {}",space_label(Bytes(chosen)))}</button>
                }
            </header>
        }.into_any_element()
    }

    fn disk_matrix(&self) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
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
        let (capacity, free) = self.volume().map_or((0, 0), |volume| {
            (volume.capacity.0, volume.free.0.min(volume.capacity.0))
        });
        let selected = if scan || report.is_some() { 0 } else { chosen };
        let measured = selected
            .saturating_add(occupied)
            .saturating_add(freed)
            .saturating_add(trashed);
        let other = capacity.saturating_sub(free).saturating_sub(measured);
        let bands = [
            Band::new(freed, &theme.success, 1.9),
            Band::new(trashed, &theme.trash, 1.8),
            Band::new(selected, &theme.ink, 1.8),
            Band::new(occupied, &theme.muted, 1.8),
            Band {
                bytes: other,
                colors: if scan {
                    std::slice::from_ref(&theme.unmeasured)
                } else {
                    &theme.other
                },
                radius: if scan { 1.1 } else { 1.8 },
            },
            Band::new(free, &theme.free, 1.2),
        ];
        let head = scan.then(|| {
            let total = capacity.max(measured).max(1);
            (measured as f64 / total as f64) as f32
        });
        let bands = if capacity > 0 { bands.as_slice() } else { &[] };
        rake::view! {
            <section id="disk-matrix" aria-label={if scan {"Measured scan results"} else {"Disk usage"}} style={|s|s.px(px(24.)).pt(px(4.)).pb(px(20.)).gap(px(10.)).flex_shrink_0()}>
                {dots(theme,8,bands,head)}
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
            <div id={SharedString::from(format!("category-{category:?}"))} class="flex-row items-center"
                style={|s|s.h(px(32.)).gap(px(4.)).pl(px(8.)).pr(px(12.)).rounded(px(7.)).bg(if active {theme.inset} else {theme.surface}).hover(|s|s.bg(theme.inset))}>
                {self.checkbox(format!("select-{category:?}"),label,(total.eligible,total.selected),false,cx.listener(move |this,_,_,cx| {
                    let excluded=this.excluded.get(&this.disk_key());
                    let ids=this.state.items.iter().filter(|item|item.category==category && item.cleanable() && !excluded.is_some_and(|ids|ids.contains(&item.id))).map(|item|item.id.clone()).collect();
                    cx.emit(Intent::Select { ids, on:total.selected != total.eligible });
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
        rake::view! {
            <button id={SharedString::from(id)} aria-label={label} disabled={self.state.busy() || self.state.plan.is_some() || eligible == 0}
                role={gpui::accesskit::Role::CheckBox}
                style={|s|s.w(px(if item {19.} else {16.})).h(px(24.)).flex_shrink_0().aria_toggled(if mixed {gpui::accesskit::Toggled::Mixed} else if selected>0 {gpui::accesskit::Toggled::True} else {gpui::accesskit::Toggled::False}).focus_visible(|s|s.border_1().border_color(theme.focus).rounded(px(4.)))}
                on:click={on_click}>
                <div style={|s|s.w(px(size)).h(px(size)).rounded(px(4.)).border(px(if item {1.5} else {1.})).border_color(if selected>0 {theme.ink} else {theme.faint}).bg(if filled {theme.ink} else {theme.surface}).overflow_hidden().items_center().justify_center()}>
                    if mixed && !item {
                        <div class="self-start h-full" style={|s|s.w(px(3.)).bg(theme.ink)}/>
                    } else if selected>0 && item {
                        {glyph(if mixed {Glyph::Dash} else {Glyph::Check},9.,theme.surface)}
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
        rake::view! {
            <div id={SharedString::from(format!("row-{}",first.id))}
                style={|s|s.px(px(12.)).when(open,|s|s.my(px(2.)).pb(px(10.)).rounded(px(9.)).bg(theme.inset).gap(px(8.))).when(!open,|s|s.border_b_1().border_color(theme.divider))}>
                <div class="flex-row items-center" style={|s|s.h(px(if open {ITEM_HEIGHT} else {ITEM_HEIGHT-1.})).gap(px(8.))}>
                    {self.checkbox(format!("select-{}",first.id),format!("Select {}: {chip}",first.name),(eligible,selected),true,
                        cx.listener(move |_,_,_,cx|cx.emit(Intent::Select {ids:ids.clone(),on:selected != eligible})))}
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
                if open {
                    <div style={|s|s.pl(px(27.)).gap(px(7.))}>
                        {gpui::div().flex().flex_col().gap(px(7.)).children(folder_rows())}
                        if !first.docker_usage.is_empty() {
                            {gpui::div().id("docker-usage").aria_label("Docker-reported storage usage").flex().flex_col().children(docker_rows())}
                        }
                        if let Some(age)=last_activity {
                            <p style={|s|s.text_size(px(11.5)).text_color(theme.muted)}>{format!("Last activity {age} ago")}</p>
                        }
                    </div>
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
                            <p style={|s|s.font_family("Geist Mono").text_size(px(12.)).text_color(theme.muted)}>{format!("{selected} of {amount}")}</p>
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
        let Some(plan) = &self.state.plan else {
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
            let expanded = self.plan_groups.contains(&index);
            let total = group.bytes();
            rake::view! {
                <section id={SharedString::from(format!("plan-group-{index}"))}
                    style={|s|s.border_b_1().border_color(theme.divider)}>
                    <button id={SharedString::from(format!("plan-expand-{index}"))} focus={&self.sheet_focus[index]} aria-label={format!("{label}, {note}, {}",space_label(total))} aria-expanded={expanded}
                        style={|s|s.w_full().h(px(42.)).flex_row().justify_start().gap(px(10.)).rounded(px(6.)).focus_visible(|s|s.bg(theme.chip))}
                        on:click={cx.listener(move |this,_,_,cx|{if !this.plan_groups.insert(index) {this.plan_groups.remove(&index);}cx.notify();})}>
                        {glyph(Glyph::Chevron(expanded),11.,theme.muted)}
                        <p>{label}</p>
                        <p class="flex-1" style={|s|s.text_size(px(12.)).text_color(if trash {theme.muted} else {theme.notice_ink})}>{note}</p>
                        <p style={|s|s.font_family("Geist Mono").text_size(px(12.5))}>{space_label(total)}</p>
                    </button>
                    if expanded {
                        <div style={|s|s.pl(px(21.)).pb(px(8.))}>
                            for item in group.items {
                                <div id={SharedString::from(format!("plan-path-{}",item.id))} class="flex-row items-center"
                                    style={|s|s.h(px(26.)).gap(px(8.)).font_family("Geist Mono").text_size(px(11.5))}>
                                    <p ellipsis class="flex-1 min-w-0" tooltip={tooltip(format!("{}\n{}",tool_label(&item.action),item.path.display()))}
                                        style={|s|s.text_color(theme.secondary)}>{format!("{}{}",tool_label(&item.action),item.path.display())}</p>
                                    <p style={|s|s.text_color(theme.muted).flex_shrink_0()}>{space_label(item.bytes)}</p>
                                </div>
                            }
                        </div>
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
                    <button id="dismiss-plan" focus={&self.sheet_focus[2]} style={|s|outlined(s,theme)}
                        on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::DismissPlan))}>{if can_clean {"Cancel"} else {"Close"}}</button>
                    if can_clean {
                        <button id="confirm-clean" focus={&self.sheet_focus[3]} disabled={self.state.busy()} style={|s|primary(s,theme)}
                            on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::Clean(id.clone())))}>"Clean"</button>
                    }
                </div>
            </section>
        };
        gpui::div()
            .id("plan-backdrop")
            .absolute()
            .inset_0()
            .p(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim)
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(crate::modal::modal(sheet))
            .into_any_element()
    }
}

impl Render for DiskView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // GPUI clears height hints on the first layout and whenever width changes.
        // Restore estimates after that layout so unvisited rows remain scrollable.
        if !self.home && self.state.phase != Phase::Scanning {
            cx.defer_in(window, |this, _, cx| {
                let width = this.list.viewport_bounds().size.width;
                if width != this.list_width {
                    this.list_width = width;
                    this.list = this.list.clone().with_uniform_item_height(px(ITEM_HEIGHT));
                    cx.notify();
                }
            });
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
                        this.disk_menu=false;
                        this.disk_menu_focus.focus(window,cx);
                        window.prevent_default();cx.stop_propagation();cx.notify();
                    }
                })}>
                if self.home {
                    {self.home(inset,cx)}
                } else {
                    <section id="disk" class="size-full min-h-0">
                        {self.disk_header(inset,cx)}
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
                    if self.disk_menu && !self.state.busy() {
                        {self.disk_menu(inset,cx)}
                    }
                }
                if self.connecting { {self.host_dialog(cx)} }
                if self.state.plan.is_some() { {self.plan_sheet(cx)} }
            </main>
        }
    }
}

fn disk_tab<E: Styled + StatefulInteractiveElement + gpui::prelude::FluentBuilder>(
    style: E,
    theme: Theme,
    active: bool,
) -> E {
    style
        .aria_selected(active)
        .flex_row()
        .gap(px(7.))
        .h(px(26.))
        .pl(px(10.))
        .pr(px(12.))
        .rounded(px(6.))
        .text_size(px(12.5))
        .when(active, |s| s.bg(theme.chip).font_weight(FontWeight::MEDIUM))
        .when(!active, |s| {
            s.text_color(theme.muted).hover(|s| s.bg(theme.fill))
        })
        .focus_visible(|s| s.border_1().border_color(theme.focus))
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
        rake::view! {<p wrap class="p-2 rounded-md border" style={|s|s.max_w(px(380.)).bg(theme.inset).border_color(theme.control_border).text_color(theme.ink).text_size(px(11.))}>{self.0.clone()}</p>}
    }
}
fn tooltip(text: String) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    move |_, cx| cx.new(|_| Hint(text.clone())).into()
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
