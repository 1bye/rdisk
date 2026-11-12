//! Compact native layout, selection controls, and exact-plan confirmation.

use crate::{Intent, Phase, State, Theme};
use rake::gpui::{
    self, AppContext, Context, EventEmitter, FontWeight, Image, ImageFormat, IntoElement,
    ParentElement, Render, SharedString, Styled, Window, px, rgb,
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
    icons: BTreeMap<&'static str, Arc<Image>>,
    file_icons: BTreeMap<String, Arc<Image>>,
}

impl EventEmitter<Intent> for DiskView {}

impl DiskView {
    /// Creates a view without touching the filesystem or starting any services.
    pub fn new(state: State, cx: &mut Context<Self>) -> Self {
        let assets: [(&str, &[u8]); 10] = [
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
            ("laptop", include_bytes!("../../../assets/icons/laptop.svg")),
            ("server", include_bytes!("../../../assets/icons/server.svg")),
            (
                "hard-drive",
                include_bytes!("../../../assets/icons/hard-drive.svg"),
            ),
        ];
        Self {
            state,
            expanded: BTreeSet::new(),
            sidebar: true,
            connecting: false,
            host_input: String::new(),
            host_focus: cx.focus_handle(),
            icons: assets
                .into_iter()
                .map(|(name, bytes)| {
                    (
                        name,
                        Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec())),
                    )
                })
                .collect(),
            file_icons: BTreeMap::new(),
        }
    }

    /// Replaces the presentation snapshot; expansion survives streaming size updates.
    pub fn set_state(&mut self, state: State, cx: &mut Context<Self>) {
        self.state = state;
        cx.notify();
    }

    /// Supplies an OS-provided file icon obtained by the application's platform adapter.
    pub fn set_icon(&mut self, id: String, icon: Arc<Image>) {
        self.file_icons.insert(id, icon);
    }

    /// Whether an OS icon is already retained for this item.
    pub fn has_icon(&self, id: &str) -> bool {
        self.file_icons.contains_key(id)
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
        label: String,
        ids: Vec<String>,
        selected: usize,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let color = ids
            .first()
            .and_then(|id| self.state.items.iter().find(|i| &i.id == id))
            .map_or(0x6D4ED8, |i| i.category.color());
        let on = selected != ids.len();
        let mixed = selected > 0 && on;
        rake::view! {
            <button id={SharedString::from(id)} aria-label={label} disabled={self.state.busy() || ids.is_empty()}
                role={gpui::accesskit::Role::CheckBox}
                style={move |s|s.w(px(23.)).h(px(28.)).items_center().justify_center().aria_toggled(if mixed {gpui::accesskit::Toggled::Mixed} else if selected>0 {gpui::accesskit::Toggled::True} else {gpui::accesskit::Toggled::False}).focus_visible(|s|s.border_1().border_color(rgb(0x6D4ED8)).rounded(px(4.)))}
                on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::Select {ids:ids.clone(),on}))}>
                <div style={move |s|s.w(px(15.)).h(px(15.)).rounded(px(3.)).border_1().border_color(rgb(if selected>0 {color} else {0xCACAD1})).bg(rgb(if selected>0 {color} else {0xFFFFFF})).text_color(rgb(0xFFFFFF)).text_size(px(11.)).items_center().justify_center()}>
                    {if mixed {"−"} else if selected>0 {"✓"} else {""}}
                </div>
            </button>
        }.into_any_element()
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut groups = Vec::new();
        for (host_id, host) in &self.state.hosts {
            let mut disks = Vec::new();
            for (index, volume) in host.volumes.iter().enumerate() {
                let selected = &self.state.host == host_id && self.state.root == volume.mount;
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
                disks.push(rake::view! {
                    <button id={SharedString::from(format!("disk-{host_id}-{index}"))} aria-label={format!("Scan {}",volume.name)} disabled={self.state.busy()}
                        style={move |s|s.flex_row().gap(px(8.)).p(px(8.)).rounded(px(8.)).border_1().border_color(rgb(if selected {0xE2E2E7} else {0xF6F6F8})).bg(rgb(if selected {0xFFFFFF} else {0xF6F6F8})).aria_selected(selected).focus_visible(|s|s.border_color(rgb(0x6D4ED8)))}
                        on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::Scan {host:host_id.clone(),root:root.clone(),name:name.clone()}))}>
                        <div class="relative" style={|s|s.w(px(32.)).h(px(34.)).justify_center()}>
                            {self.icon("hard-drive",30.)}
                            <div class="absolute" style={|s|s.bottom(px(0.)).right(px(0.)).text_size(px(7.)).font_weight(FontWeight::SEMIBOLD).bg(rgb(0xEAEAF0)).rounded(px(2.)).px(px(2.))}>{medium}</div>
                        </div>
                        <div class="flex-1 min-w-0 gap-1">
                            <p ellipsis class="w-full" style={|s|s.text_size(px(13.)).font_weight(FontWeight::MEDIUM)}>{volume.name.clone()}</p>
                            <div class="w-full" style={|s|s.h(px(4.)).rounded(px(2.)).bg(rgb(0xE1E1E8))}>
                                <div style={move |s|s.h(px(4.)).w(gpui::relative(ratio)).rounded(px(2.)).bg(rgb(0xA6A2B5))}/>
                            </div>
                            <p ellipsis style={|s|s.font_family("Geist Mono").text_size(px(10.5)).text_color(rgb(0x777781))}>{format!("{:.1} GB free of {:.0}",volume.free.0 as f64/1_000_000_000.,volume.capacity.0 as f64/1_000_000_000.)}</p>
                        </div>
                    </button>
                }.into_any_element());
            }
            groups.push(rake::view! {
                <section id={SharedString::from(format!("host-{}",host.machine.id))} class="gap-2">
                    <header class="flex-row items-center gap-2" style={|s|s.h(px(28.)).text_size(px(11.5)).text_color(rgb(0x777781))}>
                        {self.icon(if host.machine.ssh.is_some() {"server"} else {"laptop"},18.)}
                        <p ellipsis class="flex-1">{host.machine.name.clone()}</p>
                        <span style={|s|s.text_color(rgb(0x0B7A59)).text_size(px(10.))}>{if host.machine.ssh.is_some() {"● SSH"} else {"● Local"}}</span>
                    </header>
                    {gpui::div().flex().flex_col().gap(px(8.)).children(disks)}
                </section>
            }.into_any_element());
        }
        rake::view! {
            <aside style={|s|s.w(px(216.)).flex_shrink_0().bg(rake::theme::current::<Theme>().sidebar).border_r_1().border_color(rake::theme::current::<Theme>().border)}>
                <header class="flex-row items-center justify-end px-4" style={|s|s.h(px(52.)).flex_shrink_0()}>
                    <button id="hide-sidebar" aria-label="Hide sidebar" class="px-2 py-1 rounded hover:opacity-70" on:click={cx.listener(|this,_,_,cx|{this.sidebar=false;cx.notify();})}>"◧"</button>
                </header>
                <div id="machine-list" class="flex-1 overflow-y-scroll px-4 gap-4">{gpui::div().flex().flex_col().gap(px(16.)).children(groups)}</div>
                <button id="add-host" disabled={self.state.busy()} class="m-4 p-2 rounded-md border hover:opacity-70" aria-label="Add disk or SSH host"
                    on:click={cx.listener(|this,_,window,cx|{this.connecting= !this.connecting;this.host_focus.focus(window,cx);cx.notify();})}>"＋ Add disk or SSH host"</button>
            </aside>
        }.into_any_element()
    }

    fn cell_bar(&self) -> gpui::AnyElement {
        let mut groups = Vec::new();
        let mut legends = Vec::new();
        for category in Category::ALL {
            let items: Vec<_> = self
                .state
                .items
                .iter()
                .filter(|i| i.category == category)
                .cloned()
                .collect();
            let total = items.iter().fold(0u64, |n, i| n.saturating_add(i.bytes.0));
            let chosen = self.state.selection.bytes(&items).0;
            if total == 0 {
                continue;
            }
            // shortcut: cap the strip at 4096 GB per category; virtualize for larger scans. Legends keep full totals.
            let cells = total.div_ceil(1_000_000_000);
            let color = category.color();
            let tint = tint(color);
            groups.push(
                gpui::div()
                    .flex()
                    .flex_row()
                    .gap(px(2.))
                    .children((0..cells.min(4096)).map(|index| {
                        gpui::div()
                            .w(px(8.))
                            .h(px(30.))
                            .flex_shrink_0()
                            .rounded(px(4.))
                            .bg(rgb(if index * 1_000_000_000 < chosen {
                                color
                            } else {
                                tint
                            }))
                    }))
                    .into_any_element(),
            );
            legends.push(rake::view! {
                <div id={SharedString::from(format!("legend-{category:?}"))} class="flex-row items-center gap-1" style={|s|s.text_size(px(10.5))}>
                    <span style={move |s|s.w(px(5.)).h(px(5.)).rounded(px(1.)).bg(rgb(color))}/>
                    <span>{category.label()}</span>
                    <span style={|s|s.font_family("Geist Mono").text_color(rake::theme::current::<Theme>().muted)}>{format!("{}/{}",Bytes(chosen),Bytes(total))}</span>
                </div>
            }.into_any_element());
        }
        rake::view! {
            <section class="px-4 pt-4 pb-2 gap-2" aria-label="Selected and kept space by category">
                <div id="cell-bar" class="flex-row overflow-x-scroll gap-1" style={|s|s.h(px(32.))}>
                    {gpui::div().flex().flex_row().gap(px(6.)).children(groups)}
                </div>
                {gpui::div().flex().flex_row().flex_wrap().gap(px(8.)).children(legends)}
            </section>
        }
        .into_any_element()
    }

    fn item(&self, item: &Item, cx: &mut Context<Self>) -> gpui::AnyElement {
        let selected = self.state.selection.0.contains(&item.id);
        let icon = self
            .file_icons
            .get(&item.id)
            .map(|image| {
                gpui::img(image.clone())
                    .w(px(20.))
                    .h(px(20.))
                    .into_any_element()
            })
            .unwrap_or_else(|| self.icon(item.category.icon(), 20.));
        let chip = item
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let language = match item.rule.as_str() {
            "rust" | "cargo-shared" => "RS",
            "javascript" => "JS",
            "swift" => "SW",
            "python" => "PY",
            "jvm" => "JV",
            "worktree" => "GIT",
            _ => "",
        };
        rake::view! {
            <div id={SharedString::from(format!("row-{}",item.id))} class="flex-row items-center gap-2 px-4" style={|s|s.h(px(28.)).bg(rake::theme::current::<Theme>().inset).text_size(px(12.))}>
                {self.checkbox(format!("select-{}",item.id),format!("Select {}: {}",item.name,item.path.display()),vec![item.id.clone()],usize::from(selected),cx)}
                <div class="relative" style={|s|s.w(px(26.)).flex_shrink_0()}>
                    {icon}
                    <span class="absolute" style={|s|s.bottom(px(-2.)).right(px(-2.)).text_size(px(7.)).font_weight(FontWeight::SEMIBOLD).bg(rake::theme::current::<Theme>().inset)}>{language}</span>
                </div>
                <p ellipsis tooltip={tooltip(item.path.display().to_string())} class="flex-1 min-w-0">{item.name.clone()}</p>
                <p ellipsis tooltip={tooltip(item.regenerate.clone())} style={|s|s.max_w(px(148.)).font_family("Geist Mono").text_size(px(10.5)).px(px(4.)).rounded(px(3.)).bg(rgb(0xEFEFF3))}>{chip}</p>
                <p style={move |s|s.w(px(86.)).text_size(px(10.5)).text_color(rgb(if item.stale {0xB4410B} else {0x777781}))}>{if item.stale {"Stale 30+ days"} else if item.activity.is_some() {"Active recently"} else {"Review details"}}</p>
                <p style={|s|s.w(px(72.)).font_family("Geist Mono").text_size(px(11.)).text_align(gpui::TextAlign::Right)}>{item.bytes.to_string()}</p>
                <span style={|s|s.w(px(10.))}/>
            </div>
        }.into_any_element()
    }

    fn categories(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut rows = Vec::new();
        for category in Category::ALL {
            let items: Vec<_> = self
                .state
                .items
                .iter()
                .filter(|i| i.category == category)
                .collect();
            if items.is_empty() {
                continue;
            }
            let ids: Vec<_> = items.iter().map(|i| i.id.clone()).collect();
            let selected = ids
                .iter()
                .filter(|id| self.state.selection.0.contains(*id))
                .count();
            let bytes = Bytes(items.iter().fold(0u64, |n, i| n.saturating_add(i.bytes.0)));
            let expanded = self.expanded.contains(&category);
            let tier = if items.iter().any(|i| i.tier == Tier::Review) {
                Tier::Review
            } else if items.iter().any(|i| i.tier == Tier::Rebuild) {
                Tier::Rebuild
            } else {
                Tier::Safe
            };
            let (risk, risk_color) = if self.state.cleaning == Some(category) {
                ("CLEANING", 0x6D4ED8)
            } else {
                match tier {
                    Tier::Safe => ("SAFE", 0x0B7A59),
                    Tier::Rebuild => ("REBUILD", 0xB4410B),
                    Tier::Review => ("REVIEW", 0x5B3FD6),
                }
            };
            rows.push(rake::view! {
                <div id={SharedString::from(format!("category-{category:?}"))}>
                    <div class="flex-row items-center gap-2 px-4" style={|s|s.h(px(36.)).border_b_1().border_color(rgb(0xF0F0F2))}>
                        {self.checkbox(format!("select-{category:?}"),format!("Select {}",category.label()),ids,selected,cx)}
                        {self.icon(category.icon(),26.)}
                        <button id={SharedString::from(format!("expand-{category:?}"))} aria-label={format!("{} details",category.label())} aria-expanded={expanded} class="flex-1 min-w-0 flex-row items-center gap-2"
                            style={|s|s.h(px(34.)).justify_start().focus_visible(|s|s.border_1().border_color(rake::theme::current::<Theme>().accent).rounded(px(4.)))}
                            on:click={cx.listener(move |this,_,_,cx|{if !this.expanded.insert(category) {this.expanded.remove(&category);}cx.notify();})}>
                            <p ellipsis style={|s|s.font_weight(FontWeight::MEDIUM).text_size(px(13.5))}>{category.label()}</p>
                            <p style={|s|s.text_color(rake::theme::current::<Theme>().muted).text_size(px(11.))}>{format!("{} items",items.len())}</p>
                        </button>
                        <span style={|s|s.font_family("Geist Mono").text_size(px(10.)).text_color(rake::theme::current::<Theme>().muted)}>{format!("{} folders",items.len())}</span>
                        <span style={move |s|s.w(px(54.)).text_size(px(10.)).text_color(rgb(risk_color))}>{risk}</span>
                        <span style={|s|s.w(px(72.)).font_family("Geist Mono").text_size(px(11.5)).text_align(gpui::TextAlign::Right)}>{bytes.to_string()}</span>
                        <span style={|s|s.w(px(10.)).text_color(rake::theme::current::<Theme>().muted)}>{if expanded {"⌄"} else {"›"}}</span>
                    </div>
                    if expanded { {gpui::div().flex().flex_col().children(items.iter().map(|item|self.item(item,cx)))} }
                </div>
            }.into_any_element());
        }
        gpui::div()
            .flex()
            .flex_col()
            .children(rows)
            .into_any_element()
    }
}

impl Render for DiskView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.state.busy();
        let chosen = self.state.selection.bytes(&self.state.items);
        let plan_id = self.state.plan.as_ref().map(|p| p.id.clone());
        let status = match self.state.phase {
            Phase::Scanning => "Scanning…",
            Phase::Cleaning => "Cleaning…",
            Phase::Cleaned => "Cleanup complete",
            Phase::Failed => "Request failed",
            Phase::Ready if self.state.items.is_empty() => "No cleanable items found",
            Phase::Ready => "Ready to clean",
        };
        rake::view! {
            <main id="rdisk" class="size-full flex-row" tab-navigation style={|s|s.bg(rake::theme::current::<Theme>().surface).text_color(rake::theme::current::<Theme>().ink).font_family("Geist").text_size(px(13.)).font_weight(FontWeight::NORMAL)}>
                if self.sidebar { {self.sidebar(cx)} }
                <section class="flex-1 min-w-0">
                    <header class="flex-row items-center px-4 gap-2" style={|s|s.h(px(52.)).flex_shrink_0()}>
                        if !self.sidebar {<button id="show-sidebar" aria-label="Show sidebar" class="px-2" on:click={cx.listener(|this,_,_,cx|{this.sidebar=true;cx.notify();})}>"◧"</button>}
                        <p ellipsis class="flex-1" style={|s|s.text_size(px(15.)).font_weight(FontWeight::MEDIUM)}>{self.state.disk_name.clone()}</p>
                        <button id="clean" aria-label={if plan_id.is_some() {"Confirm the reviewed clean plan"} else {"Review clean plan"}}
                            disabled={busy || self.state.selection.0.is_empty()}
                            style={|s|s.h(px(30.)).px(px(12.)).rounded(px(8.)).bg(rake::theme::current::<Theme>().accent).text_color(rgb(0xFFFFFF)).font_weight(FontWeight::MEDIUM).focus_visible(|s|s.border_2().border_color(rgb(0xBCA9FF)))}
                            on:click={cx.listener(move |_,_,_,cx|cx.emit(if let Some(id)=&plan_id {Intent::Clean(id.clone())} else {Intent::Plan}))}>
                            {format!("{} {}",if self.state.plan.is_some() {"Confirm Clean"} else {"Clean"},chosen)}
                        </button>
                    </header>
                    {self.cell_bar()}
                    if self.connecting {
                        <section class="mx-4 mb-2 p-2 gap-2 border rounded-md">
                            <p>"SSH host (uses your SSH config and agent)"</p>
                            <button id="ssh-host" focus={&self.host_focus} aria-label="SSH destination" role={gpui::accesskit::Role::TextInput}
                                style={|s|s.h(px(30.)).px(px(8.)).border_1().border_color(rake::theme::current::<Theme>().border).rounded(px(4.)).font_family("Geist Mono").aria_value(self.host_input.clone()).focus_visible(|s|s.border_color(rake::theme::current::<Theme>().accent))}
                                on:key-down={cx.listener(|this,event:&gpui::KeyDownEvent,_,cx| {
                                    match event.keystroke.key.as_str() {
                                        "backspace"=>{this.host_input.pop();},
                                        "escape"=>this.connecting=false,
                                        "enter" if !this.host_input.is_empty()=>{cx.emit(Intent::Connect(this.host_input.clone()));this.connecting=false;},
                                        "v" if event.keystroke.modifiers.secondary()=>{if let Some(text)=cx.read_from_clipboard().and_then(|i|i.text()) {this.host_input=text.trim().chars().filter(|c|c.is_ascii_alphanumeric()||"._-@:[]".contains(*c)).take(255).collect();}},
                                        _ if !event.keystroke.modifiers.platform && !event.keystroke.modifiers.control && this.host_input.len()<255 && event.keystroke.key_char.as_deref().unwrap_or(&event.keystroke.key).len()==1=>{let key=event.keystroke.key_char.as_deref().unwrap_or(&event.keystroke.key);if key.bytes().all(|b|b.is_ascii_alphanumeric()||b"._-@:[]".contains(&b)) {this.host_input.push_str(key);}},
                                        _=>return,
                                    }
                                    cx.stop_propagation();cx.notify();
                                })}>{if self.host_input.is_empty() {"user@host".to_owned()} else {format!("{}│",self.host_input)}}</button>
                            <button id="connect-ssh" disabled={busy||self.host_input.is_empty()} class="p-1 border rounded" on:click={cx.listener(|this,_,_,cx|{cx.emit(Intent::Connect(this.host_input.clone()));this.connecting=false;cx.notify();})}>"Connect · upload agent if needed"</button>
                            <p style={|s|s.text_size(px(11.)).text_color(rake::theme::current::<Theme>().muted)}>"Mounted disks appear in the sidebar. Press Escape to close."</p>
                        </section>
                    }
                    <div id="content" class="flex-1 overflow-y-scroll min-h-0">
                        if self.state.needs_disk_access {
                            <div class="flex-row items-center gap-2 mx-4 my-2 p-2 border rounded">
                                <p wrap class="flex-1" style={|s|s.text_size(px(11.))}>"Some protected folders are hidden. Allow Full Disk Access to include them."</p>
                                <button id="allow-disk-access" class="p-1 border rounded" on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::AllowDiskAccess))}>"Allow"</button>
                            </div>
                        }
                        if let Some(plan)=&self.state.plan {
                            <section class="mx-4 my-2 p-2 border rounded gap-1" aria-label="Review exact clean plan">
                                <p wrap>"Review these exact paths, then press Confirm Clean. Trash moves can be undone; tool cleaners cannot."</p>
                                for (index,item) in plan.items.iter().enumerate() {
                                    <p id={SharedString::from(format!("plan-{index}"))} wrap style={|s|s.font_family("Geist Mono").text_size(px(10.5))}>{format!("{} · {} · {}",item.path.display(),item.bytes,if matches!(item.action,CleanAction::Trash) {"Trash"} else {"Tool cleaner (permanent)"})}</p>
                                }
                                <button id="dismiss-plan" class="p-1 border rounded" on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::DismissPlan))}>"Cancel plan"</button>
                            </section>
                        }
                        {self.categories(cx)}
                        if self.state.items.is_empty() {
                            <p class="p-4" wrap style={|s|s.text_color(rake::theme::current::<Theme>().muted)}>{if busy {"Looking for package caches and old build output…"} else {"No matching files on this disk. Select another disk or add an SSH host."}}</p>
                        }
                        if let Some(report)=&self.state.report {
                            <section class="p-4 gap-2">
                                <p wrap>{if report.restored {format!("Restored {} items from Trash. Rescan to update the list.",report.completed.len())} else {format!("{} moved to Trash · {} freed by tools",report.trashed,report.freed)}}</p>
                                if report.undo_available {<button id="undo" disabled={busy} class="p-2 border rounded" on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Undo))}>"Undo Trash moves"</button>}
                                for (index,skipped) in report.skipped.iter().enumerate() {
                                    <p id={SharedString::from(format!("skipped-{index}"))} wrap style={|s|s.text_size(px(11.)).text_color(rake::theme::current::<Theme>().muted)}>{format!("{} — {}",skipped.path.display(),skipped.reason)}</p>
                                }
                            </section>
                        }
                    </div>
                    <footer class="flex-row items-center px-4 gap-2" style={|s|s.min_h(px(36.)).text_size(px(11.)).text_color(rake::theme::current::<Theme>().muted)}>
                        <p class="flex-1" ellipsis>{if self.state.message.is_empty() {status.to_owned()} else {self.state.message.clone()}}</p>
                        if self.state.undo_available && self.state.report.as_ref().is_none_or(|report|!report.undo_available) {<button id="undo-previous" disabled={busy} class="p-1" on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Undo))}>"Undo previous clean"</button>}
                        if self.state.phase==Phase::Scanning {<button id="cancel-scan" class="p-1" on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Cancel))}>"Cancel"</button>}
                        if !busy && !self.state.root.as_os_str().is_empty() {
                            <button id="rescan" class="p-1" on:click={cx.listener(|this,_,_,cx|cx.emit(Intent::Scan {host:this.state.host.clone(),root:this.state.root.clone(),name:this.state.disk_name.clone()}))}>"Rescan"</button>
                        }
                    </footer>
                </section>
            </main>
        }
    }
}

fn tint(color: u32) -> u32 {
    let channel = |shift: u32| (((color >> shift) & 255) + 4 * 255) / 5;
    channel(16) << 16 | channel(8) << 8 | channel(0)
}

struct Hint(String);
impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        rake::view! {<p wrap class="p-2 rounded-md border" style={|s|s.max_w(px(380.)).bg(rgb(0xFFFFFF)).text_color(rgb(0x242429)).text_size(px(11.))}>{self.0.clone()}</p>}
    }
}
fn tooltip(text: String) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView {
    move |_, cx| cx.new(|_| Hint(text.clone())).into()
}
