use super::*;
use rdisk_model::VolumeKind;

impl DiskView {
    pub(super) fn update_disk_focus(&mut self, cx: &mut Context<Self>) {
        let mut previous = std::mem::take(&mut self.home_disk_focus);
        for (host, entry) in &self.state.hosts {
            for volume in &entry.volumes {
                let key = (host.clone(), volume.mount.clone());
                let focus = previous.remove(&key).unwrap_or_else(|| cx.focus_handle());
                self.home_disk_focus.insert(key, focus);
            }
        }
    }

    pub(super) fn open_disk_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.disk_key();
        if let Some((_, focus)) = self
            .home_disk_focus
            .iter()
            .find(|(key, _)| **key != current)
        {
            self.disk_menu = true;
            focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn open_volume(
        &mut self,
        host: &str,
        volume: &Volume,
        scan: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = self.state.host == host && self.state.root == volume.mount;
        if self.state.plan.is_some() || (self.state.busy() && (scan || !current)) {
            return;
        }
        self.home = false;
        self.disk_menu = false;
        self.back_focus.focus(window, cx);
        if scan {
            self.map_view.active = false;
            cx.emit(Intent::Scan {
                host: host.to_owned(),
                root: volume.mount.clone(),
                name: volume.name.clone(),
                mode: ScanMode::Quick,
            });
        } else if !current {
            cx.emit(Intent::OpenDisk {
                host: host.to_owned(),
                root: volume.mount.clone(),
                name: volume.name.clone(),
            });
        }
        cx.notify();
    }

    pub(super) fn scan(&self, mode: ScanMode, cx: &mut Context<Self>) {
        cx.emit(Intent::Scan {
            host: self.state.host.clone(),
            root: self.state.root.clone(),
            name: self.state.disk_name.clone(),
            mode,
        });
    }

    fn volume_row(&self, host: &str, volume: &Volume, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let current = self.state.host == host && self.state.root == volume.mount;
        let busy = self.state.busy();
        let blocked = busy && !current;
        let summary = self.summaries.get(&(host.to_owned(), volume.mount.clone()));
        let show_scan = !(current && busy) && summary.is_none();
        let capacity = volume.capacity.0;
        let free = volume.free.0.min(capacity);
        let used = capacity - free;
        let found = summary.map_or(0, |s| s.found).min(used);
        let glyph_name = if host != "local" || volume.kind == VolumeKind::Network {
            "remote"
        } else if volume.external || volume.removable {
            "external"
        } else {
            "internal"
        };
        let (row_host, row_volume) = (host.to_owned(), volume.clone());
        let (scan_host, scan_volume) = (host.to_owned(), volume.clone());
        let focus = self.home_disk_focus[&(host.to_owned(), volume.mount.clone())].clone();
        let bands = [
            Band::new(found, &theme.ink, 1.6),
            Band {
                bytes: used - found,
                colors: &theme.other,
                radius: 1.6,
            },
            Band::new(free, &theme.mini_free, 1.6),
        ];
        rake::view! {
            <div id={SharedString::from(format!("disk-{host}-{}",volume.mount.display()))} class="flex-row items-center relative"
                style={|s|s.h(px(72.)).px(px(16.)).gap(px(16.)).rounded(px(12.)).flex_shrink_0().bg(if current {theme.inset} else {theme.surface}).hover(|s|s.bg(theme.inset))}>
                        <button id="open" focus={&focus} aria-label={format!("Open {}",volume.name)} disabled={blocked}
                            style={|s|s.flex_1().min_w(px(0.)).h_full().flex_row().justify_start().items_center().gap(px(16.)).rounded(px(8.)).focus_visible(|s|s.border_1().border_color(theme.focus))}
                            on:click={cx.listener(move |this,_,window,cx|this.open_volume(&row_host,&row_volume,false,window,cx))}>
                            <div style={|s|s.w(px(40.)).h(px(40.)).flex_shrink_0().items_center().justify_center().rounded(px(10.)).bg(if current {theme.chip} else {theme.fill})}>
                                {gpui::img(self.icons[glyph_name].clone()).w(px(24.)).h(px(24.))}
                            </div>
                            <div class="min-w-0" style={|s|s.w(px(190.)).gap(px(3.)).flex_shrink_0()}>
                                <p ellipsis class="w-full" style={|s|s.text_size(px(14.)).font_weight(FontWeight::MEDIUM)}>{volume.name.clone()}</p>
                                if capacity > 0 {
                                    <div class="flex-row" style={|s|s.items_baseline().gap(px(6.)).font_family("Geist Mono").text_size(px(11.5))}>
                                        <p style={|s|s.text_color(if (free as f64 / capacity as f64) < 0.05 {theme.notice_ink} else {theme.secondary})}>{format!("{} free",space_label(volume.free))}</p>
                                        <p style={|s|s.text_color(theme.muted)}>{format!("of {}",space_label(volume.capacity))}</p>
                                    </div>
                                }
                            </div>
                            <div class="min-w-0" style={|s|s.w(px(330.)).flex_shrink_1()}>
                                {dots(theme,3,&bands,None)}
                            </div>
                            <div class="flex-1 min-w-0"/>
                            if current && busy {
                                <p style={|s|s.text_color(theme.muted)}>{if self.state.map_running {
                                    format!("Mapping… {}%",self.state.map_percent)
                                } else if self.state.phase == Phase::Scanning {"Scanning…".into()} else {"Cleaning…".into()}}</p>
                            } else if let Some(summary)=summary {
                                <div class="items-end" style={|s|s.gap(px(2.)).flex_shrink_0()}>
                                    <p style={|s|s.font_family("Geist Mono")}>{format!("{} to clean",space_label(Bytes(summary.selected)))}</p>
                                    <p style={|s|s.text_size(px(11.5)).text_color(theme.muted)}>{relative_time(summary.finished)}</p>
                                </div>
                            } else {
                                <div style={|s|s.w(px(56.)).flex_shrink_0()}/>
                            }
                            {glyph(Glyph::Chevron(false),12.,theme.muted)}
                        </button>
                if show_scan {
                    <button id="scan" aria-label={format!("Scan {}",volume.name)} disabled={busy}
                        style={|s|outlined(s,theme).absolute().top(px(21.)).right(px(44.)).w(px(56.))}
                        on:click={cx.listener(move |this,_,window,cx|{
                            cx.stop_propagation();
                            this.open_volume(&scan_host,&scan_volume,true,window,cx);
                        })}>"Scan"</button>
                }
            </div>
        }.into_any_element()
    }

    pub(super) fn home(&self, inset: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let mut hosts: Vec<_> = self.state.hosts.iter().collect();
        hosts.sort_by_key(|(id, _)| id.as_str() != "local");
        let groups = hosts.into_iter().map(|(id, host)| rake::view! {
            <section id={SharedString::from(format!("host-{id}"))} style={|s|s.gap(px(2.))}>
                <header class="flex-row items-center" style={|s|s.gap(px(8.)).px(px(16.)).pb(px(6.)).text_size(px(11.5))}>
                    <p ellipsis style={|s|s.font_weight(FontWeight::MEDIUM).text_color(theme.secondary)}>{host.machine.name.clone()}</p>
                    if host.machine.ssh.is_some() {<span style={|s|s.text_color(theme.muted)}>"SSH"</span>}
                </header>
                {gpui::div().flex().flex_col().gap(px(2.)).children(host.volumes.iter().map(|volume|self.volume_row(id, volume, cx)))}
            </section>
        }).collect::<Vec<_>>();
        let notices = self.access_notices.iter().filter(|((host, root),_)| {
            self.state.hosts.get(host).is_some_and(|entry|entry.volumes.iter().any(|v| v.mount == *root))
        }).map(|((host, root), (name, count))| {
            let warning = match count {
                Some(count) => format!("{count} {} hidden on {name}", if *count == 1 {"folder"} else {"folders"}),
                None => format!("Some folders are protected on {name}"),
            };
            rake::view! {
                <div id={SharedString::from(format!("disk-access-{host}-{}",root.display()))} class="flex-row items-center" role={gpui::accesskit::Role::Status} style={|s|s.gap(px(8.)).text_size(px(12.)).text_color(theme.muted)}>
                    {glyph(Glyph::Warning,12.,theme.notice_ink)}
                    <p ellipsis>{warning}</p>
                    <button id="allow-disk-access" aria-label="Open Settings for Full Disk Access"
                        style={|s|s.text_color(theme.ink).underline().focus_visible(|s|s.border_1().border_color(theme.focus))}
                        on:click={cx.listener(|_,_,_,cx|cx.emit(Intent::AllowDiskAccess))}>"Allow"</button>
                </div>
            }
        }).collect::<Vec<_>>();
        rake::view! {
            <section id="home" class="size-full min-h-0">
                <header class="flex-row items-center" style={|s|s.h(px(52.)).pl(px(inset)).pr(px(16.)).flex_shrink_0()}>
                    <p class="flex-1" style={|s|s.text_size(px(15.)).font_weight(FontWeight::MEDIUM)}>"rdisk"</p>
                    <button id="add-host" focus={&self.add_host_focus} disabled={self.state.busy()}
                        style={|s|outlined(s,theme).flex_row().gap(px(7.)).pl(px(10.))}
                        on:click={cx.listener(|this,_,window,cx|{this.connecting=true;this.host_input.clear();this.host_focus.focus(window,cx);cx.notify();})}>
                        {gpui::img(self.icons["add"].clone()).w(px(16.)).h(px(16.))}
                        "Add SSH host"
                    </button>
                </header>
                <div id="machine-list" class="flex-1 min-h-0 overflow-y-scroll" style={|s|s.px(px(32.)).py(px(18.))}>
                    {gpui::div().flex().flex_col().gap(px(22.)).children(groups)}
                    if self.state.phase == Phase::Failed {
                        <p wrap role={gpui::accesskit::Role::Status} style={|s|s.mx(px(16.)).text_color(theme.notice_ink)}>{self.state.message.clone()}</p>
                    }
                </div>
                if !notices.is_empty() {
                    {gpui::div().flex().flex_col().px(px(48.)).pb(px(22.)).children(notices)}
                }
            </section>
        }.into_any_element()
    }

    pub(super) fn disk_menu(&self, inset: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let mut rows = Vec::new();
        for (id, host) in &self.state.hosts {
            for volume in &host.volumes {
                if self.state.host == *id && self.state.root == volume.mount {
                    continue;
                }
                let (id, target) = (id.clone(), volume.clone());
                let focus = self.home_disk_focus[&(id.clone(), volume.mount.clone())].clone();
                rows.push(rake::view! {
                    <button id={SharedString::from(format!("choose-{id}-{}",volume.mount.display()))} focus={&focus} class="w-full flex-row"
                        style={|s|s.h(px(30.)).px(px(8.)).justify_start().gap(px(8.)).rounded(px(6.)).hover(|s|s.bg(theme.chip)).focus_visible(|s|s.bg(theme.chip))}
                        on:click={cx.listener(move |this,_,window,cx|this.open_volume(&id,&target,false,window,cx))}>
                        <p ellipsis class="flex-1 min-w-0">{volume.name.clone()}</p>
                        <p style={|s|s.text_size(px(11.)).text_color(theme.muted)}>{host.machine.name.clone()}</p>
                    </button>
                });
            }
        }
        let panel = gpui::div()
            .id("disk-menu-panel")
            .absolute()
            .left(px(inset + 38.))
            .top(px(43.))
            .w(px(256.))
            .max_h(px(270.))
            .overflow_y_scroll()
            .p(px(5.))
            .rounded(px(9.))
            .border_1()
            .border_color(theme.control_border)
            .bg(theme.inset)
            .shadow_lg()
            .occlude()
            .children(rows);
        gpui::div()
            .id("disk-menu-overlay")
            .absolute()
            .inset_0()
            .child(
                gpui::div()
                    .id("dismiss-disk-menu")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.disk_menu = false;
                        this.disk_menu_focus.focus(window, cx);
                        cx.notify();
                    })),
            )
            .child(panel)
            .into_any_element()
    }

    pub(super) fn can_switch_disks(&self) -> bool {
        self.state.hosts.iter().any(|(id, host)| {
            host.volumes
                .iter()
                .any(|volume| self.state.host != *id || self.state.root != volume.mount)
        })
    }
}

fn relative_time(finished: SystemTime) -> String {
    let elapsed = finished.elapsed().unwrap_or_default();
    match elapsed.as_secs() {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", elapsed.as_secs() / 60),
        3600..=86_399 => format!("{} hr ago", elapsed.as_secs() / 3600),
        86_400..=172_799 => "yesterday".into(),
        _ => format!("{} days ago", elapsed.as_secs() / 86_400),
    }
}
