#![windows_subsystem = "windows"]
mod catalog;
mod discovery;
mod metrics;
use catalog::Game;
use metrics::iec;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{cell::RefCell, path::PathBuf, rc::Rc};
slint::include_modules!();
type Entry = (PathBuf, String, String);
fn rows(v: Vec<Row>) -> ModelRc<Row> {
    Rc::new(VecModel::from(v)).into()
}
fn render(ui: &AppWindow, data: &[Game], q: &str, scope: &str, ds: bool) {
    let map = totals(data.iter().map(|g| (g.drive.as_str(), g.size)));
    let max = map.values().copied().max().unwrap_or(1).max(1) as f32;
    ui.set_total(iec(map.values().sum()).into());
    ui.set_count(data.len() as i32);
    ui.set_ds(data.iter().filter(|g| !g.hints.is_empty()).count() as i32);
    ui.set_drives(rows(
        map.into_iter()
            .map(|(name, n)| Row {
                name: name.into(),
                size: iec(n).into(),
                ratio: n as f32 / max,
                ..Default::default()
            })
            .collect(),
    ));
    let largest = data.first().map_or(1, |g| g.size.max(1)) as f32;
    let query = q.to_lowercase();
    ui.set_games(rows(data.iter().filter(|g| (scope.is_empty()||g.drive==scope)&&(!ds||!g.hints.is_empty())&&g.title.to_lowercase().contains(&query)).map(|g|{
 let status=if g.hints.is_empty(){"DS belum diketahui"}else{"DS · Indikasi"};
 let meta=format!("{}   /   {}   /   {}{}",g.platform,g.drive,status,if g.incomplete{"   /   Parsial"}else{""});
 let evidence=if g.hints.is_empty(){"Tidak ada petunjuk lokal. Dukungan belum diketahui.".into()}else{g.hints.iter().take(3).cloned().collect::<Vec<_>>().join("\n")};
 Row{name:g.title.as_str().into(),size:iec(g.size).into(),ratio:g.size as f32/largest,detail:format!("{meta}\n\n{}\n\nUkuran logis terukur: {}\n\nDirectStorage\n{evidence}\n\nKeberadaan DLL tidak membuktikan penggunaan DirectStorage saat bermain atau dekompresi GPU aktif.",g.path.display(),iec(g.size)).into(),meta:meta.into()}
 }).collect()));
}
fn main() -> Result<(), slint::PlatformError> {
    let ui = AppWindow::new()?;
    let data = Rc::new(RefCell::new(Vec::<Game>::new()));
    let weak = ui.as_weak();
    let cache = data.clone();
    ui.on_filter(move |q, scope, ds| {
        if let Some(u) = weak.upgrade() {
            render(&u, &cache.borrow(), &q, &scope, ds)
        }
    });
    let manual = RefCell::new(Vec::<Entry>::new());
    let weak = ui.as_weak();
    let (tx, rx) = std::sync::mpsc::channel::<Vec<Game>>();
    ui.on_scan(move |add| {
        let Some(u) = weak.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        if add {
            let Some(path) = rfd::FileDialog::new()
                .set_title("Pilih folder satu game")
                .pick_folder()
            else {
                return;
            };
            let Some(name) = path.file_name() else { return };
            manual.borrow_mut().push((
                path.clone(),
                name.to_string_lossy().into_owned(),
                "Manual".into(),
            ));
        }
        u.set_busy(true);
        let manual = manual.borrow().clone();
        let tx = tx.clone();
        let weak = u.as_weak();
        std::thread::spawn(move || {
            let mut entries = discovery::discover();
            entries.extend(manual);
            let mut seen = std::collections::HashSet::new();
            let mut games = vec![];
            for (path, title, platform) in entries {
                if path.file_name().is_none() || !path.is_absolute() {
                    continue;
                }
                let Ok(path) = path.canonicalize() else {
                    continue;
                };
                if !seen.insert(path.clone()) {
                    continue;
                }
                let mut g = catalog::inspect(&path);
                g.title = title;
                g.platform = platform;
                games.push(g);
            }
            games.sort_by_key(|g| std::cmp::Reverse(g.size));
            if tx.send(games).is_ok() {
                let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
            }
        });
    });
    let weak = ui.as_weak();
    ui.on_ready(move || {
        if let (Some(u), Ok(games)) = (weak.upgrade(), rx.try_recv()) {
            data.replace(games);
            u.invoke_refresh();
            u.set_busy(false);
        }
    });
    ui.invoke_scan(false);
    ui.run()
}
#[test]
fn drive_totals() {
    let data = [("C:", 10), ("D:", 20), ("C:", 5)];
    assert_eq!(
        totals(data).into_iter().collect::<Vec<_>>(),
        [("C:", 15), ("D:", 20)]
    );
}
fn totals<'a>(
    items: impl IntoIterator<Item = (&'a str, u128)>,
) -> std::collections::BTreeMap<&'a str, u128> {
    let mut result = std::collections::BTreeMap::new();
    for (k, v) in items {
        *result.entry(k).or_default() += v
    }
    result
}
