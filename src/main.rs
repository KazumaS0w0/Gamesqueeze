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
    let saved: u128 = data.iter().map(|g| g.saved).sum();
    let potential: u128 = data.iter().filter_map(|g| g.estimate).sum();
    let coverage: u128 = data.iter().map(|g| g.covered).sum();
    ui.set_savings(
        if data.iter().any(|g| g.incomplete) {
            format!("{} *", iec(saved))
        } else {
            iec(saved)
        }
        .into(),
    );
    ui.set_potential(
        if coverage == 0 {
            "—".to_owned()
        } else {
            format!("≈ {}", iec(potential))
        }
        .into(),
    );
    ui.set_coverage(
        if coverage == 0 {
            "Belum dianalisis".to_owned()
        } else {
            format!("Dari {} aset", iec(coverage))
        }
        .into(),
    );
    ui.set_available(data.iter().filter(|g| g.ready()).count() as i32);
    ui.set_total(iec(map.values().sum()).into());
    ui.set_count(data.len() as i32);
    ui.set_ds(data.iter().filter(|g| !g.hints.is_empty()).count() as i32);
    ui.set_drives(rows(
        map.into_iter()
            .map(|(name, n)| Row {
                name: name.into(),
                meta: format!(
                    "Hemat {}",
                    iec(data
                        .iter()
                        .filter(|g| g.drive == name)
                        .map(|g| g.saved)
                        .sum())
                )
                .into(),
                saving: data
                    .iter()
                    .filter(|g| g.drive == name)
                    .map(|g| g.saved)
                    .sum::<u128>() as f32
                    / max,
                size: iec(n).into(),
                ratio: n as f32 / max,
                ..Default::default()
            })
            .collect(),
    ));
    let largest = data.first().map_or(1, |g| g.size.max(1)) as f32;
    let query = q.to_lowercase();
    let page = ui.get_page();
    ui.set_games(rows(data.iter().filter(|g| (page!=7 || g.managed&&g.ready())&&(page!=8||g.restore)&&(scope.is_empty()||g.drive==scope)&&(!ds||!g.hints.is_empty())&&g.title.to_lowercase().contains(&query)).map(|g|{
 let status=if g.hints.is_empty(){"DS belum diketahui"}else{"DS · Indikasi"};
 let meta=format!("{}   /   {}   /   {}{}",g.platform,g.drive,status,if g.incomplete{"   /   Parsial"}else{""});
 let estimate=g.estimate.map(|n|format!("≈ {}",iec(n))).unwrap_or_else(||"—".into());
 let meta=format!("{meta}   ·   Hemat {}   ·   Potensi {estimate}",iec(g.saved));
 let evidence=if g.hints.is_empty(){"Tidak ada petunjuk lokal. Dukungan belum diketahui.".into()}else{g.hints.iter().take(3).cloned().collect::<Vec<_>>().join("\n")};
 Row{key:g.path.to_string_lossy().as_ref().into(),saving:g.saved as f32/largest,can:g.ready(),restore:g.restore,name:g.title.as_str().into(),size:iec(g.size).into(),ratio:g.size as f32/largest,detail:format!("{meta}\n\n{}\n\nUkuran logis: {} · {} file WOF\nKandidat: {} file / {}\n\nDirectStorage\n{evidence}\n\nKeberadaan DLL tidak membuktikan penggunaan DirectStorage saat bermain atau dekompresi GPU aktif.",g.path.display(),iec(g.size),g.wof,g.candidates,iec(g.eligible)).into(),meta:meta.into()}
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
    let analysis_tx = tx.clone();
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
            let db = store::connect().ok();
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
                if let Some(db) = &db
                    && let Ok((managed, restore)) = engine::managed(db, &path)
                {
                    g.managed = managed;
                    g.restore = restore;
                }
                g.title = title;
                g.platform = platform;
                games.push(g);
            }
            let roots = games.iter().map(|g| g.path.clone()).collect::<Vec<_>>();
            for g in &mut games {
                if overlap(&g.path, &roots) {
                    g.incomplete = true;
                    g.size = 0;
                    g.saved = 0;
                    g.platform
                        .push_str(" · Folder tumpang tindih, tidak dihitung");
                }
            }
            games.sort_by_key(|g| std::cmp::Reverse(g.size));
            if games.iter().any(|g| g.incomplete) && notice.is_empty() {
                notice =
                    "* Sebagian file tidak terukur. Total hanya mencakup data yang terbaca.".into();
            }
            if tx.send((games, notice)).is_ok() {
                let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
            }
        });
    });
    let weak = ui.as_weak();
    let library = data.clone();
    let analysis = data.clone();
    let w = ui.as_weak();
    ui.on_analyze(move||{let Some(u)=w.upgrade() else{return};if u.get_busy(){return}u.set_busy(true);u.set_analyzing(true);let mut games=analysis.borrow().clone();let tx=analysis_tx.clone();let weak=u.as_weak();std::thread::spawn(move||{for game in &mut games{game.analyze();}let note="XPRESS8K · sampel 1 MiB dari maksimal 8 aset terbesar per game. Estimasi bukan jaminan.";if tx.send((games,note.into())).is_ok(){let _=weak.upgrade_in_event_loop(|u|{u.set_analyzing(false);u.invoke_ready();});}});});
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
     let method=if index==-1{None}else{let Some(m)=compact::MODES.get(index as usize)else{return};Some(*m)};
     let data=library.borrow();let all=key.is_empty();
     let targets=data.iter().filter(|g|if all{g.ready()}else{g.path.to_str()==Some(key.as_str())}).map(|g|(g.title.clone(),g.path.clone())).collect::<Vec<_>>();
     let excluded=data.len().saturating_sub(targets.len());
     let slot=slot.clone();let weak=u.as_weak();u.set_busy(true);u.set_message("Memeriksa aset dan ruang kosong…".into());
     std::thread::spawn(move||{
       let mut plans=vec![];let mut lines=vec![];
       match store::connect(){Ok(db)=>for (name,path) in targets{match engine::prepare(&db,&path,method){Ok(plan)=>{lines.push(format!("{name} · {} file · {}\n{}",plan.count(),iec(plan.total()),path.display()));plans.push(plan)},Err(e)=>lines.push(format!("Lewati {name}: {e}"))}},Err(err)=>lines.push(err.to_string())}
       if all{lines.push(format!("{excluded} instalasi tanpa kandidat aman tidak dipilih."));}
       let summary=format!("{} · {} game · {} file · {}\n\nTutup game dan launcher sebelum mulai. Pembatalan tidak membatalkan file yang selesai.\n\n{}",method.unwrap_or("Dekompresi"),plans.len(),plans.iter().map(engine::Plan::count).sum::<usize>(),iec(plans.iter().map(engine::Plan::total).sum()),lines.join("\n\n"));
       let _=weak.upgrade_in_event_loop(move|u|{u.set_busy(false);u.set_message(summary.into());if !plans.is_empty(){*slot.lock().unwrap()=Some(plans);u.set_reviewing(true)}else{u.set_finished(true)}});
     });
    });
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
                engine::batch(&mut db, plan, &control, |done, total, name| {
                    if done == 0 || done == total || last.get().elapsed().as_millis() >= 100 {
                        last.set(std::time::Instant::now());
                        let name = name.to_owned();
                        let _ = weak.upgrade_in_event_loop(move |u| {
                            u.set_progress(done as f32 / total as f32);
                            u.set_message(
                                format!("{name} · {done} / {total} file terverifikasi").into(),
                            );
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
#[test]
fn overlapping_roots() {
    let paths = [
        PathBuf::from(r"D:\Games\One"),
        PathBuf::from(r"D:\Games\One\Data"),
        PathBuf::from(r"D:\Games\Two"),
    ];
    assert!(overlap(&paths[1], &paths));
    assert!(overlap(&paths[0], &paths));
    assert!(!overlap(&paths[2], &paths));
}
use std::path::{Path, PathBuf};
fn overlap(p: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|r| r != p && (r.starts_with(p) || p.starts_with(r)))
}
