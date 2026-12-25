#![windows_subsystem = "windows"]
mod catalog;
mod compact;
mod discovery;
mod engine;
mod metrics;
mod store;
use catalog::Game;
use metrics::iec;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{cell::RefCell, rc::Rc};
slint::include_modules!();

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
 Row{key:g.path.to_string_lossy().as_ref().into(),can:g.candidates>0&&!g.incomplete&&g.hints.is_empty(),restore:g.wof>0,name:g.title.as_str().into(),size:iec(g.size).into(),ratio:g.size as f32/largest,detail:format!("{meta}\n\n{}\n\nUkuran logis: {} · {} file WOF\nKandidat: {} file / {}\n\nDirectStorage\n{evidence}\n\nKeberadaan DLL tidak membuktikan penggunaan DirectStorage saat bermain atau dekompresi GPU aktif.",g.path.display(),iec(g.size),g.wof,g.candidates,iec(g.eligible)).into(),meta:meta.into()}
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

    let weak = ui.as_weak();
    let (tx, rx) = std::sync::mpsc::channel::<(Vec<Game>, String)>();
    ui.on_scan(move |add| {
        let Some(u) = weak.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        let added = if add {
            let Some(p) = rfd::FileDialog::new()
                .set_title("Pilih folder satu game")
                .pick_folder()
            else {
                return;
            };
            if p.file_name().is_none() {
                u.set_notice("Pilih satu folder, bukan seluruh drive".into());
                return;
            }
            Some(p)
        } else {
            None
        };
        u.set_busy(true);
        u.set_notice("".into());
        let tx = tx.clone();
        let weak = u.as_weak();
        std::thread::spawn(move || {
            let mut entries = discovery::discover();
            let mut notice = String::new();
            let paths = store::load(added.as_deref()).unwrap_or_else(|e| {
                notice = format!("Folder manual tidak tersimpan: {e}");
                added.into_iter().collect()
            });
            for path in paths {
                if let Some(name) = path.file_name() {
                    entries.push((
                        path.clone(),
                        name.to_string_lossy().into_owned(),
                        "Manual".into(),
                    ));
                }
            }
            if let Ok(history) = store::connect().and_then(|db| store::history(&db)) {
                let _ = weak.upgrade_in_event_loop(move |u| {
                    u.set_history(rows(
                        history
                            .into_iter()
                            .map(|(title, meta)| Row {
                                name: title.into(),
                                meta: meta.into(),
                                ..Default::default()
                            })
                            .collect(),
                    ))
                });
            }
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
            if tx.send((games, notice)).is_ok() {
                let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
            }
        });
    });
    let weak = ui.as_weak();
    let library = data.clone();
    ui.on_ready(move || {
        if let (Some(u), Ok((games, notice))) = (weak.upgrade(), rx.try_recv()) {
            data.replace(games);
            u.set_notice(notice.into());
            u.invoke_refresh();
            u.set_busy(false);
        }
    });
    let weak = ui.as_weak();
    ui.on_benchmark(move || {
        let Some(u) = weak.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        let Some(file) = rfd::FileDialog::new()
            .set_title("Pilih file aset game minimal 1 MiB")
            .pick_file()
        else {
            return;
        };
        u.set_busy(true);
        u.set_testing(true);
        u.set_results(rows(vec![]));
        u.set_sample("Menguji salinan…".into());
        let weak = u.as_weak();
        std::thread::spawn(move || {
            let result = compact::benchmark(&file);
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_busy(false);
                u.set_testing(false);
                match result {
                    Ok(values) => {
                        u.set_sample(
                            file.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .as_ref()
                                .into(),
                        );
                        u.set_results(rows(
                            values
                                .into_iter()
                                .map(|(mode, n)| {
                                    let ratio = n as f32 / 1048576.0;
                                    Row {
                                        name: mode.into(),
                                        size: iec(n.into()).into(),
                                        ratio: ratio.min(1.0),
                                        meta: format!("{:.1}%", 100.0 * (1.0 - ratio))
                                            .replace('.', ",")
                                            .into(),
                                        ..Default::default()
                                    }
                                })
                                .collect(),
                        ));
                    }
                    Err(e) => u.set_sample(format!("Uji gagal: {e}").into()),
                }
            });
        });
    });
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    };
    let pending = Arc::new(Mutex::new(None));
    let slot = pending.clone();
    let weak = ui.as_weak();
    ui.on_review(move|key,index|{
    let Some(u)=weak.upgrade() else{return};if u.get_busy(){return}
    let data=library.borrow();let Some(game)=data.iter().find(|g|g.path.to_str()==Some(key.as_str())) else{return};let path=game.path.clone();let method=if index == -1{None}else{let Some(m)=compact::MODES.get(index as usize)else{return};Some(*m)};
    let slot=slot.clone();let weak=u.as_weak();u.set_busy(true);u.set_message("Memeriksa aset dan ruang kosong…".into());
    std::thread::spawn(move||{
    let result=store::connect().and_then(|db|engine::prepare(&db,&path,method)).map_err(|e|e.to_string());
    let _=weak.upgrade_in_event_loop(move|u|{u.set_busy(false);match result{Ok(plan)=>{
    u.set_message(format!("{} · {} file · {}\n{}\n\nTutup game dan launcher. Jangan jalankan pembaruan selama proses. Batalkan hanya menghentikan file berikutnya.",method.unwrap_or("Dekompresi"),plan.count(),iec(plan.total()),path.display()).into());*slot.lock().unwrap()=Some(plan);u.set_reviewing(true)},Err(err)=>u.set_message(err.into())}});});});
    let signal = Arc::new(AtomicU8::new(0));
    let ctrl = signal.clone();
    ui.on_control(move |value| ctrl.store(value as u8, Ordering::Release));
    let weak = ui.as_weak();
    ui.on_start(move || {
        let Some(u) = weak.upgrade() else { return };
        if u.get_busy() || !u.get_reviewing() {
            return;
        }
        let Some(plan) = pending.lock().unwrap().take() else {
            return;
        };
        u.set_busy(true);
        u.set_reviewing(false);
        u.set_running(true);
        u.set_progress(0.);
        u.set_message("Memeriksa ulang…".into());
        let control = signal.clone();
        control.store(0, Ordering::Release);
        let weak = u.as_weak();
        std::thread::spawn(move || {
            let last = std::cell::Cell::new(std::time::Instant::now());
            let result = store::connect().and_then(|mut db| {
                engine::run(&mut db, plan, &control, |done, total| {
                    if done == total || last.get().elapsed().as_millis() >= 100 {
                        last.set(std::time::Instant::now());
                        let _ = weak.upgrade_in_event_loop(move |u| {
                            u.set_progress(done as f32 / total as f32);
                            u.set_message(format!("{done} / {total} file terverifikasi").into());
                        });
                    }
                })
            });
            let msg = match result {
                Ok(n) => format!("Selesai · {n} file terverifikasi"),
                Err(e) => format!("Terhenti · {e}. File yang sudah selesai tetap berubah."),
            };
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_running(false);
                u.set_busy(false);
                u.set_finished(true);
                u.set_message(msg.into());
                u.invoke_scan(false);
            });
        });
    });
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        if weak.upgrade().is_some_and(|u| u.get_running()) {
            slint::CloseRequestResponse::KeepWindowShown
        } else {
            slint::CloseRequestResponse::HideWindow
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
