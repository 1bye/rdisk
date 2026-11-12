# Run from the rdisk repository root with Python 3. Prints the temporary root.
# For each baseline/current directory there, run:
# cargo test --manifest-path ROOT/KIND/Cargo.toml --target-dir "$PWD/target" scroll_layout_comparison -- --nocapture
# Use an idle machine for comparable wall-clock timings. No real filesystem scan occurs.
import pathlib, tempfile, shutil, subprocess
repo=pathlib.Path.cwd()
root=pathlib.Path(tempfile.mkdtemp(prefix='rdisk-scroll-compare-'))
pathlib.Path('/tmp/rdisk-scroll-compare-path').write_text(str(root))
helpers=(repo/'crates/rdisk-ui/src/view_tests.rs').read_text().split('#[test]')[0]
for kind in ['baseline','current']:
    base=root/kind
    src=base/'crates/rdisk-ui/src'
    src.mkdir(parents=True)
    (base/'assets').symlink_to(repo/'assets',target_is_directory=True)
    if kind=='baseline':
        files=subprocess.check_output(['git','ls-tree','-r','--name-only','1b6e548','crates/rdisk-ui/src'],text=True).splitlines()
        for name in files:
            (src/pathlib.Path(name).name).write_bytes(subprocess.check_output(['git','show',f'1b6e548:{name}']))
        p=src/'view.rs'
        s=p.read_text().replace('    expanded: BTreeSet<Category>,','    expanded: BTreeSet<Category>,\n    rendered_count: std::cell::Cell<usize>,').replace('            expanded: BTreeSet::new(),','            expanded: BTreeSet::new(),\n            rendered_count: std::cell::Cell::new(0),').replace('    fn item(&self, row: &ItemRow<\'_>, cx: &mut Context<Self>) -> gpui::AnyElement {','    fn item(&self, row: &ItemRow<\'_>, cx: &mut Context<Self>) -> gpui::AnyElement {\n        self.rendered_count.set(self.rendered_count.get()+1);')
        s+='\n#[cfg(test)]\n#[path="view_tests.rs"]\nmod tests;\n'
        p.write_text(s)
        expand='view.expanded.insert(Category::Developer);'
        clear='view.rendered_count.set(0);'
        count='view.rendered_count.get()'
    else:
        for p in (repo/'crates/rdisk-ui/src').iterdir():
            if p.is_file(): shutil.copy(p,src/p.name)
        p=src/'view.rs'
        s=p.read_text().replace('    expanded: BTreeSet<Category>,','    expanded: BTreeSet<Category>,\n    rendered_count: std::cell::Cell<usize>,').replace('            expanded: BTreeSet::new(),','            expanded: BTreeSet::new(),\n            rendered_count: std::cell::Cell::new(0),').replace('    fn item(&self, row: &ItemRow<\'_>, cx: &mut Context<Self>) -> gpui::AnyElement {','    fn item(&self, row: &ItemRow<\'_>, cx: &mut Context<Self>) -> gpui::AnyElement {\n        self.rendered_count.set(self.rendered_count.get()+1);')
        p.write_text(s)
        expand='view.toggle_category(Category::Developer,cx);'
        clear='view.rendered_count.set(0);'
        count='view.rendered_count.get()'
    (base/'Cargo.lock').write_bytes((repo/'Cargo.lock').read_bytes())
    (base/'Cargo.toml').write_text(f'''[package]
name="rdisk-scroll-{kind}"
version="0.1.0"
edition="2024"
[workspace]
[lib]
path="crates/rdisk-ui/src/lib.rs"
[dependencies]
rdisk-model={{path="{repo}/crates/rdisk-model"}}
rdisk-rules={{path="{repo}/crates/rdisk-rules"}}
rake={{path="{repo.parent}/rake/crates/rake",features=["experimental-view","view-test-support"]}}
''')
    bench='''
#[test]
fn scroll_layout_comparison() {
    let mut cx=gpui::TestAppContext::single();
    cx.update(|cx| {
        rake::theme::install(cx,Theme::default());
        cx.text_system().add_fonts(vec![
            std::borrow::Cow::Borrowed(include_bytes!("../../../assets/fonts/Geist.ttf")),
            std::borrow::Cow::Borrowed(include_bytes!("../../../assets/fonts/GeistMono.ttf")),
        ]).unwrap();
    });
    let window=cx.open_window(gpui::size(px(860.),px(560.)),|_,cx| {
        let mut view=DiskView::new(state(1250),cx);
        EXPAND
        view
    });
    draw(&mut cx,window); draw(&mut cx,window);
    let mut elapsed=Vec::new();
    let mut counts=Vec::new();
    for _ in 0..20 {
        window.update(&mut cx,|view,_,cx| { CLEAR cx.notify(); }).unwrap();
        let start=std::time::Instant::now();
        cx.update_window(window.into(),|_,window,cx| {
            window.dispatch_event(gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                position:gpui::point(px(600.),px(350.)),
                delta:gpui::ScrollDelta::Pixels(gpui::point(px(0.),px(-84.))),
                ..Default::default()
            }),cx);
        }).unwrap();
        draw(&mut cx,window);
        elapsed.push(start.elapsed().as_secs_f64()*1000.);
        counts.push(cx.read(|cx| { let view=window.read(cx).unwrap(); COUNT }));
    }
    elapsed.sort_by(f64::total_cmp);
    println!("BENCH kind=KIND items=1250 frames=20 median_ms={:.3} min_ms={:.3} max_ms={:.3} counts={:?}",elapsed[10],elapsed[0],elapsed[19],counts);
}
'''.replace('EXPAND',expand).replace('CLEAR',clear).replace('COUNT',count).replace('KIND',kind)
    (src/'view_tests.rs').write_text(helpers+bench)
print(root)
