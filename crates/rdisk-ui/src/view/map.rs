//! Disk-map navigation and two-level squarified layout.

use super::*;
use gpui::prelude::FluentBuilder;
use rdisk_model::{MapKind, MapNode, MapSnapshot};
use std::path::{Component, Path};

const SIDEBAR: f32 = 280.;
const GAP: f32 = 16.;
const RIGHT: f32 = 24.;
const TOP: f32 = 4.;
const LOCATION: f32 = 34.;
const DETAILS: f32 = 46.;
const BOTTOM: f32 = 16.;
const DATA: &str = "/System/Volumes/Data";

#[derive(Clone, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
struct Address(Vec<(String, bool)>);

impl Address {
    fn child(&self, node: &MapNode) -> Self {
        let mut address = self.clone();
        address
            .0
            .push((node.name.clone(), matches!(node.kind, MapKind::More(_))));
        address
    }

    fn parent(&self) -> Option<Self> {
        self.0.split_last().map(|(_, path)| Self(path.to_vec()))
    }

    fn node<'a>(&self, mut node: &'a MapNode) -> Option<&'a MapNode> {
        for (name, bucket) in &self.0 {
            node = node.children.iter().find(|child| {
                child.name == *name && *bucket == matches!(child.kind, MapKind::More(_))
            })?;
        }
        Some(node)
    }

    fn path(&self, root: &Path) -> Option<PathBuf> {
        let mut path = root.to_owned();
        for (name, bucket) in &self.0 {
            let mut components = Path::new(name).components();
            if *bucket
                || name.contains('\u{fffd}')
                || !matches!(components.next(), Some(Component::Normal(part)) if part == name.as_str())
                || components.next().is_some()
            {
                return None;
            }
            path.push(name);
        }
        Some(path)
    }

    fn nearest(&self, tree: &MapNode) -> Self {
        let mut address = self.clone();
        while address.node(tree).is_none() {
            address.0.pop();
        }
        address
    }
}

pub(super) struct MapView {
    pub(super) active: bool,
    pub(super) keyboard: gpui::FocusHandle,
    location: Address,
    focus: Address,
    expanded: BTreeSet<Address>,
    scroll: gpui::ScrollHandle,
}

impl MapView {
    pub(super) fn new(cx: &mut Context<DiskView>) -> Self {
        Self {
            active: false,
            keyboard: cx.focus_handle().tab_stop(true),
            location: Address::default(),
            focus: Address::default(),
            expanded: BTreeSet::from([Address::default()]),
            scroll: gpui::ScrollHandle::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn location_depth(&self) -> usize {
        self.location.0.len()
    }

    pub(super) fn reset_paths(&mut self) {
        self.location = Address::default();
        self.focus = Address::default();
        self.expanded = BTreeSet::from([Address::default()]);
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
    }

    fn drill(&mut self, address: Address, tree: &MapNode) {
        if address
            .node(tree)
            .is_some_and(|node| node.kind == MapKind::Directory)
        {
            self.location = address.clone();
            self.focus = address.clone();
            self.expand_ancestors(address);
        }
    }

    fn expand_ancestors(&mut self, mut address: Address) {
        loop {
            self.expanded.insert(address.clone());
            let Some(parent) = address.parent() else {
                break;
            };
            address = parent;
        }
    }

    fn up(&mut self, location: &Address) {
        if let Some(parent) = location.parent() {
            self.focus = location.clone();
            self.location = parent;
        }
    }

    fn rows<'a>(&self, tree: &'a MapNode) -> Vec<(Address, &'a MapNode, u64)> {
        fn append<'a>(
            rows: &mut Vec<(Address, &'a MapNode, u64)>,
            expanded: &BTreeSet<Address>,
            address: Address,
            node: &'a MapNode,
            parent: u64,
        ) {
            let open = expanded.contains(&address);
            rows.push((address.clone(), node, parent));
            if open {
                for child in node
                    .children
                    .iter()
                    .filter(|child| child.kind != MapKind::File)
                {
                    append(rows, expanded, address.child(child), child, node.bytes.0);
                }
            }
        }
        let mut rows = Vec::new();
        append(
            &mut rows,
            &self.expanded,
            Address::default(),
            tree,
            tree.bytes.0,
        );
        rows
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    Neutral,
    Found,
    Selected,
}

fn percent(part: u64, whole: u64) -> u64 {
    part.saturating_mul(100)
        .checked_div(whole)
        .unwrap_or(0)
        .min(100)
}

fn normalized(path: &Path) -> &Path {
    if let Ok(relative) = path.strip_prefix(DATA) {
        // Compare both the Data-volume spelling and the logical /Users spelling as relative paths.
        relative
    } else {
        path.strip_prefix("/").unwrap_or(path)
    }
}

impl DiskView {
    fn map_items<'a>(
        &'a self,
        map: &MapSnapshot,
        address: &Address,
    ) -> impl Iterator<Item = &'a rdisk_model::Item> {
        let path = address.path(&map.root);
        let data_volume = map.root.starts_with(DATA);
        let excluded = self.excluded.get(&self.disk_key());
        self.state.items.iter().filter(move |item| {
            !excluded.is_some_and(|ids| ids.contains(&item.id))
                && path.as_ref().is_some_and(|path| {
                    if data_volume {
                        normalized(&item.path).starts_with(normalized(path))
                    } else {
                        item.path.starts_with(path)
                    }
                })
        })
    }

    fn map_mark(&self, map: &MapSnapshot, address: &Address) -> Mark {
        let mut mark = Mark::Neutral;
        for item in self.map_items(map, address) {
            if self.state.selection.0.contains(&item.id) {
                return Mark::Selected;
            }
            mark = Mark::Found;
        }
        mark
    }

    fn show_map_items(
        &mut self,
        ids: &BTreeSet<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.item_filter = Some(ids.clone());
        self.map_view.active = false;
        self.expanded_item = None;
        self.rebuild_rows(true, cx);
        self.list_focus.focus(window, cx);
        cx.notify();
    }

    fn map_key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let Some(map) = &self.state.map else {
            return;
        };
        let tree = &map.tree;
        let focus = self.map_view.focus.nearest(tree);
        let location = self.map_view.location.nearest(tree);
        match event.keystroke.key.as_str() {
            "up" | "down" => {
                let rows = self.map_view.rows(tree);
                let current = rows.iter().position(|(address, _, _)| *address == focus);
                let index = match current {
                    Some(index) if event.keystroke.key == "up" => index.saturating_sub(1),
                    Some(index) => (index + 1).min(rows.len() - 1),
                    None => rows
                        .iter()
                        .position(|(address, _, _)| Some(address) == focus.parent().as_ref())
                        .unwrap_or(0),
                };
                self.map_view.focus = rows[index].0.clone();
                self.map_view.scroll.scroll_to_item(index);
            }
            "left" => {
                if !self.map_view.expanded.remove(&focus)
                    && let Some(parent) = focus.parent()
                {
                    self.map_view.focus = parent;
                }
            }
            "right" => {
                if let Some(node) = focus.node(tree)
                    && let Some(child) = node
                        .children
                        .iter()
                        .find(|child| child.kind != MapKind::File)
                    && !self.map_view.expanded.insert(focus.clone())
                {
                    self.map_view.focus = focus.child(child);
                }
            }
            "enter" => self.map_view.drill(focus, tree),
            "backspace" | "escape" => self.map_view.up(&location),
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn map_panel(&self, window: &Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let Some(map) = self.state.map.as_deref() else {
            return rake::view! {
                <section id="map-empty" class="flex-1 items-center justify-center" style={|s|s.gap(px(8.))}>
                    if !self.state.map_running {
                        <button id="map-start" disabled={self.state.busy() || self.state.plan.is_some()}
                            style={|s|primary(s,theme).debug_selector(||"map-start".into())}
                            on:click={cx.listener(|this,_,window,cx|{
                                this.map_view.keyboard.focus(window,cx);
                                cx.emit(Intent::Map);
                            })}>"Map this disk"</button>
                    }
                    <p style={|s|s.text_color(theme.muted)}>{"Measures every folder. The first map of a full disk takes a few minutes."}</p>
                    if let Some(error)=&self.state.map_error {
                        <p wrap style={|s|s.text_color(theme.notice_ink).max_w(px(420.))}>{error.clone()}</p>
                    }
                </section>
            }.into_any_element();
        };
        let tree = &map.tree;
        let location = self.map_view.location.nearest(tree);
        let focus = self.map_view.focus.nearest(tree);
        let node = location.node(tree).unwrap_or(tree);
        let focused = focus.node(tree).unwrap_or(tree);
        let rows = self
            .map_view
            .rows(tree)
            .into_iter()
            .map(|(address, node, parent)| self.map_row(map, &focus, address, node, parent, cx))
            .collect::<Vec<_>>();
        let mut parent = Address::default();
        let mut crumbs = vec![self.map_crumb(
            parent.clone(),
            self.state.disk_name.clone(),
            location == parent,
            cx,
        )];
        for segment in &location.0 {
            parent.0.push(segment.clone());
            crumbs.push(glyph(Glyph::Chevron(false), 9., theme.faint));
            crumbs.push(self.map_crumb(parent.clone(), segment.0.clone(), location == parent, cx));
        }
        let matches = self.map_items(map, &focus);
        let mut bytes = 0u64;
        let ids: BTreeSet<_> = matches
            .map(|item| {
                bytes = bytes.saturating_add(item.bytes.0);
                item.id.clone()
            })
            .collect();
        let count = ids.len();
        let title = if focus.0.is_empty() {
            self.state.disk_name.clone()
        } else {
            focused.name.clone()
        };
        let reveal = (self.state.host == "local" && cfg!(target_os = "macos"))
            .then(|| focus.path(&map.root))
            .flatten();
        let size = window.viewport_size();
        let w = (f32::from(size.width) - SIDEBAR - GAP - RIGHT).max(0.);
        let h = (f32::from(size.height) - 52. - TOP - LOCATION - DETAILS - BOTTOM).max(0.);
        let tiles = self.map_tiles(
            map,
            &location,
            &focus,
            node,
            Rect { x: 0., y: 0., w, h },
            cx,
        );
        let back = location.clone();
        let protected = self
            .state
            .map_warnings
            .iter()
            .filter(|warning| permission_reason(&warning.reason))
            .count();
        let used_share = percent(focused.bytes.0, map.used.0);
        rake::view! {
            <section id="map-panel" focus={&self.map_view.keyboard} class="flex-row flex-1 min-h-0"
                style={|s|s.gap(px(GAP)).pt(px(TOP)).pb(px(BOTTOM))}
                on:key-down={cx.listener(Self::map_key)}>
                {gpui::div().id("map-folders").role(gpui::accesskit::Role::Tree).aria_label("Disk folders")
                    .flex().flex_col().w(px(SIDEBAR)).pl(px(12.)).flex_shrink_0().min_h(px(0.))
                    .overflow_y_scroll().track_scroll(&self.map_view.scroll).gap(px(1.)).children(rows)}
                <section class="flex-1 min-w-0 min-h-0" style={|s|s.pr(px(RIGHT))}>
                    <header class="flex-row items-center" style={|s|s.h(px(LOCATION)).pb(px(6.)).gap(px(8.)).flex_shrink_0().overflow_hidden()}>
                        <button id="map-back" aria-label="Up one folder" disabled={location.0.is_empty()}
                            style={|s|icon_button(s,theme).size(px(28.))}
                            on:click={cx.listener(move |this,_,window,cx| {
                                this.map_view.up(&back);
                                this.map_view.keyboard.focus(window,cx);
                                cx.notify();
                            })}>{glyph(Glyph::Back,13.,if location.0.is_empty() {theme.faint} else {theme.secondary})}</button>
                        <div id="map-breadcrumb" class="flex-row items-center min-w-0" style={|s|s.gap(px(8.)).overflow_hidden()}>{gpui::div().flex().items_center().min_w(px(0.)).gap(px(8.)).children(crumbs)}</div>
                        <div class="flex-1" />
                        {map_legend("Selected",theme.map_selected,theme)}
                        {map_legend("Found",theme.map_found,theme)}
                        if !self.state.map_running {
                            <button id="map-refresh" disabled={self.state.busy() || self.state.plan.is_some()}
                                style={|s|s.flex_shrink_0().h(px(28.)).px(px(6.)).text_size(px(11.)).text_color(theme.muted).rounded(px(6.)).hover(|s|s.bg(theme.fill))}
                                on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::Map))}>"Refresh"</button>
                        }
                    </header>
                    <div id="treemap" class="relative flex-1 min-h-0" style={|s|s.overflow_hidden()}>{gpui::div().absolute().size_full().children(tiles)}</div>
                    <footer id="map-details" class="flex-row items-center" style={|s|s.h(px(DETAILS)).flex_shrink_0().gap(px(10.))}>
                        <p ellipsis class="min-w-0" style={|s|s.font_weight(FontWeight::MEDIUM)}>{title}</p>
                        <p style={|s|s.flex_shrink_0().font_family("Geist Mono").text_size(px(12.)).text_color(theme.muted)}>
                            {format!("{} · {used_share}% of disk",space_label(focused.bytes))}
                        </p>
                        <div class="flex-1" />
                        if let Some(error)=&self.state.map_error {
                            <p ellipsis style={|s|s.text_color(theme.notice_ink)}>{error.clone()}</p>
                        } else if protected > 0 {
                            <div id="map-protected" tooltip={tooltip(if self.state.map_warnings.len() == 100 {
                                "Some protected folders were skipped.".into()
                            } else { format!("{protected} protected folders were skipped.") })}>
                                {glyph(Glyph::Warning,13.,theme.notice_ink)}
                            </div>
                        }
                        if let Some(path)=reveal {
                            <button id="map-reveal" aria-label="Reveal in Finder" tooltip={tooltip("Reveal in Finder".into())}
                                disabled={self.state.busy()} style={|s|icon_button(s,theme).size(px(28.))}
                                on:click={cx.listener(move |_,_,_,cx|cx.emit(Intent::RevealMap(path.clone())))}>
                                {glyph(Glyph::Finder,13.,theme.secondary)}
                            </button>
                        }
                        if count > 0 {
                            <button id="map-show-items" class="flex-row items-center" style={|s|outlined(s,theme).h(px(28.)).flex_shrink_0().gap(px(6.)).debug_selector(||"map-show-items".into())}
                                on:click={cx.listener(move |this,_,window,cx|this.show_map_items(&ids,window,cx))}>
                                <p>{format!("Show {count} {}",if count == 1 {"item"} else {"items"})}</p>
                                <p style={|s|s.font_family("Geist Mono").text_size(px(11.5)).text_color(theme.muted)}>{format!("· {}",space_label(Bytes(bytes)))}</p>
                                <p style={|s|s.text_color(theme.secondary)}>"→"</p>
                            </button>
                        }
                    </footer>
                </section>
            </section>
        }.into_any_element()
    }

    fn map_crumb(
        &self,
        address: Address,
        name: String,
        current: bool,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let depth = address.0.len();
        let id = format!("map-crumb-{depth}");
        rake::view! {
            <button id={id} style={|s|s.debug_selector(||format!("map-crumb-{depth}")).h(px(28.)).min_w(px(0.)).text_color(if current {theme.ink} else {theme.muted}).text_size(px(12.)).hover(|s|s.text_color(theme.ink))}
                on:click={cx.listener(move |this,_,window,cx| {
                    if let Some(map)=&this.state.map { this.map_view.drill(address.clone(),&map.tree); }
                    this.map_view.keyboard.focus(window,cx);
                    cx.notify();
                })}>
                <p ellipsis>{name}</p>
            </button>
        }.into_any_element()
    }

    fn map_row(
        &self,
        map: &MapSnapshot,
        focus: &Address,
        address: Address,
        node: &MapNode,
        parent: u64,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let focused = *focus == address;
        let mark = self.map_mark(map, &address);
        let open = self.map_view.expanded.contains(&address);
        let depth = address.0.len();
        let expandable = node
            .children
            .iter()
            .any(|child| child.kind != MapKind::File);
        let name = if depth == 0 {
            self.state.disk_name.clone()
        } else {
            node.name.clone()
        };
        let share = percent(node.bytes.0, parent) as f32 * 0.36;
        let id = format!("map-row-{:?}", address.0);
        let toggle = address.clone();
        let ink = if focused || mark == Mark::Selected {
            theme.ink
        } else {
            theme.secondary
        };
        rake::view! {
            <div id={id} role={gpui::accesskit::Role::TreeItem} aria-label={format!("{name}, {}",space_label(node.bytes))}
                class="flex-row items-center"
                style={|s|s.aria_selected(focused).h(px(26.)).flex_shrink_0().pl(px(8.+depth as f32*13.)).pr(px(10.)).gap(px(7.)).rounded(px(6.)).cursor_pointer()
                    .when(focused,|s|s.bg(theme.inset)).hover(|s|s.bg(theme.inset))}
                on:click={cx.listener(move |this,event:&gpui::ClickEvent,window,cx|{
                    if event.click_count() == 2 && let Some(map)=&this.state.map {
                        this.map_view.drill(address.clone(), &map.tree);
                    }
                    this.map_view.focus=address.clone();
                    this.map_view.keyboard.focus(window,cx);
                    cx.notify();
                })}>
                if expandable {
                    <button id="expand" aria-label={if open {"Collapse folder"} else {"Expand folder"}} aria-expanded={open}
                        style={|s|s.w(px(9.)).h(px(24.)).flex_shrink_0()}
                        on:click={cx.listener(move |this,_,window,cx|{
                            if !this.map_view.expanded.remove(&toggle) {
                                this.map_view.expanded.insert(toggle.clone());
                            }
                            this.map_view.focus=toggle.clone();
                            this.map_view.keyboard.focus(window,cx);
                            cx.stop_propagation();
                            cx.notify();
                        })}>{glyph(Glyph::Chevron(open),9.,theme.muted)}</button>
                } else {
                    <div style={|s|s.w(px(9.)).flex_shrink_0()} />
                }
                <p ellipsis class="flex-1 min-w-0" style={|s|s.text_size(px(12.)).text_color(ink).when(focused,|s|s.font_weight(FontWeight::MEDIUM))}>{name}</p>
                <div style={|s|s.w(px(36.)).h(px(2.)).flex_shrink_0().rounded(px(1.)).bg(theme.chip)}>
                    <div style={|s|s.w(px(share)).h_full().bg(match mark {Mark::Selected=>theme.map_selected,Mark::Found=>theme.muted,Mark::Neutral if focused=>theme.ink,Mark::Neutral=>theme.faint})} />
                </div>
                <p style={|s|s.w(px(60.)).flex_shrink_0().text_right().font_family("Geist Mono").text_size(px(10.5)).text_color(if focused {theme.ink} else {theme.muted})}>{space_label(node.bytes)}</p>
            </div>
        }.into_any_element()
    }

    fn map_tiles(
        &self,
        map: &MapSnapshot,
        location: &Address,
        focus: &Address,
        node: &MapNode,
        rect: Rect,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let mut tiles = Vec::new();
        for (index, (child, frame)) in squarify(&node.children, rect).into_iter().enumerate() {
            let address = location.child(child);
            let inner = Rect {
                x: frame.x + 4.,
                y: frame.y + 24.,
                w: frame.w - 8.,
                h: frame.h - 28.,
            };
            let children = squarify(&child.children, inner);
            tiles.push(self.map_tile(
                map,
                focus,
                address.clone(),
                Tile {
                    node: child,
                    frame,
                    shade: index,
                    parent: !children.is_empty(),
                },
                cx,
            ));
            for (index, (node, frame)) in children.into_iter().enumerate() {
                tiles.push(self.map_tile(
                    map,
                    focus,
                    address.child(node),
                    Tile {
                        node,
                        frame,
                        shade: index,
                        parent: false,
                    },
                    cx,
                ));
            }
        }
        tiles
    }

    fn map_tile(
        &self,
        map: &MapSnapshot,
        focus: &Address,
        address: Address,
        tile: Tile<'_>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let Tile {
            node,
            frame,
            shade,
            parent,
        } = tile;
        let mark = self.map_mark(map, &address);
        let focused = *focus == address;
        let bg = match mark {
            _ if parent => theme.panel,
            Mark::Selected => theme.map_selected,
            Mark::Found => theme.map_found,
            Mark::Neutral => theme.map_shades[shade % theme.map_shades.len()],
        };
        let ink = match mark {
            Mark::Selected if !parent => theme.surface,
            _ if focused => theme.ink,
            Mark::Found | Mark::Selected => theme.secondary,
            Mark::Neutral => theme.muted,
        };
        let ring = if focused {
            Some((1.5, theme.ink))
        } else if mark == Mark::Found {
            Some((1., theme.muted))
        } else {
            None
        };
        let label = format!("{} · {}", node.name, space_label(node.bytes));
        let header = address.clone();
        let id = format!("map-tile-{:?}", address.0);
        let labelled =
            frame.w > 46. && frame.h > 30. && (parent || focused || mark != Mark::Neutral);
        let named = !labelled && frame.w > 80. && frame.h > 40.;
        rake::view! {
            <div id={id} aria-label={label.clone()} tooltip={tooltip(label.clone())}
                style={|s|s.absolute().left(px(frame.x+1.)).top(px(frame.y+1.)).w(px((frame.w-2.).max(0.))).h(px((frame.h-2.).max(0.)))
                    .rounded(px(if parent {5.} else {3.})).bg(bg).overflow_hidden().cursor_pointer()
                    .when_some(ring,|s,(width,color)|s.border(px(width)).border_color(color))}
                on:click={cx.listener(move |this,event:&gpui::ClickEvent,window,cx| {
                    if event.click_count() == 2 && let Some(map)=&this.state.map {
                        this.map_view.drill(address.clone(),&map.tree);
                    }
                    this.map_view.focus=address.clone();
                    if let Some(parent)=address.parent() {this.map_view.expand_ancestors(parent);}
                    this.map_view.keyboard.focus(window,cx);
                    cx.notify();
                })}>
                if labelled && parent {
                    <button id="map-tile-heading" aria-label={format!("Open {}",node.name)} class="flex-row items-center"
                        style={|s|s.h(px(23.)).w_full().px(px(7.)).justify_start().gap(px(6.)).text_color(ink).text_size(px(11.5))}
                        on:click={cx.listener(move |this,_,window,cx| {
                            if let Some(map)=&this.state.map {this.map_view.drill(header.clone(),&map.tree);}
                            this.map_view.keyboard.focus(window,cx);
                            cx.stop_propagation();
                            cx.notify();
                        })}>
                        <p ellipsis>{node.name.clone()}</p>
                        if focused {
                            <p style={|s|s.font_family("Geist Mono").text_size(px(10.5))}>{space_label(node.bytes)}</p>
                        }
                    </button>
                } else if labelled {
                    <div style={|s|s.px(px(6.)).pt(px(4.)).text_color(ink).text_size(px(11.))}>
                        <p ellipsis>{node.name.clone()}</p>
                        <p ellipsis style={|s|s.font_family("Geist Mono").text_size(px(10.5))}>{space_label(node.bytes)}</p>
                    </div>
                } else if named {
                    <p ellipsis style={|s|s.px(px(6.)).pt(px(4.)).text_color(theme.muted).text_size(px(11.))}>{node.name.clone()}</p>
                }
            </div>
        }.into_any_element()
    }
}

fn map_legend(label: &'static str, color: gpui::Rgba, theme: Theme) -> impl IntoElement {
    gpui::div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .gap(px(5.))
        .text_color(theme.muted)
        .text_size(px(11.))
        .child(
            gpui::div()
                .size(px(9.))
                .rounded(px(2.))
                .bg(color)
                .when(label == "Found", |s| s.border_1().border_color(theme.muted)),
        )
        .child(label)
}

struct Tile<'a> {
    node: &'a MapNode,
    frame: Rect,
    shade: usize,
    parent: bool,
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

fn squarify(nodes: &[MapNode], mut frame: Rect) -> Vec<(&MapNode, Rect)> {
    if frame.w <= 0. || frame.h <= 0. {
        return Vec::new();
    }
    let mut nodes: Vec<_> = nodes.iter().filter(|node| node.bytes.0 > 0).collect();
    nodes.sort_by_key(|node| std::cmp::Reverse(node.bytes.0));
    let total: f64 = nodes.iter().map(|node| node.bytes.0 as f64).sum();
    let scale = f64::from(frame.w) * f64::from(frame.h) / total;
    let mut result = Vec::with_capacity(nodes.len());
    let mut remaining = nodes.as_slice();
    while let Some(first) = remaining.first() {
        let wide = frame.w >= frame.h;
        let side = f64::from(frame.w.min(frame.h));
        if side <= 0. {
            break;
        }
        let max = first.bytes.0 as f64 * scale;
        let mut area = max;
        let worst = |area: f64, min: f64| {
            let ratio = (area / side).powi(2);
            (max / ratio).max(ratio / min)
        };
        let mut score = worst(area, max);
        let mut count = 1;
        for node in &remaining[1..] {
            let small = node.bytes.0 as f64 * scale;
            let next = worst(area + small, small);
            if next > score {
                break;
            }
            area += small;
            score = next;
            count += 1;
        }
        let thickness = (area / side) as f32;
        let (row, rest) = remaining.split_at(count);
        let mut offset = 0.;
        for node in row {
            let length = (side * (node.bytes.0 as f64 * scale) / area) as f32;
            let rect = if wide {
                Rect {
                    x: frame.x,
                    y: frame.y + offset,
                    w: thickness,
                    h: length,
                }
            } else {
                Rect {
                    x: frame.x + offset,
                    y: frame.y,
                    w: length,
                    h: thickness,
                }
            };
            result.push((*node, rect));
            offset += length;
        }
        if wide {
            frame.x += thickness;
            frame.w -= thickness;
        } else {
            frame.y += thickness;
            frame.h -= thickness;
        }
        remaining = rest;
    }
    result
}
