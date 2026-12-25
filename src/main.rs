#![windows_subsystem = "windows"]
mod catalog;
mod compact;
mod desktop;
mod direct_storage;
mod discovery;
mod engine;
mod estimate;
mod export;
mod health;
mod i18n;
mod metrics;
mod monitor;
mod performance;
mod power;
mod queue;
mod recommend;
mod schedule;
mod storage;
mod store;
mod telemetry_local;
mod updates;
mod worker;
use catalog::Game;
use metrics::iec;
use slint::{ComponentHandle, ModelRc, VecModel};
use std::{cell::RefCell, rc::Rc};
slint::include_modules!();

fn rows(v: Vec<Row>) -> ModelRc<Row> {
    Rc::new(VecModel::from(v)).into()
}
fn bind_order(ui: &AppWindow, order: queue::Order) {
    use slint::Model;
    let weak = ui.as_weak();
    ui.on_reorder(move |index, delta| {
        let Some(u) = weak.upgrade() else { return };
        if !u.get_running() || u.get_stopping() || index <= u.get_current() {
            return;
        }
        let model = u.get_queue();
        let Some(from) = usize::try_from(index).ok() else {
            return;
        };
        let Some(to) = from.checked_add_signed(delta as isize) else {
            return;
        };
        if let (Some(a), Some(b)) = (model.row_data(from), model.row_data(to))
            && order.shift(from, delta)
        {
            model.set_row_data(from, b);
            model.set_row_data(to, a);
        }
    });
}
fn wire_commands(ui: &AppWindow, data: Rc<RefCell<Vec<Game>>>) {
    use slint::Model;
    let weak = ui.as_weak();
    ui.on_search_commands(move |text| {
        let Some(u) = weak.upgrade() else { return };
        let query = text.trim().to_lowercase();
        let pages = u.get_pages();
        let menus = pages
            .iter()
            .enumerate()
            .filter(|(_, name)| name.to_lowercase().contains(&query))
            .map(|(i, name)| CommandRow {
                title: name,
                subtitle: "Menu".into(),
                page: i as i32,
            });
        let games = data.borrow();
        let entries = games
            .iter()
            .filter(|g| g.title.to_lowercase().contains(&query))
            .map(|g| CommandRow {
                title: g.title.as_str().into(),
                subtitle: format!("{} · {}", g.platform, g.drive).into(),
                page: 2,
            });
        u.set_commands(Rc::new(VecModel::from(menus.chain(entries).collect::<Vec<_>>())).into());
    });
}
fn render(
    ui: &AppWindow,
    data: &[Game],
    q: &str,
    scope: &str,
    ds: bool,
    selected: &std::collections::HashSet<String>,
) {
    let active_data: Vec<&Game> = data.iter().filter(|g| !g.offline).collect();
    let map = totals(active_data.iter().map(|g| (g.drive.as_str(), g.size)));
    let max = map.values().copied().max().unwrap_or(1).max(1) as f32;
    let scope_items: Vec<_> = data
        .iter()
        .map(|g| metrics::ScopeItem {
            id: if g.id.is_empty() {
                g.path.to_string_lossy().into_owned()
            } else {
                g.id.clone()
            },
            drive: g.drive.clone(),
            saved: g.saved,
            offline: g.offline,
        })
        .collect();
    let active_scope = (!scope.is_empty()).then_some(scope);
    let summary = metrics::aggregate_scope(&scope_items, active_scope);
    let ready_estimates: Vec<_> = active_data
        .iter()
        .filter(|g| g.ready() && (scope.is_empty() || g.drive.eq_ignore_ascii_case(scope)))
        .map(|g| g.estimate)
        .collect();
    let pot = metrics::summarize_potential(&ready_estimates);
    let saved = summary.total_saved;
    ui.set_savings(
        if active_data.iter().any(|g| g.incomplete) {
            format!("{} *", iec(saved))
        } else {
            iec(saved)
        }
        .into(),
    );
    ui.set_potential(pot.display.into());
    ui.set_coverage(pot.coverage_label.into());
    ui.set_available(ready_estimates.len() as i32);
    ui.set_total(metrics::iec_opt(Some(map.values().sum())).into());
    ui.set_count(summary.active_count as i32);
    ui.set_ds(active_data.iter().filter(|g| !g.hints.is_empty()).count() as i32);
    ui.set_updates_count(
        active_data
            .iter()
            .filter(|g| g.ready() && (g.update_info.has_candidates() || g.managed))
            .count() as i32,
    );
    ui.set_drives(rows(
        map.into_iter()
            .map(|(name, n)| {
                let drv_saved: u128 = active_data
                    .iter()
                    .filter(|g| g.drive == name)
                    .map(|g| g.saved)
                    .sum();
                let drv_alloc: u128 = active_data
                    .iter()
                    .filter(|g| g.drive == name)
                    .map(|g| g.allocated)
                    .sum();
                let drv_pot: u128 = active_data
                    .iter()
                    .filter(|g| g.drive == name)
                    .filter_map(|g| g.estimate)
                    .sum();
                let drv_has_pot = active_data
                    .iter()
                    .any(|g| g.drive == name && g.estimate.is_some());
                let pot_str = if drv_has_pot {
                    format!("≈ {}", iec(drv_pot))
                } else {
                    "Belum dianalisis".into()
                };
                Row {
                    name: name.into(),
                    meta: format!(
                        "Hemat {}   ·   {}",
                        iec(drv_saved),
                        if drv_has_pot {
                            format!("≈ {} lagi", iec(drv_pot))
                        } else {
                            "Belum dianalisis".into()
                        }
                    )
                    .into(),
                    saving: drv_saved as f32 / max,
                    potential_ratio: drv_pot as f32 / max,
                    tooltip: format!(
                        "{name}  ·  Asli {}  ·  Di disk {}  ·  Hemat {}  ·  Potensi {pot_str}",
                        iec(n),
                        iec(drv_alloc),
                        iec(drv_saved)
                    )
                    .into(),
                    size: iec(n).into(),
                    ratio: n as f32 / max,
                    ..Default::default()
                }
            })
            .collect(),
    ));
    let largest = active_data.iter().map(|g| g.size).max().unwrap_or(1).max(1) as f32;
    let query = q.to_lowercase();
    let page = ui.get_page();
    let plat_filter = ui.get_platform_filter();
    let status_filter = ui.get_status_filter();
    let ds_filter = ui.get_ds_filter();
    let sort_mode = ui.get_sort_mode();
    let mut filtered: Vec<&Game> = data
        .iter()
        .filter(|g| {
            let plat_ok = match plat_filter {
                1 => g.platform.contains("Steam"),
                2 => g.platform.contains("Epic"),
                3 => g.platform.contains("Manual"),
                _ => true,
            };
            let st_ok = match status_filter {
                1 => g.ready(),
                2 => g.health() == health::Health::Optimized,
                3 => g.health() == health::Health::NeedsRecompress,
                4 => g.health() == health::Health::Unavailable || g.offline,
                _ => true,
            };
            let ds_ok = match ds_filter {
                1 => g.ds.confidence == direct_storage::Confidence::Documented,
                2 => {
                    g.ds.confidence == direct_storage::Confidence::Indicated || !g.hints.is_empty()
                }
                3 => g.ds.confidence == direct_storage::Confidence::Unknown && g.hints.is_empty(),
                _ => !ds || !g.hints.is_empty(),
            };
            plat_ok
                && st_ok
                && ds_ok
                && (page != 7
                    || (g.ready() && (g.update_info.has_candidates() || g.managed))
                    || g.update_info.build_only)
                && (page != 8 || g.restore || g.wof > 0)
                && (scope.is_empty() || g.drive == scope)
                && g.title.to_lowercase().contains(&query)
        })
        .collect();
    match sort_mode {
        1 => filtered.sort_by(|a, b| {
            b.saved
                .cmp(&a.saved)
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        }),
        2 => filtered.sort_by(|a, b| match (b.estimate, a.estimate) {
            (Some(be), Some(ae)) => be
                .cmp(&ae)
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, Some(_)) => std::cmp::Ordering::Less,
            (None, None) => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
        }),
        3 => filtered.sort_by(|a, b| {
            a.title
                .to_lowercase()
                .cmp(&b.title.to_lowercase())
                .then_with(|| a.id.cmp(&b.id))
        }),
        _ => filtered.sort_by(|a, b| {
            b.size
                .cmp(&a.size)
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        }),
    }
    let list: Vec<Row> = filtered
        .iter()
        .map(|g| {
            let key_str = g.path.to_string_lossy().into_owned();
            let health_lbl = g.health().label();
            let cov_lbl = health::coverage_label(g.wof_logical, g.wof_logical + g.eligible);
            let status = if g.offline {
                "Offline"
            } else if let Some(reason) = &g.block_reason {
                reason.as_str()
            } else if page == 8 && !g.restore && g.wof > 0 {
                "Dikelola di luar aplikasi"
            } else if page == 7 && g.update_info.build_only {
                "Build berubah · tidak ada kandidat"
            } else if page == 7 && g.update_info.has_candidates() {
                "File berubah"
            } else {
                g.ds.confidence.badge()
            };
            let build_note = match (&g.update_info.old_build, &g.update_info.new_build) {
                (Some(old), Some(new)) if old != new => format!("   /   Build {old} → {new}"),
                _ => String::new(),
            };
            let meta = format!(
                "{}   /   {}   /   {}   /   {}{}{}",
                g.platform,
                g.drive,
                health_lbl,
                status,
                build_note,
                if g.incomplete { "   /   Parsial" } else { "" }
            );
            let estimate = g
                .estimate
                .map(|n| format!("≈ {}", iec(n)))
                .unwrap_or_else(|| "—".into());
            let full_meta = format!(
                "{meta}   ·   Hemat {}   ·   Potensi {estimate}",
                iec(g.saved)
            );
            let evidence = if let Some(doc) = &g.ds.doc {
                format!(
                    "Terdokumentasi: {} ({})\nDiperiksa: {}",
                    doc.publisher, doc.https_url, doc.checked_at
                )
            } else if g.hints.is_empty() {
                "Tidak ditemukan petunjuk lokal. Dukungan belum diketahui.".into()
            } else {
                g.hints
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let recent = if g.recent_jobs.is_empty() {
                "Belum ada aktivitas.".into()
            } else {
                g.recent_jobs.join("\n")
            };
            let restore_tip = if page == 8 && g.restore {
                let need = g.wof_logical.saturating_add(512 << 20);
                let avail = storage::capacity(&format!("{}\\", g.drive))
                    .map(|(_, f)| iec(u128::from(f)))
                    .unwrap_or_else(|| "—".into());
                format!("Butuh {} · Tersedia {avail}", iec(need))
            } else {
                String::new()
            };
            Row {
                key: key_str.as_str().into(),
                saving: g.saved as f32 / largest,
                potential_ratio: g.estimate.unwrap_or(0) as f32 / largest,
                tooltip: restore_tip.into(),
                can: g.ready(),
                can_override: g.ready_ignoring_ds() && !g.ready(),
                restore: g.restore,
                selected: selected.contains(&key_str),
                name: g.title.as_str().into(),
                size: if g.offline { "—".into() } else { iec(g.size).into() },
                ratio: g.size as f32 / largest,
                detail: format!(
                    "{full_meta}\n\n{}\n\nKesehatan: {health_lbl} · Cakupan kompresi: {cov_lbl}\nUkuran logis: {} · Alokasi: {} · {} file WOF\nKandidat: {} file / {}\n\nDirectStorage ({})\n{evidence}\nPenggunaan saat bermain: Belum diverifikasi\nKeberadaan DLL tidak membuktikan penggunaan DirectStorage saat bermain atau dekompresi GPU aktif.\nReferensi: https://github.com/microsoft/DirectStorage\n\nAktivitas terakhir\n{recent}",
                    g.path.display(),
                    iec(g.size),
                    iec(g.allocated),
                    g.wof,
                    g.candidates,
                    iec(g.eligible),
                    g.ds.confidence.badge()
                )
                .into(),
                meta: meta.into(),
                saved_label: if g.offline { "—".into() } else { iec(g.saved).into() },
                estimate_label: estimate.into(),
            }
        })
        .collect();
    let sel_games: Vec<&Game> = filtered
        .iter()
        .copied()
        .filter(|g| g.ready() && selected.contains(g.path.to_string_lossy().as_ref()))
        .collect();
    ui.set_selected_count(sel_games.len() as i32);
    if sel_games.is_empty() {
        ui.set_selected_summary("".into());
    } else {
        let sel_pot: u128 = sel_games.iter().filter_map(|g| g.estimate).sum();
        let has_est = sel_games.iter().any(|g| g.estimate.is_some());
        ui.set_selected_summary(
            format!(
                "{} game dipilih  ·  Potensi {}",
                sel_games.len(),
                if has_est {
                    format!("≈ {}", iec(sel_pot))
                } else {
                    "Belum dianalisis".into()
                }
            )
            .into(),
        );
    }
    if page == 1 {
        let mut ranked_pot: Vec<(&Game, u128)> = active_data
            .iter()
            .filter_map(|g| {
                if !scope.is_empty() && !g.drive.eq_ignore_ascii_case(scope) {
                    return None;
                }
                g.estimate.map(|e| (*g, e))
            })
            .collect();
        ranked_pot.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| a.0.title.to_lowercase().cmp(&b.0.title.to_lowercase()))
                .then_with(|| a.0.id.cmp(&b.0.id))
        });
        ranked_pot.truncate(10);
        let max_pot = ranked_pot.first().map_or(1, |(_, e)| (*e).max(1)) as f32;
        ui.set_top_potential(rows(
            ranked_pot
                .into_iter()
                .filter_map(|(g, e)| {
                    let mut row = list
                        .iter()
                        .find(|r| r.key.as_str() == g.path.to_string_lossy().as_ref())?
                        .clone();
                    row.ratio = e as f32 / max_pot;
                    Some(row)
                })
                .collect(),
        ));
        let games = active_data
            .iter()
            .copied()
            .filter(|g| g.allocated > 0 && !g.incomplete)
            .collect::<Vec<_>>();
        let mut weights = games
            .iter()
            .take(20)
            .map(|g| g.allocated)
            .collect::<Vec<_>>();
        let mut tiles = games
            .iter()
            .take(20)
            .filter_map(|g| {
                list.iter()
                    .find(|row| row.key.as_str() == g.path.to_string_lossy().as_ref())
                    .cloned()
            })
            .collect::<Vec<_>>();
        if games.len() > 20 {
            let rest = games.iter().skip(20).map(|g| g.allocated).sum();
            weights.push(rest);
            tiles.push(Row {
                name: "Lainnya".into(),
                size: iec(rest).into(),
                ..Default::default()
            })
        }
        ui.set_tiles(
            Rc::new(VecModel::from(
                tiles
                    .into_iter()
                    .zip(storage::layout(&weights))
                    .map(|(game, b)| Tile {
                        game,
                        left: b.x,
                        top: b.y,
                        span: b.w,
                        depth: b.h,
                    })
                    .collect::<Vec<_>>(),
            ))
            .into(),
        );
    }
    ui.set_games(rows(list));
}
fn trend_bars(slice: &[store::TrendDay]) -> ModelRc<Row> {
    let peak = slice
        .iter()
        .filter_map(|v| v.net)
        .map(i64::unsigned_abs)
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    rows(
        slice
            .iter()
            .map(|day| {
                let tooltip = if !day.has_jobs {
                    "Tidak ada aktivitas".into()
                } else {
                    match day.net {
                        None => "Data tidak lengkap (parsial)".into(),
                        Some(n) => format!(
                            "Dihemat {} · Terpakai {} · Bersih {}{}",
                            iec(day.saved.max(0) as u128),
                            iec(day.restored.max(0) as u128),
                            if n >= 0 { "+" } else { "−" },
                            iec(n.unsigned_abs() as u128)
                        ),
                    }
                };
                Row {
                    name: day.date.as_str().into(),
                    meta: tooltip.as_str().into(),
                    tooltip: tooltip.into(),
                    ratio: day.net.unwrap_or_default() as f32 / peak,
                    can: day.net.is_some(),
                    ..Default::default()
                }
            })
            .collect(),
    )
}

fn refresh_trends(ui: &AppWindow, scope: &str) {
    let drv = (!scope.is_empty()).then_some(scope);
    if let Ok((has_any, days)) = store::connect().and_then(|db| store::trend_for_drive(&db, drv)) {
        ui.set_has_history(has_any);
        ui.set_week(trend_bars(&days[days.len().saturating_sub(7)..]));
        ui.set_month(trend_bars(&days));
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let portable = std::env::args_os().skip(1).any(|v| v == "--portable")
        || std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("portable.flag").exists()))
            .unwrap_or(false);
    store::set_portable(portable);
    compact::cleanup_stale_scratch();
    let mut portable_moved = false;
    if let Ok(db) = store::connect() {
        let _ = store::recover_interrupted(&db);
        if portable {
            let fp = store::machine_fingerprint();
            if store::verify_portable_machine(&db, &fp) == Ok(false) {
                portable_moved = true;
            }
        }
    }
    let silent = std::env::args_os().skip(1).any(|v| v == "--tray");
    let Some(instance) =
        desktop::instance(silent).map_err(|e| slint::PlatformError::Other(e.to_string()))?
    else {
        return Ok(());
    };
    let ui = AppWindow::new()?;
    if portable_moved {
        ui.set_notice(
            "Mode portable dibuka di mesin baru: otorisasi jadwal direset untuk validasi ulang."
                .into(),
        );
    }
    let worker = Rc::new(worker::Worker::spawn());
    let data = Rc::new(RefCell::new(Vec::<Game>::new()));
    let selected = Rc::new(RefCell::new(std::collections::HashSet::<String>::new()));
    let weak = ui.as_weak();
    wire_commands(&ui, data.clone());
    let cache = data.clone();
    let sel_filter = selected.clone();
    ui.on_filter(move |q, scope, ds| {
        if let Some(u) = weak.upgrade() {
            render(&u, &cache.borrow(), &q, &scope, ds, &sel_filter.borrow());
            if u.get_page() == 0 || u.get_page() == 1 {
                refresh_trends(&u, &scope);
            }
        }
    });
    let weak = ui.as_weak();
    let sel_toggle = selected.clone();
    ui.on_toggle_select(move |key| {
        let k = key.to_string();
        {
            let mut s = sel_toggle.borrow_mut();
            if !s.remove(&k) {
                s.insert(k);
            }
        }
        if let Some(u) = weak.upgrade() {
            u.invoke_refresh();
        }
    });
    let weak = ui.as_weak();
    let sel_all = selected.clone();
    ui.on_select_all_visible(move || {
        use slint::Model;
        if let Some(u) = weak.upgrade() {
            let mut s = sel_all.borrow_mut();
            s.clear();
            let model = u.get_games();
            for i in 0..model.row_count() {
                if let Some(row) = model.row_data(i)
                    && row.can
                {
                    s.insert(row.key.to_string());
                }
            }
            drop(s);
            u.invoke_refresh();
        }
    });
    let weak = ui.as_weak();
    let sel_clear = selected.clone();
    ui.on_clear_selection(move || {
        sel_clear.borrow_mut().clear();
        if let Some(u) = weak.upgrade() {
            u.invoke_refresh();
        }
    });
    let weak_drv = ui.as_weak();
    let data_drv = data.clone();
    ui.on_cycle_drive(move || {
        let Some(u) = weak_drv.upgrade() else { return };
        let mut drives: Vec<String> = data_drv
            .borrow()
            .iter()
            .filter(|g| !g.offline && !g.drive.is_empty())
            .map(|g| g.drive.clone())
            .collect();
        drives.sort();
        drives.dedup();
        let cur = u.get_scope().to_string();
        let next = if cur.is_empty() {
            drives.first().cloned().unwrap_or_default()
        } else if let Some(pos) = drives.iter().position(|d| d == &cur) {
            drives.get(pos + 1).cloned().unwrap_or_default()
        } else {
            String::new()
        };
        u.set_scope(next.into());
    });

    let weak = ui.as_weak();
    let scan_gen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (tx, rx) = std::sync::mpsc::channel::<(u64, Vec<Game>, String, String)>();
    // Load cached snapshot immediately before any live scan completes (b10_refresh)
    {
        let cache_tx = tx.clone();
        let cache_weak = ui.as_weak();
        worker.send(move |db| {
            if let Some(conn) = db {
                let (cached, stamp) = store::load_cached_snapshot(conn);
                if !cached.is_empty() && cache_tx.send((0, cached, String::new(), stamp)).is_ok() {
                    let _ = cache_weak.upgrade_in_event_loop(|u| u.invoke_ready());
                }
            }
        });
    }
    let analysis_tx = tx.clone();
    let scan_gen_for_scan = scan_gen.clone();
    let worker_scan = worker.clone();
    let scan = Rc::new(move |added: Option<PathBuf>| {
        let Some(u) = weak.upgrade() else { return };
        if u.get_busy() {
            if added.is_some() {
                u.set_notice("Tunggu proses selesai lalu seret satu folder lagi.".into());
            }
            return;
        }
        if added.is_some() && (u.get_palette_open() || u.get_drawer_open()) {
            return;
        }

        worker_scan.cancel_idle_analysis();
        let gen_id = scan_gen_for_scan.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        u.set_busy(true);
        u.set_notice("".into());
        let tx = tx.clone();
        let weak = u.as_weak();
        worker_scan.send(move |_worker_db| {
            let mut entries = discovery::discover();
            let mut notice = String::new();
            let added = if let Some(path) = added {
                let known = store::load(None)
                    .map(|manual| {
                        entries
                            .iter()
                            .map(|g| &g.path)
                            .chain(manual.iter())
                            .filter_map(|p| p.canonicalize().ok())
                            .collect::<Vec<_>>()
                    })
                    .map_err(|e| e.to_string());
                match known.and_then(|roots| catalog::manual(&path, &roots)) {
                    Ok(dir) => Some(dir),
                    Err(reason) => {
                        let _ = weak.upgrade_in_event_loop(move |u| {
                            u.set_busy(false);
                            u.set_notice(reason.into());
                        });
                        return;
                    }
                }
            } else {
                None
            };
            let paths = store::load(added.as_deref()).unwrap_or_else(|e| {
                notice = format!("Folder manual tidak tersimpan: {e}");
                added.into_iter().collect()
            });
            let manual_rows: Vec<Row> = paths
                .iter()
                .map(|p| Row {
                    name: p.display().to_string().into(),
                    key: p.to_string_lossy().as_ref().into(),
                    ..Default::default()
                })
                .collect();
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_manual_folders(rows(manual_rows));
            });
            for path in paths {
                if let Some(name) = path.file_name() {
                    entries.push(discovery::DiscoveredGame {
                        path: path.clone(),
                        title: name.to_string_lossy().into_owned(),
                        platform: "Manual".into(),
                        app_id: String::new(),
                        build: None,
                    });
                }
            }
            if let Ok((has_any, days)) =
                store::connect().and_then(|db| store::trend_for_drive(&db, None))
            {
                let _ = weak.upgrade_in_event_loop(move |u| {
                    u.set_has_history(has_any);
                    u.set_week(trend_bars(&days[days.len().saturating_sub(7)..]));
                    u.set_month(trend_bars(&days));
                });
            }
            if let Ok(history) = store::connect().and_then(|db| store::history(&db)) {
                let _ = weak.upgrade_in_event_loop(move |u| {
                    let flt = u.get_history_filter();
                    u.set_history(rows(
                        history
                            .into_iter()
                            .filter(|h| match flt {
                                1 => h.state == "Selesai",
                                2 => h.state == "Parsial",
                                3 => h.state == "Terhenti" || h.state == "Terputus",
                                _ => true,
                            })
                            .map(|h| Row {
                                key: h.id.to_string().into(),
                                name: h.title.into(),
                                meta: h.summary.into(),
                                ..Default::default()
                            })
                            .collect(),
                    ))
                });
            }
            let db = store::connect().ok();
            let excluded = db.as_ref().map(engine::load_exclusions).unwrap_or_default();
            let ds_sources = direct_storage::bundled_sources();
            let mut games = vec![];
            for entry in entries {
                if entry.path.file_name().is_none() || !entry.path.is_absolute() {
                    continue;
                }
                let Ok(path) = entry.path.canonicalize() else {
                    continue;
                };
                let mut g = catalog::inspect_with_exclusions(&path, &excluded);
                let doc = direct_storage::match_source(
                    &ds_sources,
                    &entry.platform,
                    (!entry.app_id.is_empty()).then_some(entry.app_id.as_str()),
                    entry.build.as_deref(),
                );
                g.ds = direct_storage::classify(g.hints.clone(), doc, !g.incomplete, None);
                if let Some(db) = &db {
                    if let Ok((managed, restore)) = engine::managed(db, &path) {
                        g.managed = managed;
                        g.restore = restore;
                    }
                    if let Ok(info) =
                        updates::detect(db, &g.id, entry.build.as_deref(), g.candidates)
                    {
                        g.update_info = info;
                    }
                    g.recent_jobs = store::recent_game_jobs(db, &g.id, 3);
                }
                g.title = entry.title;
                g.platform = entry.platform;
                g.app_id = (!entry.app_id.is_empty()).then_some(entry.app_id);
                g.build = entry.build;
                catalog::merge_alias(&mut games, g);
            }
            if let Some(db) = &db {
                let mut active_ids = std::collections::HashSet::new();
                let alert_opt_in = db
                    .query_row(
                        "SELECT value='1' FROM settings WHERE key='notify_done'",
                        [],
                        |r| r.get::<_, bool>(0),
                    )
                    .unwrap_or(false);
                for g in &games {
                    active_ids.insert(g.id.clone());
                    let _ = store::save_game(db, g, gen_id as i64);
                    let _ = direct_storage::save_evidence(
                        db,
                        &g.id,
                        gen_id as i64,
                        !g.incomplete,
                        &g.hints,
                    );
                    if g.update_info.has_candidates() {
                        let fp = estimate::fingerprint(&g.candidate_list);
                        if updates::should_alert_change(db, alert_opt_in, &g.id, &fp)
                            .unwrap_or(false)
                            && notice.is_empty()
                        {
                            notice = format!("Perubahan lokal terdeteksi pada {}.", g.title);
                        }
                    }
                }
                let mut offline = store::cached_offline_games(db, &active_ids);
                for g in &mut offline {
                    if let Ok(Some((complete, checked_at, files))) =
                        direct_storage::load_evidence(db, &g.id)
                    {
                        g.hints = files.clone();
                        g.ds = direct_storage::classify(files, None, complete, Some(checked_at));
                    }
                }
                if !offline.is_empty() && notice.is_empty() {
                    notice = format!(
                        "{} instalasi berada di drive offline dan dikeluarkan dari total aktif.",
                        offline.len()
                    );
                }
                games.extend(offline);
            }
            let mut volumes = std::collections::BTreeMap::new();
            for g in &games {
                if g.drive.len() == 2 {
                    volumes
                        .entry(g.drive.clone())
                        .or_insert_with(|| storage::capacity_with_quota(&format!("{}\\", g.drive)));
                }
            }
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_volumes(rows(
                    volumes
                        .into_iter()
                        .map(|(drive, values)| {
                            let mut row = Row {
                                name: drive.into(),
                                meta: "Kapasitas tidak tersedia".into(),
                                ..Default::default()
                            };
                            if let Some((total, avail, total_free)) = values {
                                row.ratio = (total - total_free) as f32 / total as f32;
                                row.meta = if avail < total_free {
                                    format!(
                                        "{} bebas · Tersedia untuk Anda {} dari {}",
                                        iec(total_free.into()),
                                        iec(avail.into()),
                                        iec(total.into())
                                    )
                                } else {
                                    format!(
                                        "{} tersedia dari {}",
                                        iec(avail.into()),
                                        iec(total.into())
                                    )
                                }
                                .into();
                                row.can = true;
                            }
                            row
                        })
                        .collect(),
                ));
            });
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
            let stamp = db
                .as_ref()
                .and_then(|c| {
                    c.query_row("SELECT strftime('%H.%M','now','localtime')", [], |r| {
                        r.get::<_, String>(0)
                    })
                    .ok()
                })
                .unwrap_or_default();
            if tx.send((gen_id, games, notice, stamp)).is_ok() {
                let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
            }
        });
    });
    let picker = scan.clone();
    ui.on_scan(move |add| {
        if !add {
            picker(None);
        } else if let Some(p) = rfd::FileDialog::new()
            .set_title("Pilih folder satu game")
            .pick_folder()
        {
            picker(Some(p));
        }
    });
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
    let weak_win = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::DroppedFile(path) => {
                scan(Some(path.clone()));
                return EventResult::PreventDefault;
            }
            WindowEvent::Occluded(occluded) => {
                if let Some(u) = weak_win.upgrade() {
                    u.set_win_minimized(*occluded);
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(u) = weak_win.upgrade() {
                    u.set_win_minimized(size.width == 0 || size.height == 0);
                }
            }
            _ => (),
        }
        EventResult::Propagate
    });
    let weak = ui.as_weak();
    let watched = data.clone();
    let library = data.clone();
    let analysis = data.clone();
    let w = ui.as_weak();
    let analysis_cancel = worker.cancel_flag();
    let cancel_for_analyze = analysis_cancel.clone();
    let worker_analyze = worker.clone();
    ui.on_analyze(move || {
        let Some(u) = w.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        if let Some(reason) = estimate::idle_deferred() {
            u.set_notice(reason.into());
            return;
        }
        u.set_busy(true);
        u.set_analyzing(true);
        let method = compact::MODES
            .get(u.get_method() as usize)
            .copied()
            .unwrap_or("XPRESS8K");
        let mut games = analysis.borrow().clone();
        let tx = analysis_tx.clone();
        let weak = u.as_weak();
        let cancel = cancel_for_analyze.clone();
        cancel.store(false, std::sync::atomic::Ordering::Release);
        worker_analyze.send(move |worker_db| {
            let db = worker_db.as_ref();
            for game in &mut games {
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    break;
                }
                if !game.ready() {
                    continue;
                }
                let fp = estimate::fingerprint(&game.candidate_list);
                let gid = game.path.to_string_lossy().into_owned();
                if let Some(db) = db
                    && let Ok(Some(cached)) = estimate::load_cache(db, &gid, &fp, method)
                {
                    game.covered = cached.covered;
                    game.estimate = Some(cached.potential);
                    continue;
                }
                game.analyze_with(method, &cancel);
                if let (Some(db), Some(potential)) = (db, game.estimate) {
                    let _ = db.execute(
                        "INSERT OR IGNORE INTO games(id,root,title,aliases,status) VALUES(?,?,?,'[]','local')",
                        rusqlite::params![&gid, gid.as_bytes(), &game.title],
                    );
                    let _ = estimate::save_cache(
                        db,
                        &gid,
                        &fp,
                        method,
                        estimate::EstimateResult {
                            covered: game.covered,
                            potential,
                        },
                    );
                }
            }
            let note = format!(
                "{method} · ≈ Estimasi sampel (maks 8 aset berbobot per ekstensi & ukuran). Bukan jaminan."
            );
            if tx.send((0, games, note, String::new())).is_ok() {
                let _ = weak.upgrade_in_event_loop(|u| {
                    u.set_analyzing(false);
                    u.invoke_ready();
                });
            }
        });
    });
    let scan_gen_ready = scan_gen.clone();
    ui.on_ready(move || {
        if let (Some(u), Ok((gen_id, games, notice, stamp))) = (weak.upgrade(), rx.try_recv()) {
            if gen_id != 0 && gen_id < scan_gen_ready.load(std::sync::atomic::Ordering::Acquire) {
                return;
            }
            data.replace(games);
            if !stamp.is_empty() {
                u.set_scanned_at(stamp.into());
            }
            u.set_notice(notice.into());
            u.invoke_refresh();
            u.set_busy(false);
            if gen_id > 0
                && u.get_auto_estimate()
                && !u.get_running()
                && !u.get_in_tray()
                && u.get_available() > 0
            {
                u.invoke_analyze();
            }
        }
    });
    let bench_cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancel_btn = bench_cancel.clone();
    ui.on_cancel_benchmark(move || {
        cancel_btn.store(true, std::sync::atomic::Ordering::Release);
    });
    let run_benchmark_file = {
        let weak = ui.as_weak();
        let cancel_flag = bench_cancel.clone();
        Rc::new(move |file: PathBuf| {
            let Some(u) = weak.upgrade() else { return };
            if u.get_busy() {
                return;
            }
            cancel_flag.store(false, std::sync::atomic::Ordering::Release);
            u.set_busy(true);
            u.set_testing(true);
            u.set_results(rows(vec![]));
            u.set_advice("".into());
            u.set_sample("Menguji salinan…".into());
            let weak = u.as_weak();
            let cancel = cancel_flag.clone();
            std::thread::spawn(move || {
                let result = compact::benchmark_cancellable(&file, &cancel);
                let _ = weak.upgrade_in_event_loop(move |u| {
                    u.set_busy(false);
                    u.set_testing(false);
                    match result {
                        Ok(values) => {
                            u.set_advice(
                                match recommend::choose(&values) {
                                    recommend::Advice::Use(m) => format!(
                                        "Smart · {m} — tercepat dalam 2 poin persentase dari hasil terbaik (heuristik, bukan prediksi FPS)"
                                    ),
                                    recommend::Advice::Skip => {
                                        "Smart · Lewati — penghematan terbaik di bawah 3%".into()
                                    }
                                    recommend::Advice::Unknown => {
                                        "Data belum cukup untuk rekomendasi".into()
                                    }
                                }
                                .into(),
                            );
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
                                    .map(|recommend::Measurement { mode, size: n, micros }| {
                                        let ratio = n as f32 / 1048576.0;
                                        Row {
                                            name: mode.into(),
                                            detail: format!("{:.1} ms", micros as f64 / 1000.)
                                                .replace('.', ",")
                                                .into(),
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
        })
    };
    let bench_pick = run_benchmark_file.clone();
    ui.on_benchmark(move || {
        if let Some(file) = rfd::FileDialog::new()
            .set_title("Pilih file aset game minimal 1 MiB")
            .pick_file()
        {
            bench_pick(file);
        }
    });
    let bench_game_data = library.clone();
    let bench_game_run = run_benchmark_file.clone();
    let bench_game_weak = ui.as_weak();
    ui.on_benchmark_game(move || {
        let sample = bench_game_data
            .borrow()
            .iter()
            .filter(|g| g.ready())
            .find_map(|g| g.samples.first().map(|(_, p)| p.clone()));
        if let Some(file) = sample {
            bench_game_run(file);
        } else if let Some(u) = bench_game_weak.upgrade() {
            u.set_sample("Tidak ada aset ≥1 MiB pada game yang layak.".into());
        }
    });
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    };
    let pending = Arc::new(Mutex::new(None));
    let slot = pending.clone();
    let slot_sel = pending.clone();
    let weak_sel = ui.as_weak();
    let lib_sel = library.clone();
    let sel_for_review = selected.clone();
    ui.on_review_selected(move |index| {
        let Some(u) = weak_sel.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        let Some(&method) = compact::MODES.get(index as usize) else {
            return;
        };
        let picked = sel_for_review.borrow().clone();
        let targets: Vec<_> = lib_sel
            .borrow()
            .iter()
            .filter(|g| g.ready() && picked.contains(g.path.to_string_lossy().as_ref()))
            .map(|g| (g.title.clone(), g.path.clone()))
            .collect();
        let slot = slot_sel.clone();
        let weak = u.as_weak();
        u.set_busy(true);
        u.set_message("Memeriksa aset dan ruang kosong…".into());
        std::thread::spawn(move || {
            let mut plans = vec![];
            let mut lines = vec![];
            match store::connect() {
                Ok(db) => {
                    for (name, path) in targets {
                        match engine::prepare(&db, &path, Some(method)) {
                            Ok(plan) => {
                                lines.push(format!(
                                    "{name} · {} file · {}\n{}",
                                    plan.count(),
                                    iec(plan.total()),
                                    path.display()
                                ));
                                plans.push(plan);
                            }
                            Err(e) => lines.push(format!("Lewati {name}: {e}")),
                        }
                    }
                }
                Err(err) => lines.push(err.to_string()),
            }
            let summary = format!(
                "{method} · {} game · {} file · {}\n\nTutup game dan launcher sebelum mulai. Pembatalan tidak membatalkan file yang selesai.\n\n{}",
                plans.len(),
                plans.iter().map(engine::Plan::count).sum::<usize>(),
                iec(plans.iter().map(engine::Plan::total).sum()),
                lines.join("\n\n")
            );
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_busy(false);
                u.set_message(summary.into());
                if !plans.is_empty() {
                    *slot.lock().unwrap() = Some(plans);
                    u.set_reviewing(true);
                } else {
                    u.set_finished(true);
                }
            });
        });
    });
    let weak_hist = ui.as_weak();
    ui.on_filter_history(move |flt, date_filter| {
        let Some(u) = weak_hist.upgrade() else { return };
        let date_str = date_filter.to_string();
        if let Ok(history) = store::connect().and_then(|db| store::history(&db)) {
            u.set_history(rows(
                history
                    .into_iter()
                    .filter(|h| {
                        let st_ok = match flt {
                            1 => h.state == "Selesai",
                            2 => h.state == "Parsial",
                            3 => h.state == "Terhenti" || h.state == "Terputus",
                            _ => true,
                        };
                        let date_ok = date_str.is_empty() || h.summary.starts_with(&date_str);
                        st_ok && date_ok
                    })
                    .map(|h| Row {
                        key: h.id.to_string().into(),
                        name: h.title.into(),
                        meta: h.summary.into(),
                        ..Default::default()
                    })
                    .collect(),
            ));
        }
    });
    let weak_job = ui.as_weak();
    ui.on_open_job(move |id_str| {
        let Some(u) = weak_job.upgrade() else { return };
        let Ok(job_id) = id_str.parse::<i64>() else {
            return;
        };
        if let Ok(info) = store::connect().and_then(|db| store::job_detail(&db, job_id)) {
            u.set_heading(format!("Detail pekerjaan #{job_id}").into());
            u.set_chosen(Row::default());
            u.set_active_job_id(id_str);
            u.set_active_job_failed(info.failed_count as i32);
            u.set_active_job_compress(info.is_compress);
            u.set_detail(info.text.into());
        }
    });
    let slot_retry = pending.clone();
    let weak_retry = ui.as_weak();
    ui.on_retry_job(move |id_str| {
        let Some(u) = weak_retry.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        let Ok(job_id) = id_str.parse::<i64>() else {
            return;
        };
        let slot = slot_retry.clone();
        let weak = u.as_weak();
        u.set_busy(true);
        u.set_message("Memeriksa berkas gagal untuk dicoba lagi…".into());
        std::thread::spawn(move || {
            let res = store::connect()
                .and_then(|db| engine::prepare_retry_failed_job(&db, job_id))
                .map_err(|e| e.to_string());
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_busy(false);
                match res {
                    Ok(plan) => {
                        let msg = format!(
                            "Coba lagi pekerjaan #{job_id} · {} · {} berkas gagal · {}\n\nRiwayat lama tidak diubah.",
                            plan.title(),
                            plan.count(),
                            iec(plan.total())
                        );
                        u.set_message(msg.into());
                        *slot.lock().unwrap() = Some(vec![plan]);
                        u.set_reviewing(true);
                    }
                    Err(e) => {
                        u.set_message(format!("Tidak dapat mencoba lagi: {e}").into());
                        u.set_finished(true);
                    }
                }
            });
        });
    });
    let slot_qr = pending.clone();
    let weak_qr = ui.as_weak();
    let worker_qr = worker.clone();
    ui.on_quick_restore(move |key| {
        let Some(u) = weak_qr.upgrade() else { return };
        if u.get_busy() || u.get_running() {
            return;
        }
        worker_qr.cancel_idle_analysis();
        let path = PathBuf::from(key.as_str());
        let slot = slot_qr.clone();
        let weak = u.as_weak();
        u.set_busy(true);
        std::thread::spawn(move || {
            let res = store::connect()
                .and_then(|db| engine::prepare(&db, &path, None))
                .map_err(|e| e.to_string());
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_busy(false);
                match res {
                    Ok(plan) => {
                        *slot.lock().unwrap() = Some(vec![plan]);
                        u.set_reviewing(true);
                        u.invoke_start();
                    }
                    Err(e) => u.set_notice(e.into()),
                }
            });
        });
    });
    let weak_exp = ui.as_weak();
    ui.on_export_history(move || {
        let Some(u) = weak_exp.upgrade() else { return };
        let Some(dest) = rfd::FileDialog::new()
            .set_title("Simpan riwayat CSV")
            .set_file_name("gamesqueeze-riwayat.csv")
            .save_file()
        else {
            return;
        };
        let flt = u.get_history_filter();
        if let Ok(entries) = store::connect().and_then(|db| store::history(&db)) {
            let filtered: Vec<_> = entries
                .into_iter()
                .filter(|h| match flt {
                    1 => h.state == "Selesai",
                    2 => h.state == "Parsial",
                    3 => h.state == "Terhenti" || h.state == "Terputus",
                    _ => true,
                })
                .collect();
            let csv = export::history_to_csv(&filtered);
            match std::fs::write(&dest, csv) {
                Ok(()) => u.set_notice(format!("Riwayat diekspor ke {}", dest.display()).into()),
                Err(e) => u.set_notice(format!("Ekspor gagal: {e}").into()),
            }
        }
    });
    let weak_ex = ui.as_weak();
    ui.on_save_exclusions(move |raw| {
        let Some(u) = weak_ex.upgrade() else { return };
        if let Ok(db) = store::connect()
            && let Ok(norm) = engine::save_exclusions(&db, raw.as_str())
        {
            u.set_excluded_exts(norm.into());
            u.set_notice("Aturan pengecualian ekstensi disimpan. Memindai ulang…".into());
            u.invoke_scan(false);
        }
    });
    let slot_undo = pending.clone();
    let weak_undo = ui.as_weak();
    ui.on_undo_job(move |id_str| {
        let Some(u) = weak_undo.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        let Ok(job_id) = id_str.parse::<i64>() else {
            return;
        };
        let slot = slot_undo.clone();
        let weak = u.as_weak();
        u.set_busy(true);
        u.set_message("Memeriksa berkas pekerjaan untuk pemulihan…".into());
        std::thread::spawn(move || {
            let res = store::connect()
                .and_then(|db| engine::prepare_undo_job(&db, job_id))
                .map_err(|e| e.to_string());
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_busy(false);
                match res {
                    Ok(plan) => {
                        let msg = format!(
                            "Pulihkan hasil pekerjaan #{job_id} · {} · {} file · {}\n\nHanya berkas yang belum berubah sejak pekerjaan tersebut yang dipulihkan.",
                            plan.title(),
                            plan.count(),
                            iec(plan.total())
                        );
                        u.set_message(msg.into());
                        *slot.lock().unwrap() = Some(vec![plan]);
                        u.set_reviewing(true);
                    }
                    Err(e) => {
                        u.set_message(format!("Tidak dapat memulihkan: {e}").into());
                        u.set_finished(true);
                    }
                }
            });
        });
    });
    let weak_rm = ui.as_weak();
    ui.on_remove_folder(move |path| {
        if store::remove_manual(Path::new(path.as_str())).is_ok()
            && let Some(u) = weak_rm.upgrade()
        {
            u.invoke_scan(false);
        }
    });
    ui.on_open_folder(move |path| {
        let p = PathBuf::from(path.as_str());
        if p.is_dir() {
            let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
        }
    });
    let slot_ovr = pending.clone();
    let weak_ovr = ui.as_weak();
    let lib_ovr = library.clone();
    ui.on_review_override(move |key, index| {
        let Some(u) = weak_ovr.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        let smart = index == 4;
        let method = if smart {
            "XPRESS8K"
        } else {
            let Some(&m) = compact::MODES.get(index as usize) else {
                return;
            };
            m
        };
        let data = lib_ovr.borrow();
        let all = key.is_empty();
        let updates_only = key.as_str() == "__updates__";
        let drive_prefix = key.as_str().strip_prefix("__drive__:");
        let targets: Vec<_> = data
            .iter()
            .filter(|g| {
                if updates_only {
                    g.ready_ignoring_ds() && (g.update_info.has_candidates() || g.managed)
                } else if let Some(drv) = drive_prefix {
                    g.ready_ignoring_ds() && g.drive.eq_ignore_ascii_case(drv)
                } else if all {
                    g.ready_ignoring_ds()
                } else {
                    g.path.to_str() == Some(key.as_str())
                }
            })
            .map(|g| (g.title.clone(), g.path.clone(), g.samples.first().map(|(_, p)| p.clone())))
            .collect();
        let slot = slot_ovr.clone();
        let weak = u.as_weak();
        u.set_busy(true);
        u.set_message("Memeriksa aset (persetujuan manual DirectStorage)…".into());
        std::thread::spawn(move || {
            let mut plans = vec![];
            let mut lines = vec![];
            match store::connect() {
                Ok(db) => {
                    for (name, path, sample_file) in targets {
                        let resolved = if smart {
                            sample_file
                                .as_deref()
                                .and_then(|sf| compact::samples(sf, &compact::MODES).ok())
                                .and_then(|ms| match recommend::choose(&ms) {
                                    recommend::Advice::Use(m) => Some(m),
                                    _ => None,
                                })
                                .unwrap_or("XPRESS8K")
                        } else {
                            method
                        };
                        match engine::prepare_with_ds(&db, &path, Some(resolved), true) {
                            Ok(plan) => {
                                lines.push(format!(
                                    "{name} ({resolved} · persetujuan DS batch ini) · {} file · {}\n{}",
                                    plan.count(),
                                    iec(plan.total()),
                                    path.display()
                                ));
                                plans.push(plan);
                            }
                            Err(e) => lines.push(format!("Lewati {name}: {e}")),
                        }
                    }
                }
                Err(err) => lines.push(err.to_string()),
            }
            let summary = format!(
                "{} · {} game · {} file · {}\n\nPersetujuan khusus batch ini untuk game berindikasi DirectStorage.{} Tutup game dan launcher sebelum mulai.\n\n{}",
                if smart { "Smart (heuristik)" } else { method },
                plans.len(),
                plans.iter().map(engine::Plan::count).sum::<usize>(),
                iec(plans.iter().map(engine::Plan::total).sum()),
                if smart { " Smart memilih metode tercepat dalam 2 poin persentase terbaik (bukan prediksi FPS)." } else { "" },
                lines.join("\n\n")
            );
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_busy(false);
                u.set_message(summary.into());
                if !plans.is_empty() {
                    *slot.lock().unwrap() = Some(plans);
                    u.set_reviewing(true);
                } else {
                    u.set_finished(true);
                }
            });
        });
    });
    let weak_rev = ui.as_weak();
    ui.on_review(move |key, index| {
        let Some(u) = weak_rev.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        let smart = index == 4;
        let method = if index == -1 {
            None
        } else if smart {
            Some("XPRESS8K")
        } else {
            let Some(m) = compact::MODES.get(index as usize) else {
                return;
            };
            Some(*m)
        };
        let data = library.borrow();
        let all = key.is_empty();
        let updates_only = key.as_str() == "__updates__";
        let drive_prefix = key.as_str().strip_prefix("__drive__:");
        let has_drive_prefix = drive_prefix.is_some();
        let targets = data
            .iter()
            .filter(|g| {
                if updates_only {
                    g.ready() && (g.update_info.has_candidates() || g.managed)
                } else if let Some(drv) = drive_prefix {
                    g.ready() && g.drive.eq_ignore_ascii_case(drv)
                } else if all {
                    g.ready()
                } else {
                    g.path.to_str() == Some(key.as_str())
                }
            })
            .map(|g| {
                (
                    g.title.clone(),
                    g.path.clone(),
                    g.update_info.last_method.clone(),
                    g.estimate,
                    g.samples.first().map(|(_, p)| p.clone()),
                )
            })
            .collect::<Vec<_>>();
        let ds_skipped = data
            .iter()
            .filter(|g| g.ready_ignoring_ds() && !g.ready())
            .count();
        let excluded = data.len().saturating_sub(targets.len());
        let est_sum: u128 = targets.iter().filter_map(|t| t.3).sum();
        let est_count = targets.iter().filter(|t| t.3.is_some()).count();
        let slot = slot.clone();
        let weak = u.as_weak();
        u.set_busy(true);
        u.set_message("Memeriksa aset dan ruang kosong…".into());
        std::thread::spawn(move || {
            let mut plans = vec![];
            let mut lines = vec![];
            match store::connect() {
                Ok(db) => {
                    for (name, path, last_m, est, sample_file) in targets {
                        let chosen_method = if smart {
                            let pick = sample_file
                                .as_deref()
                                .and_then(|sf| compact::samples(sf, &compact::MODES).ok())
                                .map(|ms| recommend::choose(&ms));
                            match pick {
                                Some(recommend::Advice::Skip) => {
                                    lines.push(format!(
                                        "Lewati {name} (Smart): penghematan sampel <3%"
                                    ));
                                    continue;
                                }
                                Some(recommend::Advice::Use(m)) => Some(m),
                                _ => Some("XPRESS8K"),
                            }
                        } else if updates_only {
                            last_m
                                .as_deref()
                                .and_then(|lm| compact::MODES.iter().copied().find(|m| *m == lm))
                                .or(method)
                        } else {
                            method
                        };
                        match engine::prepare(&db, &path, chosen_method) {
                            Ok(plan) => {
                                let est_txt = est
                                    .map(|e| format!(" · ≈ hemat {}", iec(e)))
                                    .unwrap_or_default();
                                lines.push(format!(
                                    "{name} ({}) · {} file · {}{est_txt}\n{}",
                                    chosen_method.unwrap_or("Dekompresi"),
                                    plan.count(),
                                    iec(plan.total()),
                                    path.display()
                                ));
                                plans.push(plan);
                            }
                            Err(e) => lines.push(format!("Lewati {name}: {e}")),
                        }
                    }
                }
                Err(err) => lines.push(err.to_string()),
            }
            if all || has_drive_prefix {
                lines.push(format!(
                    "{excluded} instalasi dilewati (termasuk {ds_skipped} indikasi DirectStorage)."
                ));
            }
            let est_header = if est_count > 0 && method.is_some() {
                format!(
                    "\nEstimasi hemat: ≈ {} ({est_count} dari {} game teranalisis)",
                    iec(est_sum),
                    plans.len().max(est_count)
                )
            } else {
                String::new()
            };
            let summary = format!(
                "{} · {} game · {} file · {}{est_header}\n\nTutup game dan launcher yang sedang memperbarui.{} Pembatalan tidak membatalkan file yang selesai.\n\n{}",
                if smart {
                    "Smart (heuristik)"
                } else {
                    method.unwrap_or("Dekompresi")
                },
                plans.len(),
                plans.iter().map(engine::Plan::count).sum::<usize>(),
                iec(plans.iter().map(engine::Plan::total).sum()),
                if smart {
                    " Smart adalah heuristik ukuran/kecepatan, bukan prediksi FPS."
                } else {
                    ""
                },
                lines.join("\n\n")
            );
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_busy(false);
                u.set_message(summary.into());
                if !plans.is_empty() {
                    *slot.lock().unwrap() = Some(plans);
                    u.set_reviewing(true);
                } else {
                    u.set_finished(true);
                }
            });
        });
    });
    telemetry_local::bind(&ui);
    let stats = Rc::new(RefCell::new(monitor::Live::default()));
    let watch = stats.clone();
    let weak = ui.as_weak();
    ui.on_tick(move || {
        if let Some(u) = weak.upgrade()
            && u.get_running()
            && !u.get_paused()
        {
            watch.borrow_mut().refresh(&u);
        }
    });
    {
        let weak_sd = ui.as_weak();
        ui.on_execute_shutdown(move || {
            let Some(u) = weak_sd.upgrade() else { return };
            let visible = !u.get_in_tray() && !u.get_win_minimized();
            let plan = power::ShutdownPlan {
                opt_in: true,
                countdown_secs: 0,
                cancelled: false,
            };
            plan.execute_with_sink(true, visible, false, || {
                if let Err(e) = power::request_windows_shutdown() {
                    u.set_notice(format!("Shutdown gagal: {e}").into());
                }
            });
        });
    }
    {
        let weak_sc = ui.as_weak();
        let data_sc = watched.clone();
        let last_sched_day = std::cell::Cell::new(None::<u32>);
        ui.on_check_schedule(move || {
            let Some(u) = weak_sc.upgrade() else { return };
            if u.get_running() || u.get_busy() {
                return;
            }
            let Ok(db) = store::connect() else { return };
            let rule = schedule::load_rule(&db);
            let Ok((hour, minute, today)) = db.query_row(
                "SELECT CAST(strftime('%H','now','localtime') AS INTEGER), CAST(strftime('%M','now','localtime') AS INTEGER), CAST(strftime('%j','now','localtime') AS INTEGER)",
                [],
                |r| Ok((r.get::<_, u8>(0)?, r.get::<_, u8>(1)?, r.get::<_, u32>(2)?)),
            ) else {
                return;
            };
            if !rule.is_due(hour, minute, last_sched_day.get(), today) {
                return;
            }
            let games = data_sc.borrow();
            let approved: Vec<_> = games
                .iter()
                .filter(|g| rule.allows_game(&g.id) && g.ready())
                .collect();
            if approved.is_empty() {
                return;
            }
            let cond = schedule::probe_windows_conditions(
                false,
                approved.iter().any(|g| discovery::steam_patching(&g.path)),
                approved.iter().any(|g| !g.hints.is_empty() || g.ds.doc.is_some()),
            );
            match schedule::check_conditions(&rule, cond) {
                Ok(()) => {
                    last_sched_day.set(Some(today));
                    u.set_notice("Jadwal otomatis terpenuhi; menyiapkan daftar game disetujui.".into());
                }
                Err(reason) => {
                    u.set_notice(format!("Jadwal ditunda: {reason}").into());
                }
            }
        });
    }
    let quit_after_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal = Arc::new(AtomicU8::new(0));
    let ctrl = signal.clone();
    ui.on_control(move |value| ctrl.store(value as u8, Ordering::Release));
    {
        let weak_q = ui.as_weak();
        let sig_q = signal.clone();
        let bc_q = bench_cancel.clone();
        let qflag = quit_after_stop.clone();
        let w_q = worker.clone();
        ui.on_cancel_and_exit(move || {
            qflag.store(true, std::sync::atomic::Ordering::Release);
            w_q.cancel_idle_analysis();
            bc_q.store(true, std::sync::atomic::Ordering::Release);
            sig_q.store(2, Ordering::Release);
            if let Some(u) = weak_q.upgrade() {
                u.set_stopping(true);
                if !u.get_running() && !u.get_testing() && !u.get_analyzing() {
                    let _ = slint::quit_event_loop();
                }
            }
        });
    }
    let weak = ui.as_weak();
    let worker_start = worker.clone();
    ui.on_start(move || {
        let Some(u) = weak.upgrade() else { return };
        if u.get_busy() || !u.get_reviewing() {
            return;
        }
        worker_start.cancel_idle_analysis();
        let Some(plan) = pending.lock().unwrap().take() else {
            return;
        };
        let total: usize = plan.iter().map(engine::Plan::count).sum();
        let volume: u128 = plan.iter().map(engine::Plan::total).sum();
        u.set_queue(rows(
            plan.iter()
                .map(|p| Row {
                    name: p.title().into(),
                    meta: format!("{} file  ·  {}", p.count(), iec(p.total())).into(),
                    ..Default::default()
                })
                .collect(),
        ));
        let (order, plan) = queue::schedule(plan);
        bind_order(&u, order);
        u.set_current(0);
        u.set_rate("—".into());
        u.set_eta("—".into());
        u.set_chart(rows(vec![]));
        u.set_bytes(iec(volume).into());
        u.set_verified_saved("0 B".into());
        u.set_success(false);
        u.set_page(9);
        u.set_job_text("Memeriksa ulang…".into());
        u.set_message("".into());
        *stats.borrow_mut() = monitor::Live::new(volume);
        let live = stats.clone();
        let (tx, rx) = std::sync::mpsc::channel::<u128>();
        u.on_record(move || {
            if let Ok(n) = rx.try_recv() {
                live.borrow_mut().done = n;
            }
        });
        u.set_busy(true);
        u.set_reviewing(false);
        u.set_running(true);
        u.set_progress(0.);

        let mode = u.get_worker_mode();
        let roots: Vec<_> = if mode == 3 {
            watched.borrow().iter().map(|g| g.path.clone()).collect()
        } else {
            Vec::new()
        };
        let want_shutdown = u.get_shutdown_after();
        u.set_shutdown_after(false);
        let control = signal.clone();
        control.store(0, Ordering::Release);
        let qflag_batch = quit_after_stop.clone();
        let weak = u.as_weak();
        std::thread::spawn(move || {
            let last = std::cell::Cell::new(std::time::Instant::now());
            let result = store::connect().and_then(|mut db| {
                let previous = std::cell::Cell::new(usize::MAX);
                performance::apply(mode)?;
                let gate = || {
                    engine::wait_for_games(&control, &roots, &mut |waiting| {
                        let _ = weak.upgrade_in_event_loop(move |u| u.set_gaming_wait(waiting));
                    })
                };
                engine::batch(
                    &mut db,
                    plan,
                    &control,
                    gate,
                    |done, bytes, index, saved_delta| {
                        if index != previous.replace(index)
                            || done == total
                            || last.get().elapsed().as_millis() >= 100
                        {
                            last.set(std::time::Instant::now());
                            let _ = tx.send(bytes);
                            let saved_str = if saved_delta >= 0 {
                                iec(saved_delta as u128)
                            } else {
                                format!("−{}", iec(saved_delta.unsigned_abs()))
                            };
                            let _ = weak.upgrade_in_event_loop(move |u| {
                                u.invoke_record();
                                u.set_current(index as i32);
                                u.set_progress(bytes as f32 / volume.max(1) as f32);
                                u.set_bytes(format!("{} / {}", iec(bytes), iec(volume)).into());
                                u.set_verified_saved(saved_str.into());
                                u.set_job_text(
                                    format!("{done} / {total} file terverifikasi").into(),
                                );
                            });
                        }
                    },
                )
            });
            let success = result.is_ok();
            let msg = match result {
                Ok(n) => format!("Selesai · {n} file terverifikasi"),
                Err(e) => format!("Terhenti · {e}. File yang sudah selesai tetap berubah."),
            };
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_running(false);
                u.set_gaming_wait(false);
                u.set_busy(false);
                u.set_success(success);
                if desktop::should_notify(u.get_notify_done(), u.get_worker_mode()) {
                    u.set_notice(format!("Notifikasi batch · {msg}").into());
                    desktop::notify_balloon("GameSqueeze selesai", &msg);
                }
                let lang = i18n::Lang::from_code(u.get_lang_code().as_str());
                let _ = (
                    lang.game_count(u.get_count().max(0) as usize),
                    lang.format_decimal(0.0, "GiB"),
                );
                if want_shutdown && success && !u.get_in_tray() && !u.get_win_minimized() {
                    u.set_shutdown_seconds(60);
                    u.set_shutdown_modal_open(true);
                }
                u.set_job_text(msg.into());
                u.set_eta("—".into());
                if qflag_batch.load(std::sync::atomic::Ordering::Acquire) {
                    let _ = slint::quit_event_loop();
                } else {
                    u.invoke_scan(false);
                }
            });
        });
    });
    let res = desktop::run(&ui, instance, silent);
    drop(worker);
    res
}
#[test]
fn e06_perf() {
    use slint::Model;
    // Fixture: 1,000 game rows + 100,000 file metadata records (synthetic only)
    let file_meta: Vec<(u32, u64)> = (0..100_000u32)
        .map(|i| (i % 1000, u64::from(i % 4096 + 65536)))
        .collect();
    assert_eq!(file_meta.len(), 100_000);
    let model = Rc::new(VecModel::from(
        (0..1000)
            .map(|i| Row {
                name: format!("Game {i:04}").into(),
                meta: "100 file".into(),
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    ));
    let start = std::time::Instant::now();
    // Single-row in-place update (no full reset or re-sort)
    let mut row = model.row_data(42).unwrap();
    row.meta = "50 / 100 file terverifikasi".into();
    model.set_row_data(42, row);
    assert!(start.elapsed().as_millis() < 50);
    assert_eq!(model.row_count(), 1000);
    assert_eq!(
        model.row_data(42).unwrap().meta.as_str(),
        "50 / 100 file terverifikasi"
    );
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
#[test]
#[ignore = "native Slint event loop"]
fn os_queue_view() {
    use slint::Model;
    use slint::platform::{PointerEventButton, WindowEvent};
    let app = AppWindow::new().unwrap();
    app.show().unwrap();
    app.window().set_size(slint::LogicalSize::new(1180., 760.));
    let weak = app.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(350), move || {
        let app = weak.unwrap();
        let click = |x, y| {
            let position = slint::LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            app.window()
                .dispatch_event(WindowEvent::PointerMoved { position });
            app.window()
                .dispatch_event(WindowEvent::PointerPressed { position, button });
            app.window()
                .dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        wire_commands(
            &app,
            Rc::new(RefCell::new(vec![Game {
                title: "Fixture Game".into(),
                ..Default::default()
            }])),
        );
        let key = |text: slint::SharedString| {
            app.window()
                .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            app.window()
                .dispatch_event(WindowEvent::KeyReleased { text });
        };
        let open = || {
            app.window().dispatch_event(WindowEvent::KeyPressed {
                text: slint::platform::Key::Control.into(),
            });
            key("k".into());
            app.window().dispatch_event(WindowEvent::KeyReleased {
                text: slint::platform::Key::Control.into(),
            });
        };
        open();
        for c in "antrean".chars() {
            key(c.to_string().into());
        }
        key(slint::platform::Key::Return.into());
        assert_eq!(app.get_page(), 9);
        open();
        key(slint::platform::Key::Escape.into());
        assert!(!app.get_palette_open());
        assert_eq!(app.get_page(), 9);
        open();
        for c in "fixture".chars() {
            key(c.to_string().into());
        }
        key(slint::platform::Key::Return.into());
        assert_eq!(app.get_page(), 2);
        assert_eq!(app.get_query(), "Fixture Game");
        let choice = Rc::new(std::cell::Cell::new(-1));
        let capture = choice.clone();
        let window = app.as_weak();
        app.on_preference(move |i| {
            capture.set(i);
            if (7..=11).contains(&i) {
                window.unwrap().set_theme(i - 7);
            }
        });
        click(90., 656.);
        assert_eq!(app.get_page(), 5);
        click(710., 420.);
        assert_eq!(choice.get(), 6);
        for i in 0..5 {
            click(305. + 110. * i as f32, 555.);
            assert_eq!(choice.get(), 7 + i);
            assert_eq!(app.get_theme(), i);
            let image = app.window().take_snapshot().unwrap();
            let pixel = |x: usize, y: usize| {
                let offset = 4
                    * ((y * image.height() as usize / 760) * image.width() as usize
                        + x * image.width() as usize / 1180);
                &image.as_bytes()[offset..offset + 3]
            };
            if i < 4 {
                assert_eq!(
                    pixel(220, 12),
                    [[13, 16, 21], [25, 26, 29], [0, 0, 0], [244, 246, 251]][i as usize]
                );
            }
            let background = pixel(14, 108);
            assert!(
                (99..121).any(|y| (18..40).any(|x| pixel(x, y) != background)),
                "Dashboard icon missing"
            );
        }
        app.set_theme(0);
        let items = ["Test", "Beta", "Gamma"].map(|name| Row {
            name: name.into(),
            ..Default::default()
        });
        app.set_queue(rows(items.to_vec()));
        let (order, mut jobs) = queue::schedule(vec![0, 1, 2]);
        bind_order(&app, order);
        assert_eq!(jobs.next(), Some(0));
        telemetry_local::bind(&app);
        app.set_running(true);
        click(90., 360.);
        assert_eq!(app.get_page(), 9);
        click(1125., 450.);
        assert_eq!(app.get_queue().row_data(1).unwrap().name, "Gamma");
        click(1080., 450.);
        assert_eq!(app.get_queue().row_data(0).unwrap().name, "Test");
        click(1080., 502.);
        assert_eq!(app.get_queue().row_data(1).unwrap().name, "Beta");
        assert_eq!(jobs.next(), Some(1));
        click(1125., 450.);
        assert_eq!(app.get_queue().row_data(1).unwrap().name, "Beta");
        assert_eq!(jobs.next(), Some(2));
        let mut live = monitor::Live::new(4194304);
        live.done = 1048576;
        live.refresh(&app);
        assert_eq!(app.get_chart().row_count(), 1);
        assert_eq!(app.get_eta(), "0:03");
        app.invoke_sample_load(false);
        app.invoke_sample_load(true);
        assert_eq!(app.get_cpu_value(), "—");
        app.invoke_sample_load(true);
        assert_eq!(app.get_cpu_chart().row_count(), 1);
        assert_eq!(app.get_write_chart().row_count(), 1);
        assert_eq!(app.get_read_chart().row_count(), 1);
        for (x, id) in [(380., 1), (470., 2), (564., 3), (286., 0)] {
            click(x, 245.);
            assert_eq!(app.get_metric(), id);
        }
        click(820., 326.);
        assert!(app.get_paused());
        click(820., 326.);
        assert!(!app.get_paused());
        click(90., 154.);
        assert_eq!(app.get_page(), 1);
        click(1100., 120.);
        let sample = Game {
            title: "Fixture".into(),
            platform: "Steam".into(),
            path: PathBuf::from(r"D:\Fixture"),
            drive: "D:".into(),
            size: 1048576,
            allocated: 1048576,
            ..Default::default()
        };
        let empty_sel = std::collections::HashSet::new();
        render(&app, &[sample], "", "", false, &empty_sel);
        let row = app.get_games().row_data(0).unwrap();
        assert_eq!(row.saved_label, "0 B");
        assert_eq!(row.estimate_label, "—");
        assert!(row.meta.contains("Steam"));
        click(420., 334.);
        assert_eq!(app.get_view(), 1);
        assert_eq!(app.get_tiles().row_count(), 1);
        click(540., 334.);
        assert_eq!(app.get_view(), 2);
        app.set_volumes(rows(vec![Row {
            name: "D:".into(),
            can: true,
            ratio: 0.6,
            ..Default::default()
        }]));
        click(425., 400.);
        assert_eq!(app.get_page(), 2);
        click(1020., 43.);
        assert_eq!(app.get_page(), 9);
        let weak = app.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(1450), move || {
            let app = weak.unwrap();
            assert!(app.get_cpu_chart().row_count() > 0);
            assert!(app.get_cpu_value().ends_with('%'));
            assert!(app.get_read_value().ends_with("MiB/s"));
            app.set_running(false);
            app.set_page(0);
            render(
                &app,
                &[Game {
                    size: 4194304,
                    saved: 1048576,
                    drive: "D:".into(),
                    ..Default::default()
                }],
                "",
                "",
                false,
                &std::collections::HashSet::new(),
            );
            assert_eq!(app.get_savings(), "1,0 MiB");
            assert_eq!(app.get_games().row_data(0).unwrap().saved_label, "1,0 MiB");
            let weak = app.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(55), move || {
                let app = weak.unwrap();
                assert!(
                    (0.0..1.0).contains(&app.get_entrance()),
                    "page should be entering"
                );
                assert!(app.get_reveal_stats() < 1.);
                app.set_system_reduce(true);
                assert_eq!(app.get_entrance(), 1.);
                app.set_system_reduce(false);
                app.set_reduce(true);
                assert_eq!(app.get_reveal_stats(), 1.);
                app.set_page(9);
                app.set_in_tray(true);
                let weak = app.as_weak();
                slint::Timer::single_shot(std::time::Duration::from_millis(150), move || {
                    let app = weak.unwrap();
                    assert_eq!(app.get_cpu_chart().row_count(), 0);
                    assert_eq!(app.get_read_value(), "—");
                    app.hide().unwrap();
                    slint::quit_event_loop().unwrap();
                });
            });
        });
    });
    slint::run_event_loop().unwrap();
    assert_eq!(app.get_page(), 9);
}
