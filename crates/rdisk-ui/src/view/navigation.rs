use super::*;
use crate::motion;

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
        self.close_disk_menu(cx);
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
        let scan = summary.is_none() && !(current && busy);
        let capacity = volume.capacity.0;
        let free = volume.free.0.min(capacity);
        let used = capacity - free;
        let found = summary.map_or(0, |s| s.found).min(used);
        let (row_host, row_volume) = (host.to_owned(), volume.clone());
        let focus = self.home_disk_focus[&(host.to_owned(), volume.mount.clone())].clone();
        let bands = [
            Band::new(found, theme.ink, 1.7),
            Band {
                bytes: used - found,
                colors: theme.other,
                radius: 1.7,
                hollow: false,
            },
            Band {
                bytes: free,
                colors: [theme.faint; 4],
                radius: 1.3,
                hollow: true,
            },
        ];
        let activity = (current && busy).then(|| {
            if self.state.map_running {
                format!("Mapping {}%", self.state.map_percent)
            } else if self.state.phase == Phase::Scanning {
                "Scanning…".to_owned()
            } else if self.state.refreshing_scan {
                "Updating scan…".to_owned()
            } else {
                "Cleaning…".to_owned()
            }
        });
        let path = self
            .state
            .scan_path
            .as_ref()
            .filter(|_| current && self.state.phase == Phase::Scanning)
            .map(|path| path.display().to_string());
        let arrow = gpui::div().child(glyph(
            Glyph::Arrow,
            14.,
            if current {
                theme.surface
            } else {
                theme.secondary
            },
        ));
        rake::view! {
            <button id={SharedString::from(format!("disk-{host}-{}",volume.mount.display()))} focus={&focus}
                aria-label={format!("{} {}",if scan {"Scan and open"} else {"Open"},volume.name)} disabled={blocked}
                class="flex-row items-center w-full"
                style={|s|s.py(px(12.)).px(px(16.)).gap(px(16.)).rounded(px(12.)).flex_shrink_0().justify_start()
                    .bg(if current {theme.panel} else {theme.surface}).hover(|s|s.bg(theme.panel))
                    .focus_visible(|s|s.border_1().border_color(theme.focus))}
                on:click={cx.listener(move |this,_,window,cx|this.open_volume(&row_host,&row_volume,scan,window,cx))}>
                <div class="flex-1 min-w-0" style={|s|s.gap(px(9.))}>
                    <div class="flex-row min-w-0" style={|s|s.items_baseline().gap(px(10.))}>
                        <p ellipsis class="min-w-0" style={|s|s.text_size(px(14.)).font_weight(FontWeight::MEDIUM)}>{volume.name.clone()}</p>
                        if capacity > 0 {
                            <div class="flex-row" style={|s|s.flex_shrink_0().items_baseline().gap(px(6.)).font_family("Geist Mono").text_size(px(11.5))}>
                                <p style={|s|s.text_color(if (free as f64 / capacity as f64) < 0.05 {theme.notice_ink} else {theme.secondary})}>{format!("{} free",space_label(volume.free))}</p>
                                <p style={|s|s.text_color(theme.muted)}>{format!("of {}",space_label(volume.capacity))}</p>
                                if let Some(summary)=summary.filter(|_|activity.is_none()) {
                                    <p style={|s|s.text_color(theme.faint)}>"·"</p>
                                    <p tooltip={tooltip(format!("Scanned {}",relative_time(summary.finished)))} style={|s|s.text_color(theme.ink)}>{format!("{} to clean",space_label(Bytes(summary.selected)))}</p>
                                }
                            </div>
                        }
                    </div>
                    {dots(theme,5,bands,None)}
                    if let Some(activity)=activity {
                        <div class="flex-row min-w-0" style={|s|s.gap(px(8.)).font_family("Geist Mono").text_size(px(11.5))}>
                            <p style={|s|s.flex_shrink_0().text_color(theme.secondary)}>{activity}</p>
                            if let Some(path)=path {
                                <p style={|s|s.text_color(theme.faint)}>"·"</p>
                                <p ellipsis class="min-w-0" style={|s|s.text_color(theme.muted)}>{path}</p>
                            }
                        </div>
                    }
                </div>
                <div style={|s|s.w(px(36.)).h(px(36.)).flex_shrink_0().items_center().justify_center().rounded(px(18.))
                    .when(current,|s|s.bg(theme.ink)).when(!current,|s|s.border_1().border_color(theme.control_border))}>
                    {arrow}
                </div>
            </button>
        }.into_any_element()
    }

    /// A Home host section; also used for the retained leaving-host collapse.
    fn host_group(&self, id: &str, host: &Host, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        rake::view! {
            <section id={SharedString::from(format!("host-{id}"))} style={|s|s.gap(px(2.))}>
                <header class="flex-row items-center" style={|s|s.gap(px(8.)).px(px(16.)).pb(px(6.)).text_size(px(11.5))}>
                    <p ellipsis style={|s|s.font_weight(FontWeight::MEDIUM).text_color(theme.secondary)}>{host.machine.name.clone()}</p>
                    if host.machine.ssh.is_some() {<span style={|s|s.text_color(theme.muted)}>"SSH"</span>}
                    if host.machine.ssh.is_some() {
                        <div class="flex-1"/>
                        <button id={SharedString::from(format!("remove-{id}"))} aria-label={format!("Remove {}",host.machine.name)} disabled={self.state.busy()}
                            style={|s|s.h(px(22.)).px(px(8.)).rounded(px(6.)).text_size(px(11.5)).text_color(theme.muted).hover(|s|s.text_color(theme.ink).bg(theme.fill)).focus_visible(|s|s.border_1().border_color(theme.focus))}
                            on:click={let host=id.to_owned(); cx.listener(move |this,_,_,cx|{
                                this.summaries.retain(|(h,_),_|*h!=host);
                                this.excluded.retain(|(h,_),_|*h!=host);
                                if this.state.host==host {this.home=true;}
                                cx.emit(Intent::RemoveHost(host.clone()));
                                cx.notify();
                            })}>"Remove"</button>
                    }
                </header>
                {gpui::div().flex().flex_col().gap(px(2.)).children(host.volumes.iter().map(|volume|self.volume_row(id, volume, cx)))}
            </section>
        }.into_any_element()
    }

    pub(super) fn home(&self, _inset: f32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = *rake::theme::current::<Theme>();
        let mut hosts: Vec<_> = self.state.hosts.iter().collect();
        hosts.sort_by_key(|(id, _)| id.as_str() != "local");
        // Recipe 21: new host groups grow in; removed ones stay mounted while
        // they collapse (retained in `leaving_hosts`).
        let height = |host: &Host| 30. + host.volumes.len() as f32 * 62. + 12.;
        let mut groups: Vec<gpui::AnyElement> = hosts
            .into_iter()
            .map(|(id, host)| {
                let group = gpui::div().child(self.host_group(id, host, cx));
                if self.arriving_hosts.contains(id) {
                    motion::grow(group, format!("host-arrive-{id}"), height(host))
                        .into_any_element()
                } else {
                    group.into_any_element()
                }
            })
            .collect();
        for (id, host) in &self.leaving_hosts {
            groups.push(
                motion::shrink(
                    gpui::div().child(self.host_group(id, host, cx)),
                    format!("host-leave-{id}"),
                    height(host),
                )
                .into_any_element(),
            );
        }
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
                <header class="flex-row items-center justify-center" style={|s|s.h(px(52.)).flex_shrink_0()}>
                    <p style={|s|s.text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(theme.secondary)}>"rdisk"</p>
                </header>
                <div id="machine-list" class="flex-1 min-h-0 overflow-y-scroll" style={|s|s.px(px(24.)).py(px(4.))}>
                    {gpui::div().flex().flex_col().gap(px(18.)).children(groups)}
                    <button id="add-host" focus={&self.add_host_focus} disabled={self.state.busy()} aria-label="Add SSH host"
                        class="flex-row items-center justify-center w-full"
                        style={|s|s.mt(px(14.)).h(px(56.)).gap(px(8.)).rounded(px(12.)).border_1().border_color(theme.divider).text_size(px(13.)).text_color(theme.secondary)
                            .hover(|s|s.bg(theme.panel).text_color(theme.ink)).focus_visible(|s|s.border_color(theme.focus))}
                        on:click={cx.listener(|this,_,window,cx|{this.connecting=true;this.host_input.clear();this.host_focus.focus(window,cx);cx.notify();})}>
                        {glyph(Glyph::Plus,13.,theme.secondary)}
                        "Add SSH host"
                    </button>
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
                    <button id={SharedString::from(format!("choose-{id}-{}",volume.mount.display()))} focus={&focus} class="w-full flex-row" disabled={self.disk_menu_closing || self.state.refreshing_scan}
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
            .when(!self.disk_menu_closing, |panel| panel.occlude())
            .children(rows);
        let panel = if self.disk_menu_closing {
            motion::leave_top(panel, "disk-menu-panel-close", 43.).into_any_element()
        } else {
            motion::enter_top(panel, "disk-menu-panel", 43., motion::PX_6).into_any_element()
        };
        // While closing, the overlay ignores input so clicks pass through.
        let dismiss = gpui::div().id("dismiss-disk-menu").absolute().inset_0();
        let dismiss = if self.disk_menu_closing {
            dismiss
        } else {
            dismiss
                .occlude()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.close_disk_menu(cx);
                    this.disk_menu_focus.focus(window, cx);
                    cx.notify();
                }))
        };
        gpui::div()
            .id("disk-menu-overlay")
            .absolute()
            .inset_0()
            .child(dismiss)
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
