#![windows_subsystem = "windows"]
mod applog;
mod catalog;
mod compact;
mod desktop;
mod direct_storage;
mod discovery;
mod engine;
mod estimate;
mod export;
mod game_detect;
mod health;
mod i18n;
mod icons;
mod metrics;
mod monitor;
mod performance;
mod power;
mod queue;
mod recommend;
mod schedule;
mod self_update;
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
fn lock_unpoison<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn wait_unpoison<'a, T>(
    cv: &std::sync::Condvar,
    guard: std::sync::MutexGuard<'a, T>,
) -> std::sync::MutexGuard<'a, T> {
    cv.wait(guard).unwrap_or_else(|e| e.into_inner())
}
fn apply_history_ui(u: &AppWindow, history: Vec<store::HistoryEntry>) {
    let recent_rows: Vec<Row> = history
        .iter()
        .take(4)
        .map(|h| Row {
            key: h.id.to_string().into(),
            name: h.title.as_str().into(),
            meta: h.summary.as_str().into(),
            can: h.state == "Selesai",
            ..Default::default()
        })
        .collect();
    u.set_recent_activities(rows(recent_rows));
    let flt = u.get_history_filter();
    let date_str = u.get_history_date().to_string();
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
fn apply_trends_ui(u: &AppWindow, has_any: bool, days: &[store::TrendDay]) {
    u.set_has_history(has_any);
    u.set_week(trend_bars(&days[days.len().saturating_sub(7)..]));
    u.set_month(trend_bars(days));
}
fn update_row_progress_in_model(
    model: &ModelRc<Row>,
    root_key: &str,
    progress: f32,
    note_opt: Option<&str>,
) {
    use slint::Model;
    for i in 0..model.row_count() {
        if let Some(mut r) = model.row_data(i)
            && r.key.as_str() == root_key
        {
            r.job_state = 2;
            r.job_progress = progress;
            if let Some(n) = note_opt {
                r.meta = n.into();
            }
            model.set_row_data(i, r);
            break;
        }
    }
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
                is_menu: true,
            });
        let games = data.borrow();
        let entries = games
            .iter()
            .filter(|g| g.title.to_lowercase().contains(&query))
            .map(|g| CommandRow {
                title: g.title.as_str().into(),
                subtitle: format!("{} · {}", display_platform(&g.platform), g.drive).into(),
                page: 2,
                is_menu: false,
            });
        u.set_commands(Rc::new(VecModel::from(menus.chain(entries).collect::<Vec<_>>())).into());
    });
}
type IconRgbaPayload = (u32, u32, Vec<u8>);

fn raw_icon_to_slint_and_rgba(
    raw: icons::RawIcon,
) -> Option<(slint::Image, Option<IconRgbaPayload>)> {
    match raw {
        icons::RawIcon::File(p) => {
            let img = slint::Image::load_from_path(&p).ok()?;
            if let Some(rgba) = img.to_rgba8() {
                let norm = icons::normalize_rgba_icon(
                    rgba.as_bytes(),
                    rgba.width(),
                    rgba.height(),
                    icons::NORMALIZED_ICON_SIZE,
                    icons::NORMALIZED_ICON_RADIUS,
                );
                let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                    &norm,
                    icons::NORMALIZED_ICON_SIZE,
                    icons::NORMALIZED_ICON_SIZE,
                );
                Some((
                    slint::Image::from_rgba8(buf),
                    Some((
                        icons::NORMALIZED_ICON_SIZE,
                        icons::NORMALIZED_ICON_SIZE,
                        norm,
                    )),
                ))
            } else {
                Some((img, None))
            }
        }
        icons::RawIcon::Rgba {
            width,
            height,
            data,
        } => {
            let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                &data, width, height,
            );
            Some((slint::Image::from_rgba8(buf), Some((width, height, data))))
        }
    }
}

fn short_gib_badge(bytes: u128) -> String {
    if bytes == 0 {
        return "0G".into();
    }
    const GIB: f64 = 1_073_741_824.0;
    const MIB: f64 = 1_048_576.0;
    let gib = bytes as f64 / GIB;
    if gib >= 0.95 {
        format!("{}G", gib.round() as u64)
    } else {
        format!("{}M", (bytes as f64 / MIB).round().max(1.0) as u64)
    }
}

fn is_non_launcher_platform(platform: &str) -> bool {
    matches!(
        platform.trim().to_ascii_lowercase().as_str(),
        "" | "non-launcher" | "non-steam" | "manual" | "local" | "standalone"
    )
}

fn display_platform(platform: &str) -> &str {
    if platform.eq_ignore_ascii_case("Non-Steam") {
        "Non-Launcher"
    } else {
        platform
    }
}

fn detect_manual_platform(path: &Path) -> String {
    if path.join(".egstore").is_dir()
        || path
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("epic games"))
    {
        return "Epic".into();
    }
    if path.join("MicrosoftGame.config").is_file()
        || path.join("Content").join("MicrosoftGame.config").is_file()
    {
        return "Xbox".into();
    }
    if path.join("uplay_install.state").is_file() {
        return "Ubisoft".into();
    }
    if std::fs::read_dir(path).ok().is_some_and(|rd| {
        rd.flatten().any(|e| {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            n.starts_with("goggame-") && n.ends_with(".info")
        })
    }) {
        return "GOG".into();
    }
    "Non-Launcher".into()
}

fn format_queue_method_badge(method: Option<&str>, en: bool) -> String {
    match method {
        Some("LZX") => "LZX ★".into(),
        Some("XPRESS16K") => "16K".into(),
        Some("XPRESS8K") => "8K".into(),
        Some("XPRESS4K") => "4K".into(),
        Some("SMART") => "Smart".into(),
        Some(m) => m.into(),
        None => if en { "Decompress" } else { "Dekompresi" }.into(),
    }
}

fn sync_live_queue_ui_state(
    u: &AppWindow,
    lq: &queue::LiveQueue,
    icon_cache: &std::collections::HashMap<String, slint::Image>,
) {
    let en = metrics::is_english();
    let snap = lq.snapshot();
    let active_cnt = lq.active_count() as i32;
    let finished_cnt = lq.finished_count() as i32;
    let deferred_cnt = snap
        .iter()
        .filter(|j| j.state == queue::LiveJobState::Deferred)
        .count() as i32;
    let waiting_cnt = snap
        .iter()
        .filter(|j| {
            matches!(
                j.state,
                queue::LiveJobState::Pending | queue::LiveJobState::Deferred
            )
        })
        .count() as i32;
    let active_idx = snap
        .iter()
        .position(|j| {
            matches!(
                j.state,
                queue::LiveJobState::Running | queue::LiveJobState::Preparing
            )
        })
        .or_else(|| {
            snap.iter().position(|j| {
                matches!(
                    j.state,
                    queue::LiveJobState::Pending | queue::LiveJobState::Deferred
                )
            })
        })
        .unwrap_or(0);
    let qrows: Vec<Row> = snap
        .iter()
        .enumerate()
        .map(|(i, j)| {
            let key_str = j.root.to_string_lossy().into_owned();
            let (mono_str, mono_tone) = icons::monogram(&j.title);
            let cached_icon = icon_cache.get(&key_str).cloned();
            let has_icon = cached_icon.is_some();
            let meta = if !j.note.is_empty() {
                j.note.clone()
            } else {
                match j.state {
                    queue::LiveJobState::Preparing => if en {
                        "Preparing files…"
                    } else {
                        "Menyiapkan berkas…"
                    }
                    .into(),
                    queue::LiveJobState::Running => if en {
                        "Compressing & verifying SHA-256…"
                    } else {
                        "Mengompres & verifikasi SHA-256…"
                    }
                    .into(),
                    queue::LiveJobState::Pending => if en {
                        "Waiting in queue"
                    } else {
                        "Menunggu giliran"
                    }
                    .into(),
                    queue::LiveJobState::Deferred => {
                        if en {
                            format!("Deferred · {} busy (gaming)", j.drive)
                        } else {
                            format!("Tunda · {} sibuk (gaming)", j.drive)
                        }
                    }
                    queue::LiveJobState::Done => if en {
                        "Completed · Integrity verified ✓"
                    } else {
                        "Selesai · Integritas terverifikasi ✓"
                    }
                    .into(),
                    queue::LiveJobState::Failed => if en { "Stopped" } else { "Terhenti" }.into(),
                }
            };
            Row {
                key: key_str.as_str().into(),
                name: j.title.as_str().into(),
                meta: meta.into(),
                drive_label: j.drive.as_str().into(),
                platform_label: format_queue_method_badge(j.method, en).into(),
                icon: cached_icon.unwrap_or_default(),
                has_icon,
                monogram: mono_str.into(),
                monogram_tone: mono_tone,
                job_state: match j.state {
                    queue::LiveJobState::Preparing => 1,
                    queue::LiveJobState::Running => 2,
                    queue::LiveJobState::Pending => 3,
                    queue::LiveJobState::Deferred => 4,
                    queue::LiveJobState::Done => 6,
                    queue::LiveJobState::Failed => 7,
                },
                job_progress: j.progress,
                can: lq.can_shift(i, -1),
                can_override: lq.can_shift(i, 1),
                restore: matches!(
                    j.state,
                    queue::LiveJobState::Pending
                        | queue::LiveJobState::Deferred
                        | queue::LiveJobState::Preparing
                        | queue::LiveJobState::Running
                ),
                ..Default::default()
            }
        })
        .collect();
    u.set_live_queue_count(active_cnt);
    u.set_waiting_queue_count(waiting_cnt);
    u.set_finished_queue_count(finished_cnt);
    u.set_deferred_count(deferred_cnt);
    u.set_queue(rows(qrows));
    u.set_current(active_idx as i32);
    if let Some(cur) = snap.get(active_idx) {
        u.set_active_job_name(cur.title.as_str().into());
    } else {
        u.set_active_job_name("".into());
    }
    if u.get_drawer_open() {
        let mut gd = u.get_game_detail();
        if gd.active && !gd.key.is_empty() {
            let (js, jp, jlbl) = live_job_status_for_key(gd.key.as_str(), "", &snap, en);
            if gd.job_state != js
                || (gd.job_progress - jp).abs() > 0.001
                || gd.job_status_label.as_str() != jlbl
            {
                gd.job_state = js;
                gd.job_progress = jp;
                gd.job_status_label = jlbl.into();
                u.set_game_detail(gd);
            }
        }
    }
}

fn live_job_status_for_key(
    key: &str,
    game_id: &str,
    live_jobs: &[queue::LiveJob],
    en: bool,
) -> (i32, f32, String) {
    let matched = live_jobs.iter().find(|j| {
        !matches!(
            j.state,
            queue::LiveJobState::Done | queue::LiveJobState::Failed
        ) && ((!game_id.is_empty() && j.game_id == game_id)
            || j.root.to_string_lossy().as_ref() == key)
    });
    match matched {
        Some(j) => {
            let state = match j.state {
                queue::LiveJobState::Preparing => 1,
                queue::LiveJobState::Running => 2,
                queue::LiveJobState::Pending => 3,
                queue::LiveJobState::Deferred => 4,
                queue::LiveJobState::Done | queue::LiveJobState::Failed => 0,
            };
            let label = if !j.note.is_empty() {
                j.note.clone()
            } else {
                let badge = format_queue_method_badge(j.method, en);
                match j.state {
                    queue::LiveJobState::Preparing => {
                        if en {
                            format!("Preparing files ({badge})…")
                        } else {
                            format!("Menyiapkan berkas ({badge})…")
                        }
                    }
                    queue::LiveJobState::Running => {
                        let pct = (j.progress * 100.0).round() as u32;
                        if en {
                            format!("Compressing ({badge}) · {pct}% · SHA-256 verification active")
                        } else {
                            format!("Mengompres ({badge}) · {pct}% · verifikasi SHA-256 aktif")
                        }
                    }
                    queue::LiveJobState::Pending => {
                        if en {
                            format!("Waiting in queue ({badge})")
                        } else {
                            format!("Menunggu giliran di antrean ({badge})")
                        }
                    }
                    queue::LiveJobState::Deferred => {
                        if en {
                            format!("Deferred · {} busy (gaming)", j.drive)
                        } else {
                            format!("Ditunda · {} sibuk (gaming)", j.drive)
                        }
                    }
                    queue::LiveJobState::Done | queue::LiveJobState::Failed => String::new(),
                }
            };
            (state, j.progress, label)
        }
        None => (0, 0.0, String::new()),
    }
}

fn build_game_detail(
    g: &Game,
    icon_cache: &std::collections::HashMap<String, slint::Image>,
    live_jobs: &[queue::LiveJob],
    en: bool,
) -> GameDetail {
    let key_str = g.path.to_string_lossy().into_owned();
    let clean_path = key_str.trim_start_matches(r"\\?\").to_owned();
    let (mono_str, mono_tone) = icons::monogram(&g.title);
    let cached_icon = icon_cache.get(&key_str).cloned();
    let has_icon = cached_icon.is_some();

    let health_enum = g.health();
    let health_label = health_enum.label_localized(en);
    let health_tone = match health_enum {
        health::Health::Optimized => 1,
        health::Health::Partial | health::Health::NeedsRecompress => 2,
        health::Health::Failed | health::Health::Unavailable => 3,
        health::Health::Available => 0,
    };

    let has_saved = !g.offline && g.saved > 0;
    let saved_label = if g.offline {
        "—".into()
    } else {
        iec(g.saved)
    };
    let saved_pct_label = if !g.offline && g.size > 0 && g.saved > 0 {
        let pct = (g.saved as f64 / g.size as f64 * 100.0).round() as u32;
        format!("{pct}%")
    } else {
        String::new()
    };
    let potential_label = g
        .estimate
        .map(|n| format!("≈ {}", iec(n)))
        .unwrap_or_else(|| "—".into());
    let logical_label = if g.offline { "—".into() } else { iec(g.size) };
    let allocated_label = if g.offline {
        "—".into()
    } else {
        iec(g.allocated)
    };

    let total_elig = g.wof_logical.saturating_add(g.eligible);
    let coverage_ratio = if total_elig > 0 {
        (g.wof_logical as f64 / total_elig as f64).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let coverage_label = health::coverage_label(g.wof_logical, total_elig);

    let candidates_label = if en {
        format!(
            "{} file{}",
            g.candidates,
            if g.candidates == 1 { "" } else { "s" }
        )
    } else {
        format!("{} file", g.candidates)
    };
    let candidates_size_label = iec(g.eligible);
    let dense_note = if g.skipped_incompressible > 0 {
        if en {
            format!("{} dense", g.skipped_incompressible)
        } else {
            format!("{} padat", g.skipped_incompressible)
        }
    } else {
        String::new()
    };
    let wof_label = if en {
        format!("{} file{}", g.wof, if g.wof == 1 { "" } else { "s" })
    } else {
        format!("{} file", g.wof)
    };

    let drive_free_bytes = if !g.offline && !g.drive.is_empty() {
        storage::capacity(&format!("{}\\", g.drive)).map(|(_, f)| u128::from(f))
    } else {
        None
    };
    let drive_free_label = drive_free_bytes.map(iec).unwrap_or_else(|| "—".into());

    let (restore_need_label, restore_low_space) = if g.restore && g.wof_logical > 0 {
        let need = g.wof_logical.saturating_add(512 << 20);
        let low = drive_free_bytes.is_some_and(|free| free < need);
        let txt = if en {
            format!("Restore requires ~{} free space on {}", iec(need), g.drive)
        } else {
            format!("Pemulihan butuh ~{} ruang kosong di {}", iec(need), g.drive)
        };
        (txt, low)
    } else {
        (String::new(), false)
    };

    let ds_level = match g.ds.confidence {
        direct_storage::Confidence::Unknown => 0,
        direct_storage::Confidence::Indicated => 1,
        direct_storage::Confidence::Documented => 2,
    };
    let ds_badge = if ds_level == 0 {
        if en {
            "Not detected"
        } else {
            "Tidak terdeteksi"
        }
    } else {
        g.ds.confidence.badge_localized(en)
    };
    let ds_evidence = if let Some(doc) = &g.ds.doc {
        if en {
            format!(
                "Documented by {} (checked {}).",
                doc.publisher, doc.checked_at
            )
        } else {
            format!(
                "Terdokumentasi oleh {} (diperiksa {}).",
                doc.publisher, doc.checked_at
            )
        }
    } else if !g.hints.is_empty() {
        let joined = g
            .hints
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        if en {
            format!("Detected locally: {joined}")
        } else {
            format!("Terdeteksi lokal: {joined}")
        }
    } else if en {
        "No local dstorage.dll found in this game folder.".into()
    } else {
        "Tidak ditemukan dstorage.dll lokal di folder game ini.".into()
    };
    let ds_url =
        g.ds.doc
            .as_ref()
            .map(|d| d.https_url.clone())
            .unwrap_or_else(|| "https://github.com/microsoft/DirectStorage".into());

    let update_summary = if g.update_info.has_candidates() {
        if en {
            format!(
                "{} new/changed file{} after launcher update",
                g.update_info.changed_files,
                if g.update_info.changed_files == 1 {
                    ""
                } else {
                    "s"
                }
            )
        } else {
            format!(
                "{} file baru/berubah setelah pembaruan launcher",
                g.update_info.changed_files
            )
        }
    } else {
        String::new()
    };
    let update_build = match (&g.update_info.old_build, &g.update_info.new_build) {
        (Some(old), Some(new)) if old != new => format!("Build {old} → {new}"),
        _ => String::new(),
    };

    let issues_text = if g.issues.is_empty() {
        String::new()
    } else {
        let mut lines: Vec<String> = g.issues.iter().map(|s| format!("• {s}")).collect();
        let extra = g.issue_count.saturating_sub(g.issues.len());
        if extra > 0 {
            lines.push(if en {
                format!("… and {extra} more (see Logs page)")
            } else {
                format!("… dan {extra} lainnya (lihat halaman Log)")
            });
        }
        lines.join("\n")
    };

    let recent_jobs: ModelRc<slint::SharedString> = Rc::new(VecModel::from(
        g.recent_jobs
            .iter()
            .map(|s| slint::SharedString::from(s.as_str()))
            .collect::<Vec<_>>(),
    ))
    .into();

    let (job_state, job_progress, job_status_label) =
        live_job_status_for_key(&key_str, &g.id, live_jobs, en);

    GameDetail {
        active: true,
        key: key_str.into(),
        title: g.title.as_str().into(),
        icon: cached_icon.unwrap_or_default(),
        has_icon,
        monogram: mono_str.into(),
        monogram_tone: mono_tone,
        platform: display_platform(&g.platform).into(),
        drive: g.drive.as_str().into(),
        engine: g.engine_hint.as_str().into(),
        clean_path: clean_path.into(),
        health_label: health_label.into(),
        health_tone,
        has_saved,
        saved_label: saved_label.into(),
        saved_pct_label: saved_pct_label.into(),
        potential_label: potential_label.into(),
        logical_label: logical_label.into(),
        allocated_label: allocated_label.into(),
        coverage_ratio,
        coverage_label: coverage_label.into(),
        candidates_label: candidates_label.into(),
        candidates_size_label: candidates_size_label.into(),
        dense_note: dense_note.into(),
        wof_count: g.wof as i32,
        wof_label: wof_label.into(),
        drive_free_label: drive_free_label.into(),
        restore_need_label: restore_need_label.into(),
        restore_low_space,
        ds_level,
        ds_badge: ds_badge.into(),
        ds_evidence: ds_evidence.into(),
        ds_url: ds_url.into(),
        update_summary: update_summary.into(),
        update_build: update_build.into(),
        block_reason: g.block_reason.clone().unwrap_or_default().into(),
        offline: g.offline,
        issue_count: g.issue_count as i32,
        issues_text: issues_text.into(),
        recent_jobs,
        can: g.ready(),
        can_override: g.ready_ignoring_ds() && g.is_direct_storage(),
        restore: g.restore,
        job_state,
        job_progress,
        job_status_label: job_status_label.into(),
    }
}

fn sync_open_game_detail(
    ui: &AppWindow,
    data: &[Game],
    icon_cache: &std::collections::HashMap<String, slint::Image>,
    live_jobs: &[queue::LiveJob],
    en: bool,
) {
    if !ui.get_drawer_open() {
        return;
    }
    let cur = ui.get_game_detail();
    if !cur.active || cur.key.is_empty() {
        return;
    }
    if let Some(g) = data
        .iter()
        .find(|g| g.path.to_string_lossy().as_ref() == cur.key.as_str())
    {
        ui.set_game_detail(build_game_detail(g, icon_cache, live_jobs, en));
    }
}

fn compact_before_after(before: u128, after: u128) -> String {
    let b = iec(before);
    let a = iec(after);
    if let (Some((bv, bu)), Some((av, au))) = (b.rsplit_once(' '), a.rsplit_once(' '))
        && bu == au
    {
        return format!("{bv} → {av} {au}");
    }
    format!("{b} → {a}")
}

fn benchmark_method_id(mode: &str) -> i32 {
    match mode {
        "LZX" => 1,
        "XPRESS16K" => 3,
        "XPRESS8K" => 2,
        _ => 0,
    }
}

fn benchmark_method_display(mode: &str) -> &'static str {
    match mode {
        "LZX" => "LZX ★",
        "XPRESS16K" => "XPRESS16K",
        "XPRESS8K" => "XPRESS8K",
        _ => "XPRESS4K",
    }
}

fn benchmark_method_tagline(mode: &str, en: bool) -> &'static str {
    match (mode, en) {
        ("LZX", true) => "Max savings · modern SSD",
        ("LZX", false) => "Hemat maksimal · SSD modern",
        ("XPRESS16K", true) => "High savings & fast",
        ("XPRESS16K", false) => "Hemat besar & cepat",
        ("XPRESS8K", true) => "Balanced · light CPU",
        ("XPRESS8K", false) => "Seimbang · CPU ringan",
        (_, true) => "Fastest · minimal CPU",
        (_, false) => "Tercepat · CPU minimal",
    }
}

fn build_benchmark_rows(
    values: &[recommend::Measurement],
    sample_bytes: u64,
    proj_total_size: u128,
    proj_eligible: u128,
    advice: &recommend::Advice,
    en: bool,
) -> (Vec<BenchmarkRow>, i32, bool, String) {
    let base_f = sample_bytes.max(1) as f64;
    let min_size = values.iter().map(|m| m.size).min().unwrap_or(u32::MAX);
    let min_micros = values.iter().map(|m| m.micros).min().unwrap_or(u64::MAX);
    let rec_mode = match advice {
        recommend::Advice::Use(m) => Some(*m),
        _ => None,
    };
    let rec_id = rec_mode.map(benchmark_method_id).unwrap_or(-1);
    let skip_advice = matches!(advice, recommend::Advice::Skip);

    let mut out = Vec::with_capacity(values.len());
    for m in values {
        let saved_sample = sample_bytes.saturating_sub(u64::from(m.size));
        let saving_ratio = (saved_sample as f64 / base_f).clamp(0.0, 1.0);
        let pct_str = format!("{:.1}%", saving_ratio * 100.0);
        let saving_pct = if en {
            pct_str
        } else {
            pct_str.replace('.', ",")
        };
        let proj_saved_bytes = ((proj_eligible as f64) * saving_ratio).floor() as u128;
        let proj_after = proj_total_size.saturating_sub(proj_saved_bytes);
        let proj_before_after = if proj_saved_bytes > 0 {
            let ba = compact_before_after(proj_total_size, proj_after);
            ba.replace(" → ", " → ≈ ")
        } else {
            iec(proj_total_size)
        };
        let proj_saved = if proj_saved_bytes > 0 {
            format!("−{}", iec(proj_saved_bytes))
        } else if en {
            "0 B saved".into()
        } else {
            "0 B hemat".into()
        };
        let sample_before_after =
            compact_before_after(u128::from(sample_bytes), u128::from(m.size));
        let secs = (m.micros as f64 / 1_000_000.0).max(1e-6);
        let mib_s = (base_f / (1024.0 * 1024.0)) / secs;
        let speed_raw = if mib_s >= 100.0 {
            format!("{mib_s:.0} MiB/s")
        } else {
            format!("{mib_s:.1} MiB/s")
        };
        let speed_label = if en {
            speed_raw
        } else {
            speed_raw.replace('.', ",")
        };
        let ms_raw = format!("{:.1} ms", m.micros as f64 / 1000.0);
        let duration_label = if en { ms_raw } else { ms_raw.replace('.', ",") };
        out.push(BenchmarkRow {
            method_id: benchmark_method_id(m.mode),
            name: benchmark_method_display(m.mode).into(),
            tagline: benchmark_method_tagline(m.mode, en).into(),
            saving_ratio: saving_ratio as f32,
            saving_pct: saving_pct.into(),
            sample_before_after: sample_before_after.into(),
            proj_before_after: proj_before_after.into(),
            proj_saved: proj_saved.into(),
            speed_label: speed_label.into(),
            duration_label: duration_label.into(),
            is_recommended: rec_mode == Some(m.mode),
            is_smallest: m.size == min_size && saved_sample > 0,
            is_fastest: m.micros == min_micros,
        });
    }

    let advice_text = match advice {
        recommend::Advice::Use(mode) => {
            if let Some(row) = out.iter().find(|r| r.method_id == benchmark_method_id(mode)) {
                if en {
                    format!(
                        "{} gives the best balance of speed ({}) and savings ({} · {}). Click any row below to pick another method.",
                        row.name, row.speed_label, row.saving_pct, row.proj_saved
                    )
                } else {
                    format!(
                        "{} memberi keseimbangan terbaik antara kecepatan ({}) dan penghematan ({} · {}). Klik baris mana saja untuk memilih metode lain.",
                        row.name, row.speed_label, row.saving_pct, row.proj_saved
                    )
                }
            } else {
                String::new()
            }
        }
        recommend::Advice::Skip => if en {
            "Best savings are under 3% — these assets are already tightly compressed. Skipping is recommended to avoid unnecessary SSD writes."
        } else {
            "Penghematan terbaik di bawah 3% — aset ini sudah sangat padat. Disarankan dilewati agar tidak membuang waktu dan siklus tulis SSD."
        }
        .into(),
        recommend::Advice::Unknown => if en {
            "Not enough data for a recommendation."
        } else {
            "Data belum cukup untuk rekomendasi."
        }
        .into(),
    };
    (out, rec_id, skip_advice, advice_text)
}

#[allow(clippy::too_many_arguments)]
fn render(
    ui: &AppWindow,
    data: &[Game],
    q: &str,
    scope: &str,
    icon_cache: &std::collections::HashMap<String, slint::Image>,
    live_jobs: &[queue::LiveJob],
    approved_sched: &[String],
) {
    let active_data: Vec<&Game> = data.iter().filter(|g| !g.offline).collect();
    let drive_stats = aggregate_drive_stats(active_data.iter().copied());
    let max = drive_stats
        .values()
        .map(|stats| stats.0)
        .max()
        .unwrap_or(1)
        .max(1) as f32;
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
    let scoped_logical: u128 = active_data
        .iter()
        .filter(|g| scope.is_empty() || g.drive.eq_ignore_ascii_case(scope))
        .map(|g| g.size)
        .sum();
    let scoped_allocated: u128 = active_data
        .iter()
        .filter(|g| scope.is_empty() || g.drive.eq_ignore_ascii_case(scope))
        .map(|g| g.allocated)
        .sum();
    let pot_bytes: u128 = ready_estimates.iter().filter_map(|v| *v).sum();
    let denom = scoped_logical.max(1) as f32;
    let saved_pct = if scoped_logical > 0 {
        ((saved as f64 / scoped_logical as f64) * 100.0).round() as i32
    } else {
        0
    };
    let scoped_games: Vec<&Game> = active_data
        .iter()
        .copied()
        .filter(|g| scope.is_empty() || g.drive.eq_ignore_ascii_case(scope))
        .collect();
    let compressed_count = scoped_games
        .iter()
        .filter(|g| g.saved > 0 || g.wof > 0)
        .count() as i32;
    let uncompressed_count = scoped_games
        .iter()
        .filter(|g| g.ready_ignoring_ds() && g.saved == 0 && g.wof == 0)
        .count() as i32;
    let nonsteam_count = scoped_games
        .iter()
        .filter(|g| is_non_launcher_platform(&g.platform))
        .count() as i32;
    let total_saved_all: u128 = active_data.iter().map(|g| g.saved).sum();

    ui.set_saved_ratio((saved as f32 / denom).clamp(0.0, 1.0));
    ui.set_potential_ratio((pot_bytes as f32 / denom).clamp(0.0, 1.0));
    ui.set_saved_pct(saved_pct);
    ui.set_compressed_count(compressed_count);
    ui.set_uncompressed_count(uncompressed_count);
    ui.set_nonsteam_count(nonsteam_count);
    ui.set_total_saved_all(iec(total_saved_all).into());
    ui.set_savings(
        if active_data.iter().any(|g| g.incomplete) {
            format!("{} *", iec(saved))
        } else {
            iec(saved)
        }
        .into(),
    );
    ui.set_potential(pot.display.into());
    ui.set_available(ready_estimates.len() as i32);
    ui.set_total(metrics::iec_opt(Some(scoped_logical)).into());
    ui.set_allocated_total(metrics::iec_opt(Some(scoped_allocated)).into());
    ui.set_count(summary.active_count as i32);
    ui.set_ds(active_data.iter().filter(|g| g.is_direct_storage()).count() as i32);
    ui.set_updates_count(
        active_data
            .iter()
            .filter(|g| g.ready_ignoring_ds() && g.update_info.has_candidates())
            .count() as i32,
    );
    let en = metrics::is_english();
    ui.set_drives(rows(
        drive_stats
            .into_iter()
            .map(|(name, (n, drv_alloc, drv_saved, drv_pot, drv_has_pot))| {
                let pot_str = if drv_has_pot {
                    format!("≈ {}", iec(drv_pot))
                } else if en {
                    "Not analyzed yet".into()
                } else {
                    "Belum dianalisis".into()
                };
                Row {
                    name: name.into(),
                    meta: if en {
                        format!(
                            "Saved {} · {}",
                            iec(drv_saved),
                            if drv_has_pot {
                                format!("≈ {} more", iec(drv_pot))
                            } else {
                                "Not analyzed".into()
                            }
                        )
                    } else {
                        format!(
                            "Hemat {} · {}",
                            iec(drv_saved),
                            if drv_has_pot {
                                format!("≈ {} lagi", iec(drv_pot))
                            } else {
                                "Belum dianalisis".into()
                            }
                        )
                    }
                    .into(),
                    saved_label: iec(drv_saved).into(),
                    drive_short_saved: short_gib_badge(drv_saved).into(),
                    saving: drv_saved as f32 / max,
                    potential_ratio: drv_pot as f32 / max,
                    tooltip: if en {
                        format!(
                            "{name}  ·  Logical {}  ·  On disk {}  ·  Saved {}  ·  Potential {pot_str}",
                            iec(n),
                            iec(drv_alloc),
                            iec(drv_saved)
                        )
                    } else {
                        format!(
                            "{name}  ·  Asli {}  ·  Di disk {}  ·  Hemat {}  ·  Potensi {pot_str}",
                            iec(n),
                            iec(drv_alloc),
                            iec(drv_saved)
                        )
                    }
                    .into(),
                    size: iec(n).into(),
                    ratio: n as f32 / max,
                    ..Default::default()
                }
            })
            .collect(),
    ));
    let largest = active_data.iter().map(|g| g.size).max().unwrap_or(1).max(1) as f32;
    let page = ui.get_page();
    let apply_lib_filters = matches!(page, 2 | 7 | 8);
    let query = if apply_lib_filters {
        q.to_lowercase()
    } else {
        String::new()
    };
    let plat_filter = if apply_lib_filters {
        ui.get_platform_filter()
    } else {
        0
    };
    let status_filter = if apply_lib_filters {
        ui.get_status_filter()
    } else {
        0
    };
    let sort_mode = ui.get_sort_mode();
    let mut filtered: Vec<(&Game, String)> = data
        .iter()
        .filter(|g| {
            let plat_ok = match plat_filter {
                1 => g.platform.contains("Steam"),
                2 => g.platform.contains("Epic"),
                3 => is_non_launcher_platform(&g.platform),
                _ => true,
            };
            let st_ok = match status_filter {
                1 => g.ready_ignoring_ds() && g.saved == 0 && g.wof == 0,
                2 => g.saved > 0 || g.wof > 0,
                3 => g.health() == health::Health::NeedsRecompress,
                4 => g.health() == health::Health::Unavailable || g.offline,
                _ => true,
            };
            plat_ok
                && st_ok
                && (page != 7 || (g.ready_ignoring_ds() && g.update_info.has_candidates()))
                && (page != 8 || g.restore || g.wof > 0)
                && (scope.is_empty() || g.drive.eq_ignore_ascii_case(scope))
        })
        .filter_map(|g| {
            let title_key = g.title.to_lowercase();
            (query.is_empty() || title_key.contains(&query)).then_some((g, title_key))
        })
        .collect();
    sort_filtered_games(&mut filtered, sort_mode);
    let list: Vec<Row> = filtered
        .iter()
        .map(|(g, _)| {
            let key_str = g.path.to_string_lossy().into_owned();
            let health_lbl = g.health().label_localized(en);
            let status: std::borrow::Cow<'_, str> = if g.offline {
                "Offline".into()
            } else if let Some(reason) = &g.block_reason {
                reason.as_str().into()
            } else if page == 8 && !g.restore && g.wof > 0 {
                if en {
                    "Managed outside app"
                } else {
                    "Dikelola di luar aplikasi"
                }
                .into()
            } else if page == 7 && g.update_info.has_candidates() {
                if en {
                    format!(
                        "{} file{} changed",
                        g.update_info.changed_files,
                        if g.update_info.changed_files == 1 {
                            ""
                        } else {
                            "s"
                        }
                    )
                } else {
                    format!("{} file berubah", g.update_info.changed_files)
                }
                .into()
            } else if g.ds.confidence != direct_storage::Confidence::Unknown {
                g.ds.confidence.badge_localized(en).into()
            } else {
                "".into()
            };
            let build_note = match (&g.update_info.old_build, &g.update_info.new_build) {
                (Some(old), Some(new)) if old != new => format!("   /   Build {old} → {new}"),
                _ => String::new(),
            };
            let status_part = if status.is_empty() {
                String::new()
            } else {
                format!("   /   {status}")
            };
            let disp_plat = display_platform(&g.platform);
            let meta = format!(
                "{}   /   {}   /   {}{status_part}{build_note}{}",
                disp_plat,
                g.drive,
                health_lbl,
                if g.incomplete {
                    if en {
                        "   /   Partial"
                    } else {
                        "   /   Parsial"
                    }
                } else {
                    ""
                }
            );
            let estimate = g
                .estimate
                .map(|n| format!("≈ {}", iec(n)))
                .unwrap_or_else(|| "—".into());
            let (mono_str, mono_tone) = icons::monogram(&g.title);
            let cached_icon = icon_cache.get(&key_str).cloned();
            let has_icon = cached_icon.is_some();
            let live_match = live_jobs.iter().find(|j| {
                !matches!(
                    j.state,
                    queue::LiveJobState::Done | queue::LiveJobState::Failed
                ) && (j.game_id == g.id || j.root == g.path)
            });
            let (job_state, job_progress) = match live_match {
                Some(j) => (
                    match j.state {
                        queue::LiveJobState::Preparing => 1,
                        queue::LiveJobState::Running => 2,
                        queue::LiveJobState::Pending => 3,
                        queue::LiveJobState::Deferred => 4,
                        queue::LiveJobState::Done | queue::LiveJobState::Failed => 0,
                    },
                    j.progress,
                ),
                None => (0, 0.0),
            };
            let pct_num = if g.size > 0 && g.saved > 0 {
                (g.saved as f64 / g.size as f64 * 100.0).round() as u32
            } else {
                0
            };
            let before_after_label = if !g.offline && g.saved > 0 {
                compact_before_after(g.size, g.allocated)
            } else {
                String::new()
            };
            let est_after_label = if !g.offline && g.saved == 0 {
                g.estimate
                    .filter(|&e| e > 0 && g.size > 0)
                    .map(|e| format!("≈ {}", iec(g.size.saturating_sub(e))))
                    .unwrap_or_default()
            } else {
                String::new()
            };
            Row {
                key: key_str.as_str().into(),
                saving: if g.size > 0 {
                    (g.saved as f32 / g.size as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                },
                potential_ratio: g.estimate.unwrap_or(0) as f32 / largest,
                can: g.ready(),
                can_override: g.ready_ignoring_ds() && g.is_direct_storage(),
                restore: g.restore,
                name: g.title.as_str().into(),
                size: if g.offline {
                    "—".into()
                } else {
                    iec(g.size).into()
                },
                ratio: g.size as f32 / largest,
                detail: "open".into(),
                meta: meta.into(),
                saved_label: if g.offline {
                    "—".into()
                } else {
                    iec(g.saved).into()
                },
                estimate_label: estimate.into(),
                icon: cached_icon.unwrap_or_default(),
                has_icon,
                monogram: mono_str.into(),
                monogram_tone: mono_tone,
                platform_label: disp_plat.into(),
                drive_label: g.drive.as_str().into(),
                engine_label: g.engine_hint.as_str().into(),
                job_state,
                job_progress,
                pct_label: format!("{pct_num}%").into(),
                before_label: iec(g.size).into(),
                after_label: iec(g.allocated).into(),
                before_after_label: before_after_label.into(),
                est_after_label: est_after_label.into(),
                ..Default::default()
            }
        })
        .collect();
    let row_idx_by_key: std::collections::HashMap<&str, usize> = list
        .iter()
        .enumerate()
        .map(|(idx, r)| (r.key.as_str(), idx))
        .collect();
    // Populate Dashboard Bento models: Quick Compress (Top 3 by highest potential) & Top Compressed Games (Top 4)
    if page == 0 {
        let mut quick_pool: Vec<&Row> = list
            .iter()
            .filter(|r| {
                (r.can || r.job_state > 0)
                    && (scope.is_empty() || r.drive_label.as_str().eq_ignore_ascii_case(scope))
            })
            .collect();
        quick_pool.sort_by(|a, b| {
            // Prioritize active jobs, then uncompressed games, then highest potential savings
            b.job_state
                .cmp(&a.job_state)
                .then_with(|| (a.saving <= 0.001).cmp(&(b.saving <= 0.001)).reverse())
                .then_with(|| {
                    b.potential_ratio
                        .partial_cmp(&a.potential_ratio)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| {
                    b.ratio
                        .partial_cmp(&a.ratio)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });
        if quick_pool.len() < 3 {
            let mut ds_pool: Vec<&Row> = list
                .iter()
                .filter(|r| {
                    r.can_override
                        && !quick_pool.iter().any(|x| x.key == r.key)
                        && (scope.is_empty() || r.drive_label.as_str().eq_ignore_ascii_case(scope))
                })
                .collect();
            ds_pool.sort_by(|a, b| {
                b.potential_ratio
                    .partial_cmp(&a.potential_ratio)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            quick_pool.extend(ds_pool);
        }
        quick_pool.truncate(3);
        ui.set_quick_games(rows(quick_pool.into_iter().cloned().collect()));

        let top_pct = ui.get_top_pct();
        let mut compressed_games: Vec<&Game> = active_data
            .iter()
            .copied()
            .filter(|g| g.saved > 0 && (scope.is_empty() || g.drive.eq_ignore_ascii_case(scope)))
            .collect();
        if top_pct {
            compressed_games.sort_by(|a, b| {
                let pa = if a.size > 0 {
                    a.saved as f64 / a.size as f64
                } else {
                    0.0
                };
                let pb = if b.size > 0 {
                    b.saved as f64 / b.size as f64
                } else {
                    0.0
                };
                pb.partial_cmp(&pa).unwrap_or(std::cmp::Ordering::Equal)
            });
        } else {
            compressed_games.sort_by_key(|a| std::cmp::Reverse(a.saved));
        }
        compressed_games.truncate(4);
        let max_saved = compressed_games.first().map_or(1u128, |g| g.saved.max(1)) as f32;
        let top_rows: Vec<Row> = compressed_games
            .into_iter()
            .filter_map(|g| {
                let k = g.path.to_string_lossy();
                let &idx = row_idx_by_key.get(k.as_ref())?;
                let mut row = list[idx].clone();
                row.ratio = (g.saved as f32 / max_saved).clamp(0.05, 1.0);
                Some(row)
            })
            .collect();
        ui.set_top_compressed(rows(top_rows));
    }
    if page == 5 {
        let sched_rows: Vec<Row> = active_data
            .iter()
            .filter(|g| g.ready() && g.hints.is_empty() && g.ds.doc.is_none() && !g.id.is_empty())
            .map(|g| Row {
                key: g.id.as_str().into(),
                name: g.title.as_str().into(),
                meta: format!("{} · {}", g.drive, iec(g.size)).into(),
                selected: approved_sched.iter().any(|id| id == &g.id),
                ..Default::default()
            })
            .collect();
        ui.set_schedule_games(rows(sched_rows));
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
                    let k = g.path.to_string_lossy();
                    let &idx = row_idx_by_key.get(k.as_ref())?;
                    let mut row = list[idx].clone();
                    row.ratio = e as f32 / max_pot;
                    Some(row)
                })
                .collect(),
        ));
        let mut mapped_games: Vec<(&Game, Row)> = active_data
            .iter()
            .copied()
            .filter(|g| {
                g.allocated > 0
                    && !g.incomplete
                    && (scope.is_empty() || g.drive.eq_ignore_ascii_case(scope))
            })
            .filter_map(|g| {
                let k = g.path.to_string_lossy();
                let &idx = row_idx_by_key.get(k.as_ref())?;
                Some((g, list[idx].clone()))
            })
            .collect();
        mapped_games.sort_by_key(|(g, _)| std::cmp::Reverse(g.allocated));
        let mut weights: Vec<u128> = Vec::with_capacity(mapped_games.len().min(20) + 1);
        let mut tiles: Vec<Row> = Vec::with_capacity(mapped_games.len().min(20) + 1);
        let mut rest: u128 = 0;
        for (i, (g, row)) in mapped_games.into_iter().enumerate() {
            if i < 20 {
                weights.push(g.allocated);
                tiles.push(row);
            } else {
                rest = rest.saturating_add(g.allocated);
            }
        }
        if rest > 0 {
            weights.push(rest);
            tiles.push(Row {
                name: if en { "Other" } else { "Lainnya" }.into(),
                size: iec(rest).into(),
                ..Default::default()
            });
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
    if page == 3 {
        use slint::Model;
        let prev_selected_key: Option<String> = {
            let cur_model = ui.get_bench_games();
            let cur_idx = ui.get_bench_game_idx();
            usize::try_from(cur_idx)
                .ok()
                .and_then(|i| cur_model.row_data(i))
                .map(|r| r.key.to_string())
                .filter(|k| !k.is_empty())
        };
        let mut bench_pool: Vec<&Game> = active_data
            .iter()
            .copied()
            .filter(|g| {
                g.ready_ignoring_ds() && estimate::has_sampleable_candidate(&g.candidate_list)
            })
            .collect();
        if bench_pool.is_empty() {
            bench_pool = active_data
                .iter()
                .copied()
                .filter(|g| g.size >= u128::from(estimate::MIN_SAMPLE_BYTES))
                .collect();
        }
        bench_pool.sort_by(|a, b| {
            b.eligible
                .cmp(&a.eligible)
                .then_with(|| b.size.cmp(&a.size))
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        let bench_rows: Vec<Row> = bench_pool
            .into_iter()
            .map(|g| {
                let key_str = g.path.to_string_lossy().into_owned();
                let (mono_str, mono_tone) = icons::monogram(&g.title);
                let cached_icon = icon_cache.get(&key_str).cloned();
                Row {
                    key: key_str.into(),
                    name: g.title.as_str().into(),
                    size: iec(g.size).into(),
                    drive_label: g.drive.as_str().into(),
                    can: g.ready(),
                    can_override: g.ready_ignoring_ds() && g.is_direct_storage(),
                    has_icon: cached_icon.is_some(),
                    icon: cached_icon.unwrap_or_default(),
                    monogram: mono_str.into(),
                    monogram_tone: mono_tone,
                    ..Default::default()
                }
            })
            .collect();
        let next_idx = prev_selected_key
            .as_deref()
            .and_then(|pk| bench_rows.iter().position(|r| r.key.as_str() == pk))
            .map(|i| i as i32)
            .unwrap_or(0);
        ui.set_bench_games(rows(bench_rows));
        ui.set_bench_game_idx(next_idx);
    }
    ui.set_games(rows(list));
    sync_open_game_detail(ui, data, icon_cache, live_jobs, en);
}
fn trend_bars(slice: &[store::TrendDay]) -> ModelRc<Row> {
    let en = metrics::is_english();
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
                    if en {
                        "No activity".into()
                    } else {
                        "Tidak ada aktivitas".into()
                    }
                } else {
                    match day.net {
                        None => {
                            if en {
                                "Incomplete data (partial)".into()
                            } else {
                                "Data tidak lengkap (parsial)".into()
                            }
                        }
                        Some(n) => {
                            if en {
                                format!(
                                    "Saved {} · Used {} · Net {}{}",
                                    iec(day.saved.max(0) as u128),
                                    iec(day.restored.max(0) as u128),
                                    if n >= 0 { "+" } else { "−" },
                                    iec(n.unsigned_abs() as u128)
                                )
                            } else {
                                format!(
                                    "Dihemat {} · Terpakai {} · Bersih {}{}",
                                    iec(day.saved.max(0) as u128),
                                    iec(day.restored.max(0) as u128),
                                    if n >= 0 { "+" } else { "−" },
                                    iec(n.unsigned_abs() as u128)
                                )
                            }
                        }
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

fn refresh_trends_async(worker: &worker::Worker, weak: slint::Weak<AppWindow>, scope: String) {
    worker.send(move |worker_db| {
        let drv = (!scope.is_empty()).then_some(scope.as_str());
        let res = worker_db
            .as_ref()
            .map(|db| store::trend_for_drive(db, drv))
            .unwrap_or_else(|| store::connect().and_then(|db| store::trend_for_drive(&db, drv)));
        if let Ok((has_any, days)) = res {
            let _ = weak.upgrade_in_event_loop(move |u| apply_trends_ui(&u, has_any, &days));
        }
    });
}

type DriveStats = (u128, u128, u128, u128, bool);

fn aggregate_drive_stats<'a>(
    games: impl IntoIterator<Item = &'a Game>,
) -> std::collections::BTreeMap<&'a str, DriveStats> {
    let mut stats_by_drive = std::collections::BTreeMap::new();
    for game in games {
        let stats = stats_by_drive
            .entry(game.drive.as_str())
            .or_insert((0, 0, 0, 0, false));
        stats.0 += game.size;
        stats.1 += game.allocated;
        stats.2 += game.saved;
        if let Some(estimate) = game.estimate {
            stats.3 += estimate;
            stats.4 = true;
        }
    }
    stats_by_drive
}

fn sort_filtered_games(filtered: &mut [(&Game, String)], sort_mode: i32) {
    match sort_mode {
        1 => filtered.sort_by(|(a, a_title), (b, b_title)| {
            b.saved.cmp(&a.saved).then_with(|| a_title.cmp(b_title))
        }),
        2 => filtered.sort_by(
            |(a, a_title), (b, b_title)| match (b.estimate, a.estimate) {
                (Some(be), Some(ae)) => be.cmp(&ae).then_with(|| a_title.cmp(b_title)),
                (Some(_), None) => std::cmp::Ordering::Greater,
                (None, Some(_)) => std::cmp::Ordering::Less,
                (None, None) => a_title.cmp(b_title),
            },
        ),
        3 => filtered.sort_by(|(a, a_title), (b, b_title)| {
            a_title.cmp(b_title).then_with(|| a.id.cmp(&b.id))
        }),
        _ => filtered.sort_by(|(a, a_title), (b, b_title)| {
            b.size.cmp(&a.size).then_with(|| a_title.cmp(b_title))
        }),
    }
}

enum UiMsg {
    Cached {
        games: Vec<Game>,
        icons: Vec<(String, icons::RawIcon)>,
    },
    ScanPartial {
        gen_id: u64,
        games: Vec<Game>,
    },
    ScanComplete {
        gen_id: u64,
        games: Vec<Game>,
        notice: String,
    },
    AnalyzeDelta {
        expected_gen: u64,
        expected_ana_gen: u64,
        updates: Vec<(String, estimate::EstimateResult)>,
    },
    AnalyzeDone {
        expected_gen: u64,
        expected_ana_gen: u64,
        updates: Vec<(String, estimate::EstimateResult)>,
        note: String,
    },
    MethodEstimatesLoaded {
        expected_gen: u64,
        expected_ana_gen: u64,
        updates: Vec<(String, estimate::CacheLookup)>,
        need_reanalyze: bool,
    },
    IconsLoaded {
        items: Vec<(String, String, icons::RawIcon)>,
        done_keys: Vec<String>,
        persist: bool,
    },
    GameUpdated {
        game: Box<Game>,
    },
    QueueSync,
    QueueProgress {
        root_key: String,
        progress: f32,
        note: String,
    },
    ReKickLiveQueue,
    LiveTelemetryReset {
        total_bytes: u128,
        drive: String,
    },
    LiveBytes(u128),
}

fn drive_letter_of(path: &Path) -> String {
    path.components()
        .next()
        .map(|v| {
            v.as_os_str()
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_ascii_uppercase()
        })
        .unwrap_or_default()
}

/// Build round-robin initial index order across physical disks so every physical drive
/// (including slower HDDs) starts working immediately at t = 0 without idling.
fn interleave_by_disk(topos: &[storage::DriveTopology]) -> std::collections::VecDeque<usize> {
    use std::collections::{BTreeMap, VecDeque};
    let mut buckets: BTreeMap<&str, VecDeque<usize>> = BTreeMap::new();
    for (i, t) in topos.iter().enumerate() {
        buckets.entry(t.disk_key.as_str()).or_default().push_back(i);
    }
    let mut order = VecDeque::with_capacity(topos.len());
    loop {
        let mut progressed = false;
        for q in buckets.values_mut() {
            if let Some(i) = q.pop_front() {
                order.push_back(i);
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    order
}

fn resolve_topologies(drives: &[String]) -> Vec<storage::DriveTopology> {
    let mut cache: std::collections::HashMap<&str, storage::DriveTopology> =
        std::collections::HashMap::new();
    drives
        .iter()
        .map(|d| {
            cache
                .entry(d.as_str())
                .or_insert_with(|| storage::drive_topology(d))
                .clone()
        })
        .collect()
}

fn run_profile_scan() {
    use std::collections::HashMap;
    use std::sync::{Condvar, Mutex, atomic::AtomicBool, mpsc};
    use std::time::Instant;

    let t_total = Instant::now();
    let _ = store::load(None);
    let mut db = match store::connect() {
        Ok(c) => c,
        Err(e) => {
            println!("PROFILE_ERROR db={e}");
            return;
        }
    };
    let _ = store::cleanup_corrupt_games(&db);
    let method_idx: usize = db
        .query_row(
            "SELECT coalesce((SELECT value FROM settings WHERE key='default_method'),'1')",
            [],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1);
    let method = compact::MODES.get(method_idx).copied().unwrap_or("LZX");
    let excluded = engine::effective_exclusions(&db);
    let ds_sources = direct_storage::bundled_sources();

    let t_disc = Instant::now();
    let scan_ctx = discovery::ScanContext::new();
    let mut entries = discovery::discover_with_context(&scan_ctx);
    let strict = store::bool_setting(&db, "detect_strict", false);
    let forced = store::forced_games(&db);
    let ignored = store::ignored_folders(&db);
    let mut known_keys: std::collections::HashSet<String> = entries
        .iter()
        .map(|g| discovery::norm_path_key(&g.path))
        .collect();
    if store::bool_setting(&db, "auto_scan_non_launcher", true) {
        let (nl_games, _) = discovery::discover_non_launcher_with_context(
            &scan_ctx,
            strict,
            &forced,
            &ignored,
            &known_keys,
        );
        for g in nl_games {
            let k = discovery::norm_path_key(&g.path);
            if known_keys.insert(k) {
                entries.push(g);
            }
        }
    }
    let custom_roots = store::custom_scan_roots(&db);
    if !custom_roots.is_empty() {
        let (custom_games, _) =
            discovery::discover_custom_roots(&custom_roots, strict, &forced, &ignored);
        for g in custom_games {
            let k = discovery::norm_path_key(&g.path);
            if known_keys.insert(k) {
                entries.push(g);
            }
        }
    }
    if let Ok(paths) = store::manual_folders(&mut db, None) {
        for path in paths {
            if let Some(name) = path.file_name() {
                entries.push(discovery::DiscoveredGame {
                    path: path.clone(),
                    title: name.to_string_lossy().into_owned(),
                    platform: detect_manual_platform(&path),
                    app_id: String::new(),
                    build: None,
                    launch_exe: None,
                    engine_hint: String::new(),
                });
            }
        }
    }
    let mut unique_groups: Vec<(PathBuf, Vec<discovery::DiscoveredGame>)> = Vec::new();
    let mut key_to_idx: HashMap<String, usize> = HashMap::new();
    for entry in entries {
        if entry.path.file_name().is_none() || !entry.path.is_absolute() {
            continue;
        }
        let Ok(canon) = entry.path.canonicalize() else {
            continue;
        };
        let norm = canon.to_string_lossy().to_lowercase();
        if let Some(&idx) = key_to_idx.get(&norm) {
            unique_groups[idx].1.push(entry);
        } else {
            let idx = unique_groups.len();
            key_to_idx.insert(norm, idx);
            unique_groups.push((canon, vec![entry]));
        }
    }
    let disc_ms = t_disc.elapsed().as_millis();

    let t_cache_load = Instant::now();
    let all_wof_cache = store::load_all_wof_cache(&db);
    let all_wof_skipped = store::load_all_wof_skipped(&db);
    let all_last_methods = store::load_all_last_methods(&db);
    let cache_load_ms = t_cache_load.elapsed().as_millis();

    let drives: Vec<String> = unique_groups
        .iter()
        .map(|(p, _)| drive_letter_of(p))
        .collect();
    let topos = resolve_topologies(&drives);
    let validator = engine::ScanRootValidator::new();
    let total_unique = unique_groups.len();

    let t_walk = Instant::now();
    let mut per_game_timings: Vec<(u128, String, String, bool, catalog::WalkStats)> = Vec::new();
    let mut games: Vec<Game> = Vec::new();
    let mut wof_deltas: Vec<(String, store::WofCacheDelta)> = Vec::new();
    let mut wof_skipped_deltas: Vec<(String, store::WofSkippedDelta)> = Vec::new();
    let mut total_stats = catalog::WalkStats::default();

    {
        struct WorkState {
            queue: std::collections::VecDeque<usize>,
            active_per_disk: HashMap<String, usize>,
            remaining_per_disk: HashMap<String, usize>,
        }
        let mut remaining_per_disk: HashMap<String, usize> = HashMap::new();
        for t in &topos {
            *remaining_per_disk.entry(t.disk_key.clone()).or_default() += 1;
        }
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 8)
            .min(total_unique.max(1));
        let state = Mutex::new(WorkState {
            queue: interleave_by_disk(&topos),
            active_per_disk: HashMap::new(),
            remaining_per_disk,
        });
        let cv = Condvar::new();
        let (done_tx, done_rx) = mpsc::channel::<(usize, u128, catalog::InspectOutcome)>();
        let groups_ref = &unique_groups;
        let topos_ref = &topos;
        let excluded_ref = &excluded;
        let validator_ref = &validator;
        let wof_cache_ref = &all_wof_cache;
        let wof_skipped_ref = &all_wof_skipped;
        let last_methods_ref = &all_last_methods;
        let state_ref = &state;
        let cv_ref = &cv;

        std::thread::scope(|scope| {
            for _ in 0..workers {
                let tx_w = done_tx.clone();
                scope.spawn(move || {
                    loop {
                        let (idx, disk_key, is_hdd, intra_threads) = {
                            let mut st = lock_unpoison(state_ref);
                            loop {
                                if st.queue.is_empty() {
                                    return;
                                }
                                let pick = st.queue.iter().position(|&i| {
                                    let t = &topos_ref[i];
                                    let cap = if t.is_hdd { 1 } else { 4 };
                                    st.active_per_disk.get(&t.disk_key).copied().unwrap_or(0) < cap
                                });
                                if let Some(pos) = pick {
                                    let i = st.queue.remove(pos).unwrap();
                                    let t = &topos_ref[i];
                                    *st.active_per_disk.entry(t.disk_key.clone()).or_default() += 1;
                                    let rem = st
                                        .remaining_per_disk
                                        .get(&t.disk_key)
                                        .copied()
                                        .unwrap_or(1);
                                    let intra = if t.is_hdd {
                                        1
                                    } else if rem <= 2 {
                                        4
                                    } else if rem <= 4 {
                                        2
                                    } else {
                                        1
                                    };
                                    break (i, t.disk_key.clone(), t.is_hdd, intra);
                                }
                                st = wait_unpoison(cv_ref, st);
                            }
                        };
                        let t0 = Instant::now();
                        let canon = &groups_ref[idx].0;
                        let gid = catalog::dir_volume_and_id(canon).map(|(_, id)| id);
                        let gcache = gid.as_deref().and_then(|id| wof_cache_ref.get(id));
                        let gskipped = gid.as_deref().and_then(|id| wof_skipped_ref.get(id));
                        let skip_m = gid
                            .as_deref()
                            .and_then(|id| last_methods_ref.get(id).copied())
                            .unwrap_or(method);
                        let outcome = catalog::inspect_with_cache(
                            canon,
                            excluded_ref,
                            Some(validator_ref),
                            gcache,
                            gskipped,
                            skip_m,
                            is_hdd,
                            intra_threads,
                            None,
                        );
                        let elapsed = t0.elapsed().as_millis();
                        {
                            let mut st = lock_unpoison(state_ref);
                            if let Some(cnt) = st.active_per_disk.get_mut(&disk_key) {
                                *cnt = cnt.saturating_sub(1);
                            }
                            if let Some(rem) = st.remaining_per_disk.get_mut(&disk_key) {
                                *rem = rem.saturating_sub(1);
                            }
                            cv_ref.notify_all();
                        }
                        let _ = tx_w.send((idx, elapsed, outcome));
                    }
                });
            }
            drop(done_tx);
            while let Ok((idx, ms, outcome)) = done_rx.recv() {
                let stats = outcome.stats;
                total_stats.dirs += stats.dirs;
                total_stats.files += stats.files;
                total_stats.wof_cache_hits += stats.wof_cache_hits;
                total_stats.wof_cache_misses += stats.wof_cache_misses;
                let title = unique_groups[idx]
                    .1
                    .first()
                    .map(|e| e.title.clone())
                    .unwrap_or_default();
                per_game_timings.push((ms, title, drives[idx].clone(), topos[idx].is_hdd, stats));
                let mut base = outcome.game;
                if let Ok((managed, restore)) =
                    engine::managed_from_walk(&db, &base.id, &base.wof_files)
                {
                    base.managed = managed;
                    base.restore = restore;
                }
                base.wof_files.clear();
                if !outcome.wof_delta.upserts.is_empty() || !outcome.wof_delta.stale_fids.is_empty()
                {
                    wof_deltas.push((base.id.clone(), outcome.wof_delta));
                }
                if !outcome.wof_skipped_delta.upserts.is_empty()
                    || !outcome.wof_skipped_delta.stale_fids.is_empty()
                {
                    wof_skipped_deltas.push((base.id.clone(), outcome.wof_skipped_delta));
                }
                for entry in &unique_groups[idx].1 {
                    let mut g = base.clone();
                    let doc = direct_storage::match_source(
                        ds_sources,
                        &entry.platform,
                        (!entry.app_id.is_empty()).then_some(entry.app_id.as_str()),
                        entry.build.as_deref(),
                    );
                    g.ds = direct_storage::classify(g.hints.clone(), doc, !g.incomplete, None);
                    if let Ok(info) =
                        updates::detect(&db, &g.id, entry.build.as_deref(), g.candidates)
                    {
                        g.update_info = info;
                    }
                    g.title = entry.title.clone();
                    g.platform = entry.platform.clone();
                    g.app_id = (!entry.app_id.is_empty()).then_some(entry.app_id.clone());
                    g.build = entry.build.clone();
                    if g.launch_exe.is_none() {
                        g.launch_exe = entry.launch_exe.clone();
                    }
                    if g.engine_hint.is_empty() && !entry.engine_hint.is_empty() {
                        g.engine_hint = entry.engine_hint.clone();
                    }
                    if g.ready_ignoring_ds() && !g.id.is_empty() {
                        let fp = estimate::fingerprint(&g.candidate_list);
                        match estimate::load_cache_status(&db, &g.id, &fp, method) {
                            Ok(estimate::CacheLookup::Hit(cached)) => {
                                g.covered = cached.covered;
                                g.estimate = Some(cached.potential);
                                g.estimate_checked = true;
                            }
                            Ok(estimate::CacheLookup::Unmeasurable) => {
                                g.estimate_checked = true;
                            }
                            _ => (),
                        }
                    }
                    catalog::merge_alias(&mut games, g);
                }
            }
        });
    }
    let walk_ms = t_walk.elapsed().as_millis();

    let t_db = Instant::now();
    let _ = store::save_scan_batch(&mut db, &games, &wof_deltas, &wof_skipped_deltas, 1, false);
    let db_ms = t_db.elapsed().as_millis();

    let t_ana = Instant::now();
    let uncached: Vec<_> = games
        .iter()
        .filter(|g| {
            g.ready_ignoring_ds()
                && !g.id.is_empty()
                && !g.estimate_checked
                && g.estimate.is_none()
                && estimate::has_sampleable_candidate(&g.candidate_list)
        })
        .map(|g| {
            (
                g.id.clone(),
                g.path.clone(),
                g.drive.clone(),
                g.candidate_list.clone(),
                estimate::fingerprint(&g.candidate_list),
            )
        })
        .collect();
    let uncached_count = uncached.len();
    let mut computed: Vec<(String, String, Option<estimate::EstimateResult>)> = Vec::new();
    let mut computed_hits = 0usize;
    if !uncached.is_empty() {
        let cancel = AtomicBool::new(false);
        let a_drives: Vec<String> = uncached.iter().map(|x| x.2.clone()).collect();
        let a_topos = resolve_topologies(&a_drives);
        struct AnaState {
            queue: std::collections::VecDeque<usize>,
            active_per_disk: HashMap<String, usize>,
        }
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 6)
            .min(uncached.len());
        let state = Mutex::new(AnaState {
            queue: interleave_by_disk(&a_topos),
            active_per_disk: HashMap::new(),
        });
        let cv = Condvar::new();
        let (tx_a, rx_a) = mpsc::channel::<(String, String, Option<estimate::EstimateResult>)>();
        let unc_ref = &uncached;
        let topos_ref = &a_topos;
        let state_ref = &state;
        let cv_ref = &cv;
        let cancel_ref = &cancel;
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let tx_w = tx_a.clone();
                scope.spawn(move || {
                    let Ok(scratch) = compact::scratch_dir() else {
                        return;
                    };
                    loop {
                        let (idx, disk_key, is_hdd) = {
                            let mut st = lock_unpoison(state_ref);
                            loop {
                                if st.queue.is_empty() {
                                    let _ = scratch.close();
                                    return;
                                }
                                let pick = st.queue.iter().position(|&i| {
                                    let t = &topos_ref[i];
                                    let cap = if t.is_hdd { 1 } else { 4 };
                                    st.active_per_disk.get(&t.disk_key).copied().unwrap_or(0) < cap
                                });
                                if let Some(pos) = pick {
                                    let i = st.queue.remove(pos).unwrap();
                                    let t = &topos_ref[i];
                                    *st.active_per_disk.entry(t.disk_key.clone()).or_default() += 1;
                                    break (i, t.disk_key.clone(), t.is_hdd);
                                }
                                st = wait_unpoison(cv_ref, st);
                            }
                        };
                        let (ref gid, ref root, _, ref cands, ref fp) = unc_ref[idx];
                        let max_samples = if is_hdd { 6 } else { 12 };
                        let res = estimate::analyze_candidates_in_dir(
                            root,
                            cands,
                            method,
                            max_samples,
                            cancel_ref,
                            scratch.path(),
                        );
                        {
                            let mut st = lock_unpoison(state_ref);
                            if let Some(cnt) = st.active_per_disk.get_mut(&disk_key) {
                                *cnt = cnt.saturating_sub(1);
                            }
                            cv_ref.notify_all();
                        }
                        let _ = tx_w.send((gid.clone(), fp.clone(), res));
                    }
                });
            }
            drop(tx_a);
            while let Ok((gid, fp, res)) = rx_a.recv() {
                if res.is_some() {
                    computed_hits += 1;
                }
                computed.push((gid, fp, res));
            }
        });
        let _ = store::save_estimates_batch(&mut db, method, &computed);
    }
    let ana_ms = t_ana.elapsed().as_millis();
    let total_ms = t_total.elapsed().as_millis();

    for g in &games {
        if g.incomplete && !g.issues.is_empty() {
            let extra = g.issue_count.saturating_sub(g.issues.len());
            let detail = if extra > 0 {
                format!("{}\n… dan {extra} item lainnya", g.issues.join("\n"))
            } else {
                g.issues.join("\n")
            };
            applog::warn(
                applog::Category::Scan,
                Some("SCAN_PARTIAL"),
                Some(&g.title),
                format!(
                    "Pemindaian parsial: {} folder/berkas tidak terukur atau dilewati",
                    g.issue_count
                ),
                Some(detail),
            );
        }
    }
    applog::ok(
        applog::Category::Scan,
        Some("ProfileScan"),
        format!(
            "Profile scan selesai dalam {total_ms} ms (walk={walk_ms} ms, analyze={ana_ms} ms, {} game, {} berkas)",
            games.len(),
            total_stats.files
        ),
        Some(format!(
            "discover={disc_ms}ms · cache_load={cache_load_ms}ms · db={db_ms}ms · method={method} · uncached={uncached_count} · computed={computed_hits} · wof_hits={} · wof_misses={}",
            total_stats.wof_cache_hits, total_stats.wof_cache_misses
        )),
    );

    println!(
        "PROFILE total={}ms discover={}ms cache_load={}ms walk={}ms db={}ms analyze={}ms (method={} games={} uncached={} computed={} dirs={} files={} wof_hits={} wof_misses={})",
        total_ms,
        disc_ms,
        cache_load_ms,
        walk_ms,
        db_ms,
        ana_ms,
        method,
        games.len(),
        uncached_count,
        computed_hits,
        total_stats.dirs,
        total_stats.files,
        total_stats.wof_cache_hits,
        total_stats.wof_cache_misses,
    );
    per_game_timings.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (ms, title, drv, hdd, st) in per_game_timings.into_iter().take(8) {
        println!(
            "  SLOW {:>5}ms  {} ({})  dirs={} files={} wof_hits={} wof_misses={}  {}",
            ms,
            drv,
            if hdd { "HDD" } else { "SSD" },
            st.dirs,
            st.files,
            st.wof_cache_hits,
            st.wof_cache_misses,
            title
        );
    }
}

fn log_rows(entries: &[applog::LogEntry], en: bool) -> ModelRc<LogRow> {
    let items: Vec<LogRow> = entries
        .iter()
        .map(|e| {
            let mut preview_parts: Vec<String> = Vec::with_capacity(3);
            if let Some(code) = &e.code {
                preview_parts.push(format!("[{code}]"));
            }
            if let Some(target) = &e.target {
                preview_parts.push(target.clone());
            }
            if let Some(detail) = &e.detail
                && let Some(first_line) = detail.lines().next()
                && !first_line.trim().is_empty()
            {
                preview_parts.push(first_line.trim().to_owned());
            }
            let preview = if preview_parts.is_empty() {
                e.timestamp.clone()
            } else {
                preview_parts.join("  ·  ")
            };
            LogRow {
                time: e.time_short.as_str().into(),
                level: e.level.as_i32(),
                level_label: e.level.badge().into(),
                category: e.category.label_localized(en).into(),
                code: e.code.as_deref().unwrap_or_default().into(),
                target: e.target.as_deref().unwrap_or_default().into(),
                message: e.message.as_str().into(),
                preview: preview.into(),
                detail: applog::format_entry_detail(e, en).into(),
            }
        })
        .collect();
    Rc::new(VecModel::from(items)).into()
}

fn sync_logs_ui(ui: &AppWindow, full_list: bool) {
    let on_log_page = ui.get_page() == 10;
    if on_log_page {
        applog::mark_errors_read();
    }
    if !on_log_page && !full_list {
        let counts = applog::counts();
        ui.set_log_total(counts.total as i32);
        ui.set_log_errors(counts.errors as i32);
        ui.set_log_warns(counts.warns as i32);
        ui.set_log_oks(counts.oks as i32);
        ui.set_log_infos(counts.infos as i32);
        ui.set_log_unread_errors(counts.unread_errors as i32);
        return;
    }
    let level_flt = ui.get_log_level_filter();
    let cat_flt = ui.get_log_category_filter();
    let query = ui.get_log_query().to_string();
    let (entries, counts) = applog::snapshot_filtered(level_flt, cat_flt, &query);
    ui.set_log_total(counts.total as i32);
    ui.set_log_errors(counts.errors as i32);
    ui.set_log_warns(counts.warns as i32);
    ui.set_log_oks(counts.oks as i32);
    ui.set_log_infos(counts.infos as i32);
    ui.set_log_unread_errors(if on_log_page {
        0
    } else {
        counts.unread_errors as i32
    });
    ui.set_logs(log_rows(&entries, metrics::is_english()));
}

fn main() -> Result<(), slint::PlatformError> {
    let portable = std::env::args_os().skip(1).any(|v| v == "--portable")
        || std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("portable.flag").exists()))
            .unwrap_or(false);
    store::set_portable(portable);
    if let Ok(log_dir) = store::logs_dir() {
        applog::init(log_dir);
    }
    applog::install_panic_hook();
    if std::env::args_os().skip(1).any(|v| v == "--profile-scan") {
        applog::info(
            applog::Category::App,
            Some("CLI"),
            format!(
                "Mode --profile-scan dimulai (v{}, portable={portable})",
                env!("CARGO_PKG_VERSION")
            ),
        );
        run_profile_scan();
        return Ok(());
    }
    let silent = std::env::args_os().skip(1).any(|v| v == "--tray");
    let after_update = std::env::args_os().skip(1).any(|v| v == "--after-update");
    // Claim single-instance guard BEFORE touching SQLite or scratch directories (f04_single).
    let Some(instance) = desktop::instance_with_retry(silent, after_update)
        .map_err(|e| slint::PlatformError::Other(e.to_string()))?
    else {
        return Ok(());
    };
    applog::info(
        applog::Category::App,
        Some("Startup"),
        format!(
            "GameSqueeze v{} dimulai (portable={portable}, tray={silent})",
            env!("CARGO_PKG_VERSION")
        ),
    );
    self_update::cleanup_old_binary();
    compact::cleanup_stale_scratch();
    if let Err(e) = store::load(None) {
        applog::error(
            applog::Category::Storage,
            Some("DB_INIT_ERR"),
            Some("SQLite"),
            format!("Gagal inisialisasi basis data: {e}"),
            None,
        );
    }
    let mut portable_moved = false;
    match store::connect() {
        Ok(db) => {
            let recovered = store::recover_interrupted(&db).unwrap_or(0);
            let cleaned = store::cleanup_corrupt_games(&db).unwrap_or(0);
            if cleaned > 0 {
                applog::info(
                    applog::Category::Storage,
                    Some("SQLite"),
                    format!("Membersihkan {cleaned} entri duplikat lama di tabel games"),
                );
            }
            if portable {
                let fp = store::machine_fingerprint();
                if store::verify_portable_machine(&db, &fp) == Ok(false) {
                    portable_moved = true;
                    applog::warn(
                        applog::Category::App,
                        Some("PORTABLE_MOVED"),
                        Some("Portable"),
                        "Mode portable dibuka di mesin baru: otorisasi jadwal direset",
                        None,
                    );
                }
            }
            applog::ok(
                applog::Category::Storage,
                Some("SQLite"),
                format!("Basis data siap (skema v6, WAL, job dipulihkan={recovered})"),
                None,
            );
        }
        Err(e) => {
            applog::error(
                applog::Category::Storage,
                Some("DB_CONN_ERR"),
                Some("SQLite"),
                format!("Gagal membuka koneksi basis data: {e}"),
                None,
            );
        }
    }
    let ui = AppWindow::new()?;
    ui.set_app_version(env!("CARGO_PKG_VERSION").into());
    let approved_sched: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    if let Ok(db) = store::connect() {
        let dismissed = store::bool_setting(&db, "tutorial_dismissed", false);
        if !dismissed && !silent {
            ui.set_tutorial_open(true);
            ui.set_tutorial_step(0);
        }
        *approved_sched.borrow_mut() = schedule::load_rule(&db).approved_games;
        let croots = store::custom_scan_roots(&db);
        ui.set_custom_folder_count(croots.len() as i32);
        let init_folders: Vec<CustomFolderRow> = croots
            .iter()
            .map(|r| CustomFolderRow {
                path: r.display().to_string().into(),
                label: r
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| r.display().to_string())
                    .into(),
                games_count: 0,
                skipped_count: 0,
            })
            .collect();
        ui.set_custom_folders(Rc::new(VecModel::from(init_folders)).into());
        ui.set_auto_scan_non_launcher(store::bool_setting(&db, "auto_scan_non_launcher", true));
    }
    if let Some(dir) = applog::current_dir() {
        ui.set_log_dir(dir.display().to_string().into());
    }
    sync_logs_ui(&ui, false);
    {
        let weak_log = ui.as_weak();
        applog::set_ui_notifier(move || {
            let _ = weak_log.upgrade_in_event_loop(|u| {
                applog::ack_ui_notify();
                sync_logs_ui(&u, false);
            });
        });
    }
    {
        let weak_log = ui.as_weak();
        ui.on_refresh_logs(move || {
            if let Some(u) = weak_log.upgrade() {
                sync_logs_ui(&u, true);
            }
        });
    }
    {
        let weak_log = ui.as_weak();
        ui.on_open_logs_folder(move || {
            let dir = applog::current_dir().or_else(|| store::logs_dir().ok());
            if let Some(p) = dir {
                let _ = std::fs::create_dir_all(&p);
                if let Err(e) = std::process::Command::new("explorer.exe").arg(&p).spawn() {
                    applog::error(
                        applog::Category::App,
                        Some("EXPLORER_ERR"),
                        Some("Log"),
                        format!("Gagal membuka folder log di Explorer: {e}"),
                        Some(p.display().to_string()),
                    );
                }
            } else if let Some(u) = weak_log.upgrade() {
                u.set_notice("Folder log tidak tersedia.".into());
            }
        });
    }
    {
        let weak_log = ui.as_weak();
        ui.on_export_logs(move |as_jsonl| {
            let Some(u) = weak_log.upgrade() else { return };
            let en = metrics::is_english();
            let default_name = if as_jsonl {
                "gamesqueeze-log.jsonl"
            } else {
                "gamesqueeze-log.log"
            };
            let Some(dest) = rfd::FileDialog::new()
                .set_title(if en {
                    if as_jsonl {
                        "Export logs as JSONL"
                    } else {
                        "Export logs as .log"
                    }
                } else if as_jsonl {
                    "Simpan log JSONL"
                } else {
                    "Simpan log (.log)"
                })
                .set_file_name(default_name)
                .save_file()
            else {
                return;
            };
            let (entries, _) = applog::snapshot_filtered(
                u.get_log_level_filter(),
                u.get_log_category_filter(),
                u.get_log_query().as_str(),
            );
            let content = if as_jsonl {
                applog::format_jsonl_export(&entries)
            } else {
                applog::format_plain_export(&entries)
            };
            match std::fs::write(&dest, content) {
                Ok(()) => {
                    applog::ok(
                        applog::Category::Storage,
                        Some("Export"),
                        format!(
                            "Berhasil mengekspor {} entri log ({})",
                            entries.len(),
                            if as_jsonl { "JSONL" } else { ".log" }
                        ),
                        Some(dest.display().to_string()),
                    );
                    u.set_notice(
                        if en {
                            format!("Logs exported to {}", dest.display())
                        } else {
                            format!("Log diekspor ke {}", dest.display())
                        }
                        .into(),
                    );
                }
                Err(e) => {
                    applog::error(
                        applog::Category::Storage,
                        Some("EXPORT_ERR"),
                        Some("Export"),
                        format!("Gagal mengekspor log: {e}"),
                        Some(dest.display().to_string()),
                    );
                    u.set_notice(
                        if en {
                            format!("Export failed: {e}")
                        } else {
                            format!("Ekspor gagal: {e}")
                        }
                        .into(),
                    );
                }
            }
        });
    }
    {
        let weak_log = ui.as_weak();
        ui.on_clear_logs(move || {
            applog::clear_session_view();
            if let Some(u) = weak_log.upgrade() {
                sync_logs_ui(&u, true);
                u.set_notice(
                    if metrics::is_english() {
                        "Session log view cleared (daily .log files on disk remain preserved)."
                    } else {
                        "Tampilan log sesi dibersihkan (file .log harian di disk tetap aman)."
                    }
                    .into(),
                );
            }
        });
    }
    {
        let weak_copy = ui.as_weak();
        ui.on_copy_detail(move |text| {
            let Some(u) = weak_copy.upgrade() else { return };
            let en = metrics::is_english();
            match applog::copy_to_clipboard(text.as_str()) {
                Ok(()) => u.set_notice(
                    if en {
                        "Log details copied to clipboard."
                    } else {
                        "Detail log disalin ke clipboard."
                    }
                    .into(),
                ),
                Err(e) => {
                    applog::error(
                        applog::Category::App,
                        Some("CLIPBOARD_ERR"),
                        Some("Clipboard"),
                        format!("Gagal menyalin ke clipboard: {e}"),
                        None,
                    );
                    u.set_notice(
                        if en {
                            format!("Copy failed: {e}")
                        } else {
                            format!("Gagal menyalin: {e}")
                        }
                        .into(),
                    );
                }
            }
        });
    }
    {
        let weak_cp = ui.as_weak();
        ui.on_copy_path(move |path_text| {
            let Some(u) = weak_cp.upgrade() else { return };
            let en = metrics::is_english();
            match applog::copy_to_clipboard(path_text.as_str()) {
                Ok(()) => u.set_notice(
                    if en {
                        "Folder path copied to clipboard."
                    } else {
                        "Path folder disalin ke clipboard."
                    }
                    .into(),
                ),
                Err(e) => u.set_notice(
                    if en {
                        format!("Copy failed: {e}")
                    } else {
                        format!("Gagal menyalin: {e}")
                    }
                    .into(),
                ),
            }
        });
    }
    if portable_moved {
        ui.set_notice(
            "Mode portable dibuka di mesin baru: otorisasi jadwal direset untuk validasi ulang."
                .into(),
        );
    }
    let worker = Rc::new(worker::Worker::spawn());
    let data = Rc::new(RefCell::new(Vec::<Game>::new()));
    let icon_cache: Rc<RefCell<std::collections::HashMap<String, slint::Image>>> =
        Rc::new(RefCell::new(std::collections::HashMap::new()));
    let live_queue = queue::LiveQueue::new();
    let live_worker_running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stats = Rc::new(RefCell::new(monitor::Live::default()));
    let weak = ui.as_weak();
    wire_commands(&ui, data.clone());
    let cache = data.clone();
    let icons_filter = icon_cache.clone();
    let lq_filter = live_queue.clone();
    let sched_filter = approved_sched.clone();
    let worker_trend = worker.clone();
    let last_trend_scope: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let trend_scope_filter = last_trend_scope.clone();
    ui.on_filter(move |q, scope| {
        if let Some(u) = weak.upgrade() {
            let live_snap = lq_filter.snapshot();
            render(
                &u,
                &cache.borrow(),
                &q,
                &scope,
                &icons_filter.borrow(),
                &live_snap,
                &sched_filter.borrow(),
            );
            if u.get_page() == 0 || u.get_page() == 1 {
                let s = scope.to_string();
                let changed = trend_scope_filter.borrow().as_deref() != Some(s.as_str());
                if changed {
                    *trend_scope_filter.borrow_mut() = Some(s.clone());
                    refresh_trends_async(&worker_trend, u.as_weak(), s);
                }
            }
        }
    });
    {
        let weak_insp = ui.as_weak();
        let data_insp = data.clone();
        let icons_insp = icon_cache.clone();
        let lq_insp = live_queue.clone();
        ui.on_inspect_game(move |key| {
            let Some(u) = weak_insp.upgrade() else { return };
            let en = metrics::is_english();
            let live_snap = lq_insp.snapshot();
            let guard = data_insp.borrow();
            if let Some(g) = guard
                .iter()
                .find(|g| g.path.to_string_lossy().as_ref() == key.as_str())
            {
                u.set_game_detail(build_game_detail(g, &icons_insp.borrow(), &live_snap, en));
            } else {
                u.set_game_detail(GameDetail::default());
            }
        });
    }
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
    let analyze_gen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let pending_rescan = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (tx, rx) = std::sync::mpsc::channel::<UiMsg>();
    // Load cached snapshot lazily on first reveal so --tray does zero DB/model work until opened (b10_refresh & f06_hidden)
    {
        let cache_tx = tx.clone();
        let cache_weak = ui.as_weak();
        let worker_cache = worker.clone();
        ui.on_load_cache(move || {
            let tx = cache_tx.clone();
            let weak = cache_weak.clone();
            worker_cache.send(move |db| {
                if let Some(conn) = db {
                    let (cached, _) = store::load_cached_snapshot(conn);
                    let cached_icons = if cached.is_empty() {
                        Vec::new()
                    } else {
                        store::load_cached_icons(conn)
                    };
                    if !cached.is_empty()
                        && tx
                            .send(UiMsg::Cached {
                                games: cached,
                                icons: cached_icons,
                            })
                            .is_ok()
                    {
                        let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
                    }
                }
            });
        });
    }
    let analysis_tx = tx.clone();
    let ui_msg_tx = tx.clone();
    let scan_gen_for_scan = scan_gen.clone();
    let worker_scan = worker.clone();
    let scan = Rc::new(move |added: Option<PathBuf>| {
        let Some(u) = weak.upgrade() else { return };
        if u.get_scanning() || u.get_running() || u.get_busy() {
            if added.is_some() || u.get_running() || u.get_busy() {
                u.set_notice(
                    if metrics::is_english() {
                        "Wait for the active operation to finish before scanning."
                    } else {
                        "Tunggu proses aktif selesai sebelum memindai ulang."
                    }
                    .into(),
                );
            }
            return;
        }
        if added.is_some() && (u.get_palette_open() || u.get_drawer_open()) {
            return;
        }

        worker_scan.cancel_idle_analysis();
        let gen_id = scan_gen_for_scan.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        let active_method = compact::MODES
            .get(u.get_method() as usize)
            .copied()
            .unwrap_or("LZX");
        u.set_scanning(true);
        u.set_scan_fraction(0.08);
        u.set_analyzing(false);
        u.set_notice("".into());
        u.set_scan_progress(
            if metrics::is_english() {
                "Scanning library…"
            } else {
                "Memindai library…"
            }
            .into(),
        );
        let tx = tx.clone();
        let weak = u.as_weak();
        worker_scan.send(move |worker_db| {
            let en = metrics::is_english();
            let scan_ctx = discovery::ScanContext::new();
            let mut entries = discovery::discover_with_context(&scan_ctx);
            // Include Auto-Scan Non-Launcher + Custom Scan Roots + Non-Steam Classifier results
            if let Some(db) = worker_db.as_ref() {
                let croots = store::custom_scan_roots(db);
                let strict = store::bool_setting(db, "detect_strict", false);
                let auto_nl = store::bool_setting(db, "auto_scan_non_launcher", true);
                let forced = store::forced_games(db);
                let ignored = store::ignored_folders(db);

                let mut known_keys: std::collections::HashSet<String> = entries
                    .iter()
                    .map(|g| discovery::norm_path_key(&g.path))
                    .collect();
                let mut known_canon_paths: Vec<PathBuf> = entries
                    .iter()
                    .filter_map(|g| g.path.canonicalize().ok())
                    .collect();

                let mut all_reports: Vec<(bool, game_detect::CustomScanReport)> = Vec::new();
                if auto_nl {
                    let (nl_games, nl_reports) = discovery::discover_non_launcher_with_context(
                        &scan_ctx,
                        strict,
                        &forced,
                        &ignored,
                        &known_keys,
                    );
                    for g in nl_games {
                        let k = discovery::norm_path_key(&g.path);
                        let cpath = g.path.canonicalize().unwrap_or_else(|_| g.path.clone());
                        let overlaps_existing = known_canon_paths
                            .iter()
                            .any(|p| p != &cpath && (p.starts_with(&cpath) || cpath.starts_with(p)));
                        if !overlaps_existing && known_keys.insert(k) {
                            known_canon_paths.push(cpath);
                            entries.push(g);
                        }
                    }
                    for rep in nl_reports {
                        all_reports.push((false, rep));
                    }
                }

                let (custom_games, custom_reports) =
                    discovery::discover_custom_roots(&croots, strict, &forced, &ignored);
                for g in custom_games {
                    let k = discovery::norm_path_key(&g.path);
                    let cpath = g.path.canonicalize().unwrap_or_else(|_| g.path.clone());
                    let overlaps_existing = known_canon_paths
                        .iter()
                        .any(|p| p != &cpath && (p.starts_with(&cpath) || cpath.starts_with(p)));
                    if !overlaps_existing && known_keys.insert(k) {
                        known_canon_paths.push(cpath);
                        entries.push(g);
                    }
                }
                for rep in custom_reports {
                    all_reports.push((true, rep));
                }

                // Build plain Send tuples first (Slint structs with SharedString are Send, VecModel is not)
                let folder_rows: Vec<CustomFolderRow> = all_reports
                    .iter()
                    .map(|(removable, rep)| CustomFolderRow {
                        path: rep.root.display().to_string().into(),
                        // Non-empty label enables the 'Hapus' button only for user-added custom roots
                        label: if *removable {
                            rep.root
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| rep.root.display().to_string())
                        } else {
                            String::new()
                        }
                        .into(),
                        games_count: rep.games.len() as i32,
                        skipped_count: (rep.review.len() + rep.skipped.len()) as i32,
                    })
                    .collect();
                let mut seen_det = std::collections::HashSet::new();
                let mut det_rows: Vec<DetectItemRow> = Vec::new();
                let mut review_total = 0i32;
                for (_, rep) in &all_reports {
                    for c in rep.games.iter().chain(&rep.review).chain(&rep.skipped) {
                        let dk = discovery::norm_path_key(&c.path);
                        if !seen_det.insert(dk) {
                            continue;
                        }
                        if c.verdict == game_detect::Verdict::NeedsReview {
                            review_total += 1;
                        }
                        let (kind_loc, reason) = game_detect::localize_classification(c, en);
                        det_rows.push(DetectItemRow {
                            path: c.path.display().to_string().into(),
                            name: c.name.as_str().into(),
                            kind: kind_loc.into(),
                            engine: c.engine.as_str().into(),
                            platform: c.platform.as_str().into(),
                            size_label: if c.approx_bytes > 0 {
                                iec(u128::from(c.approx_bytes)).into()
                            } else {
                                "".into()
                            },
                            reason: reason.into(),
                            is_game: c.verdict == game_detect::Verdict::Game,
                            needs_review: c.verdict == game_detect::Verdict::NeedsReview,
                        });
                    }
                }
                let fcount = croots.len() as i32;
                let _ = weak.upgrade_in_event_loop(move |u| {
                    u.set_custom_folder_count(fcount);
                    u.set_review_count(review_total);
                    u.set_custom_folders(Rc::new(VecModel::from(folder_rows)).into());
                    u.set_detect_items(Rc::new(VecModel::from(det_rows)).into());
                });
            }
            let mut notice = String::new();
            let added = if let Some(path) = added {
                let manual_list = worker_db
                    .as_mut()
                    .map(|c| store::manual_folders(c, None))
                    .unwrap_or_else(|| store::load(None));
                let known = manual_list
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
                            u.set_scanning(false);
                            u.set_scan_fraction(0.0);
                            u.set_scan_progress("".into());
                            u.set_notice(reason.into());
                        });
                        return;
                    }
                }
            } else {
                None
            };
            let paths = worker_db
                .as_mut()
                .map(|c| store::manual_folders(c, added.as_deref()))
                .unwrap_or_else(|| store::load(added.as_deref()))
                .unwrap_or_else(|e| {
                    notice = if en {
                        format!("Manual folder not saved: {e}")
                    } else {
                        format!("Folder manual tidak tersimpan: {e}")
                    };
                    added.into_iter().collect()
                });
            for path in paths {
                if let Some(name) = path.file_name() {
                    entries.push(discovery::DiscoveredGame {
                        path: path.clone(),
                        title: name.to_string_lossy().into_owned(),
                        platform: detect_manual_platform(&path),
                        app_id: String::new(),
                        build: None,
                        launch_exe: None,
                        engine_hint: String::new(),
                    });
                }
            }
            if let Some(db) = worker_db.as_ref() {
                if let Ok((has_any, days)) = store::trend_for_drive(db, None) {
                    let _ = weak.upgrade_in_event_loop(move |u| apply_trends_ui(&u, has_any, &days));
                }
                if let Ok(history) = store::history(db) {
                    let _ = weak.upgrade_in_event_loop(move |u| apply_history_ui(&u, history));
                }
            }
            let excluded = worker_db
                .as_ref()
                .map(engine::effective_exclusions)
                .unwrap_or_default();
            let ds_sources = direct_storage::bundled_sources();

            // Canonicalize & deduplicate physical roots before walking so Steam+Manual aliases
            // pointing to the same folder are walked only once.
            let mut unique_groups: Vec<(PathBuf, Vec<discovery::DiscoveredGame>)> = Vec::new();
            let mut key_to_idx: std::collections::HashMap<String, usize> =
                std::collections::HashMap::new();
            for entry in entries {
                if entry.path.file_name().is_none() || !entry.path.is_absolute() {
                    continue;
                }
                let Ok(canon) = entry.path.canonicalize() else {
                    continue;
                };
                let norm = canon.to_string_lossy().to_lowercase();
                if let Some(&idx) = key_to_idx.get(&norm) {
                    unique_groups[idx].1.push(entry);
                } else {
                    let idx = unique_groups.len();
                    key_to_idx.insert(norm, idx);
                    unique_groups.push((canon, vec![entry]));
                }
            }

            // Physical-disk-aware parallel NTFS inspection:
            // - Strictly 1 worker per physical HDD (eliminates seek thrashing)
            // - Up to 4 workers per SSD + intra-game subtree parallelism for large SSD games
            // - Persistent wof_cache hit = 0 syscalls on already-compressed games
            // - Progressive per-game streaming to UI so fast SSD games appear immediately
            let scan_started = std::time::Instant::now();
            let total_unique = unique_groups.len();
            applog::info(
                applog::Category::Scan,
                Some("Library"),
                format!("Pemindaian dimulai ({total_unique} instalasi unik, metode {active_method})"),
            );
            let all_wof_cache = worker_db
                .as_ref()
                .map(store::load_all_wof_cache)
                .unwrap_or_default();
            let all_wof_skipped = worker_db
                .as_ref()
                .map(store::load_all_wof_skipped)
                .unwrap_or_default();
            let all_last_methods = worker_db
                .as_ref()
                .map(store::load_all_last_methods)
                .unwrap_or_default();
            let drives: Vec<String> = unique_groups
                .iter()
                .map(|(p, _)| drive_letter_of(p))
                .collect();
            let topos = resolve_topologies(&drives);
            let validator = engine::ScanRootValidator::new();

            if total_unique > 0 {
                let first_title = unique_groups[0]
                    .1
                    .first()
                    .map(|e| e.title.as_str())
                    .unwrap_or_default();
                let init_label = if en {
                    format!("Scanning 0/{total_unique} · {first_title}…")
                } else {
                    format!("Memindai 0/{total_unique} · {first_title}…")
                };
                let _ = weak.upgrade_in_event_loop(move |u| u.set_scan_progress(init_label.into()));
            }

            let mut games: Vec<Game> = Vec::with_capacity(total_unique);
            let mut wof_deltas: Vec<(String, store::WofCacheDelta)> = Vec::new();
            let mut wof_skipped_deltas: Vec<(String, store::WofSkippedDelta)> = Vec::new();
            let mut scan_stats = catalog::WalkStats::default();
            {
                use std::collections::HashMap;
                use std::sync::{Condvar, Mutex, mpsc};
                struct WorkState {
                    queue: std::collections::VecDeque<usize>,
                    active_per_disk: HashMap<String, usize>,
                    remaining_per_disk: HashMap<String, usize>,
                }
                let mut remaining_per_disk: HashMap<String, usize> = HashMap::new();
                for t in &topos {
                    *remaining_per_disk.entry(t.disk_key.clone()).or_default() += 1;
                }
                let workers = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
                    .clamp(2, 8)
                    .min(total_unique.max(1));
                let state = Mutex::new(WorkState {
                    queue: interleave_by_disk(&topos),
                    active_per_disk: HashMap::new(),
                    remaining_per_disk,
                });
                let cv = Condvar::new();
                let (done_tx, done_rx) = mpsc::channel::<(usize, catalog::InspectOutcome)>();
                let groups_ref = &unique_groups;
                let topos_ref = &topos;
                let excluded_ref = &excluded;
                let validator_ref = &validator;
                let wof_cache_ref = &all_wof_cache;
                let wof_skipped_ref = &all_wof_skipped;
                let last_methods_ref = &all_last_methods;
                let state_ref = &state;
                let cv_ref = &cv;

                std::thread::scope(|scope| {
                    for _ in 0..workers {
                        let tx_w = done_tx.clone();
                        scope.spawn(move || {
                            loop {
                                let (idx, disk_key, is_hdd, intra_threads) = {
                                    let mut st = lock_unpoison(state_ref);
                                    loop {
                                        if st.queue.is_empty() {
                                            return;
                                        }
                                        let pick = st.queue.iter().position(|&i| {
                                            let t = &topos_ref[i];
                                            let cap = if t.is_hdd { 1 } else { 4 };
                                            st.active_per_disk
                                                .get(&t.disk_key)
                                                .copied()
                                                .unwrap_or(0)
                                                < cap
                                        });
                                        if let Some(pos) = pick {
                                            let i = st.queue.remove(pos).unwrap();
                                            let t = &topos_ref[i];
                                            *st.active_per_disk
                                                .entry(t.disk_key.clone())
                                                .or_default() += 1;
                                            let rem = st
                                                .remaining_per_disk
                                                .get(&t.disk_key)
                                                .copied()
                                                .unwrap_or(1);
                                            let intra = if t.is_hdd {
                                                1
                                            } else if rem <= 2 {
                                                4
                                            } else if rem <= 4 {
                                                2
                                            } else {
                                                1
                                            };
                                            break (i, t.disk_key.clone(), t.is_hdd, intra);
                                        }
                                        st = wait_unpoison(cv_ref, st);
                                    }
                                };

                                let canon = &groups_ref[idx].0;
                                let gid = catalog::dir_volume_and_id(canon).map(|(_, id)| id);
                                let gcache = gid.as_deref().and_then(|id| wof_cache_ref.get(id));
                                let gskipped =
                                    gid.as_deref().and_then(|id| wof_skipped_ref.get(id));
                                let skip_m = gid
                                    .as_deref()
                                    .and_then(|id| last_methods_ref.get(id).copied())
                                    .unwrap_or(active_method);
                                let outcome = catalog::inspect_with_cache(
                                    canon,
                                    excluded_ref,
                                    Some(validator_ref),
                                    gcache,
                                    gskipped,
                                    skip_m,
                                    is_hdd,
                                    intra_threads,
                                    None,
                                );
                                {
                                    let mut st = lock_unpoison(state_ref);
                                    if let Some(cnt) = st.active_per_disk.get_mut(&disk_key) {
                                        *cnt = cnt.saturating_sub(1);
                                    }
                                    if let Some(rem) = st.remaining_per_disk.get_mut(&disk_key) {
                                        *rem = rem.saturating_sub(1);
                                    }
                                    cv_ref.notify_all();
                                }
                                let _ = tx_w.send((idx, outcome));
                            }
                        });
                    }
                    drop(done_tx);

                    let mut done_now = 0usize;
                    let mut last_ui =
                        std::time::Instant::now() - std::time::Duration::from_millis(250);
                    let mut last_partial =
                        std::time::Instant::now() - std::time::Duration::from_millis(250);
                    while let Ok((idx, outcome)) = done_rx.recv() {
                        done_now += 1;
                        scan_stats.dirs += outcome.stats.dirs;
                        scan_stats.files += outcome.stats.files;
                        scan_stats.wof_cache_hits += outcome.stats.wof_cache_hits;
                        scan_stats.wof_cache_misses += outcome.stats.wof_cache_misses;
                        let mut base_game = outcome.game;
                        if let Some(db) = worker_db.as_ref()
                            && let Ok((managed, restore)) =
                                engine::managed_from_walk(db, &base_game.id, &base_game.wof_files)
                        {
                            base_game.managed = managed;
                            base_game.restore = restore;
                        }
                        base_game.wof_files.clear();
                        if !outcome.wof_delta.upserts.is_empty()
                            || !outcome.wof_delta.stale_fids.is_empty()
                        {
                            wof_deltas.push((base_game.id.clone(), outcome.wof_delta));
                        }
                        if !outcome.wof_skipped_delta.upserts.is_empty()
                            || !outcome.wof_skipped_delta.stale_fids.is_empty()
                        {
                            wof_skipped_deltas
                                .push((base_game.id.clone(), outcome.wof_skipped_delta));
                        }
                        let mut title_for_ui = String::new();
                        for entry in &unique_groups[idx].1 {
                            if title_for_ui.is_empty() {
                                title_for_ui = entry.title.clone();
                            }
                            let mut g = base_game.clone();
                            let doc = direct_storage::match_source(
                                ds_sources,
                                &entry.platform,
                                (!entry.app_id.is_empty()).then_some(entry.app_id.as_str()),
                                entry.build.as_deref(),
                            );
                            g.ds =
                                direct_storage::classify(g.hints.clone(), doc, !g.incomplete, None);
                            if let Some(db) = worker_db.as_ref() {
                                if let Ok(info) = updates::detect(
                                    db,
                                    &g.id,
                                    entry.build.as_deref(),
                                    g.candidates,
                                ) {
                                    g.update_info = info;
                                }
                                g.recent_jobs = store::recent_game_jobs(db, &g.id, 3);
                            }
                            g.title = entry.title.clone();
                            g.platform = entry.platform.clone();
                            g.app_id = (!entry.app_id.is_empty()).then_some(entry.app_id.clone());
                            g.build = entry.build.clone();
                            if g.launch_exe.is_none() {
                                g.launch_exe = entry.launch_exe.clone();
                            }
                            if g.engine_hint.is_empty() && !entry.engine_hint.is_empty() {
                                g.engine_hint = entry.engine_hint.clone();
                            }
                            if g.ready_ignoring_ds()
                                && !g.id.is_empty()
                                && let Some(db) = worker_db.as_ref()
                            {
                                let fp = estimate::fingerprint(&g.candidate_list);
                                match estimate::load_cache_status(db, &g.id, &fp, active_method) {
                                    Ok(estimate::CacheLookup::Hit(cached)) => {
                                        g.covered = cached.covered;
                                        g.estimate = Some(cached.potential);
                                        g.estimate_checked = true;
                                    }
                                    Ok(estimate::CacheLookup::Unmeasurable) => {
                                        g.estimate_checked = true;
                                    }
                                    _ => (),
                                }
                            }
                            catalog::merge_alias(&mut games, g);
                        }

                        if done_now == total_unique || last_ui.elapsed().as_millis() >= 100 {
                            last_ui = std::time::Instant::now();
                            let frac = done_now as f32 / total_unique.max(1) as f32;
                            let label = if en {
                                format!("Scanning {done_now}/{total_unique} · {title_for_ui}…")
                            } else {
                                format!("Memindai {done_now}/{total_unique} · {title_for_ui}…")
                            };
                            let _ = weak.upgrade_in_event_loop(move |u| {
                                u.set_scan_fraction(frac);
                                u.set_scan_progress(label.into());
                            });
                        }

                        if done_now < total_unique && last_partial.elapsed().as_millis() >= 200 {
                            last_partial = std::time::Instant::now();
                            let mut snap = games.clone();
                            snap.sort_by_key(|g| std::cmp::Reverse(g.size));
                            if tx
                                .send(UiMsg::ScanPartial {
                                    gen_id,
                                    games: snap,
                                })
                                .is_ok()
                            {
                                let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
                            }
                        }
                    }
                });
            }
            if let Some(db) = worker_db.as_mut() {
                let active_ids: std::collections::HashSet<String> =
                    games.iter().map(|g| g.id.clone()).collect();
                let alert_opt_in = db
                    .query_row(
                        "SELECT value='1' FROM settings WHERE key='notify_done'",
                        [],
                        |r| r.get::<_, bool>(0),
                    )
                    .unwrap_or(false);
                match store::save_scan_batch(
                    db,
                    &games,
                    &wof_deltas,
                    &wof_skipped_deltas,
                    gen_id as i64,
                    alert_opt_in,
                ) {
                    Ok(Some(alert_title)) => {
                        applog::info(
                            applog::Category::Scan,
                            Some(&alert_title),
                            "Perubahan berkas lokal terdeteksi setelah kompresi",
                        );
                        if notice.is_empty() {
                            notice = if en {
                                format!("Local file changes detected in {alert_title}.")
                            } else {
                                format!("Perubahan lokal terdeteksi pada {alert_title}.")
                            };
                        }
                    }
                    Ok(None) => (),
                    Err(e) => applog::error(
                        applog::Category::Storage,
                        Some("DB_SAVE_ERR"),
                        Some("Scan"),
                        format!("Gagal menyimpan hasil pemindaian ke basis data: {e}"),
                        None,
                    ),
                }
                let _ = store::prune_stale_undiscovered_games(db, &active_ids);
                let mut offline = store::cached_offline_games(db, &active_ids);
                for g in &mut offline {
                    if let Ok(Some((complete, checked_at, files))) =
                        direct_storage::load_evidence(db, &g.id)
                    {
                        g.hints = files.clone();
                        g.ds = direct_storage::classify(files, None, complete, Some(checked_at));
                    }
                }
                if !offline.is_empty() {
                    let titles: Vec<&str> = offline.iter().map(|g| g.title.as_str()).collect();
                    applog::warn(
                        applog::Category::Scan,
                        Some("DRIVE_OFFLINE"),
                        Some("Library"),
                        format!(
                            "{} instalasi berada di drive offline dan dikeluarkan dari total aktif",
                            offline.len()
                        ),
                        Some(titles.join(", ")),
                    );
                }
                if !offline.is_empty() && notice.is_empty() {
                    notice = if en {
                        format!(
                            "{} installation(s) on offline drives excluded from active totals.",
                            offline.len()
                        )
                    } else {
                        format!(
                            "{} instalasi berada di drive offline dan dikeluarkan dari total aktif.",
                            offline.len()
                        )
                    };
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
                let en = metrics::is_english();
                u.set_volumes(rows(
                    volumes
                        .into_iter()
                        .map(|(drive, values)| {
                            let mut row = Row {
                                name: drive.into(),
                                meta: if en {
                                    "Capacity unavailable"
                                } else {
                                    "Kapasitas tidak tersedia"
                                }
                                .into(),
                                ..Default::default()
                            };
                            if let Some((total, avail, total_free)) = values {
                                row.ratio = (total - total_free) as f32 / total as f32;
                                row.meta = if avail < total_free {
                                    if en {
                                        format!(
                                            "{} free · Available to you {} of {}",
                                            iec(total_free.into()),
                                            iec(avail.into()),
                                            iec(total.into())
                                        )
                                    } else {
                                        format!(
                                            "{} bebas · Tersedia untuk Anda {} dari {}",
                                            iec(total_free.into()),
                                            iec(avail.into()),
                                            iec(total.into())
                                        )
                                    }
                                } else if en {
                                    format!("{} available of {}", iec(avail.into()), iec(total.into()))
                                } else {
                                    format!("{} tersedia dari {}", iec(avail.into()), iec(total.into()))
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
                    g.block_reason = Some(
                        if en {
                            "Overlapping folder"
                        } else {
                            "Folder tumpang tindih"
                        }
                        .into(),
                    );
                    applog::warn(
                        applog::Category::Scan,
                        Some("ROOT_OVERLAP"),
                        Some(&g.title),
                        "Folder game tumpang tindih dengan instalasi lain, dikeluarkan dari total",
                        Some(g.path.display().to_string()),
                    );
                    g.platform.push_str(if en {
                        " · Overlapping folder, excluded"
                    } else {
                        " · Folder tumpang tindih, tidak dihitung"
                    });
                } else if g.incomplete && !g.issues.is_empty() {
                    let extra = g.issue_count.saturating_sub(g.issues.len());
                    let detail = if extra > 0 {
                        format!("{}\n… dan {extra} item lainnya", g.issues.join("\n"))
                    } else {
                        g.issues.join("\n")
                    };
                    applog::warn(
                        applog::Category::Scan,
                        Some("SCAN_PARTIAL"),
                        Some(&g.title),
                        format!(
                            "Pemindaian parsial: {} folder/berkas tidak terukur atau dilewati",
                            g.issue_count
                        ),
                        Some(detail),
                    );
                }
            }
            games.sort_by_key(|g| std::cmp::Reverse(g.size));
            let scan_ms = scan_started.elapsed().as_millis();
            applog::ok(
                applog::Category::Scan,
                Some("Library"),
                format!(
                    "Pemindaian selesai dalam {scan_ms} ms ({} game, {} berkas, {} folder)",
                    games.len(),
                    scan_stats.files,
                    scan_stats.dirs
                ),
                Some(format!(
                    "wof_cache_hits={} · wof_cache_misses={} · parsial={}",
                    scan_stats.wof_cache_hits,
                    scan_stats.wof_cache_misses,
                    games.iter().filter(|g| g.incomplete).count()
                )),
            );
            if games.iter().any(|g| g.incomplete) && notice.is_empty() {
                notice = if en {
                    "* Some files could not be measured. Totals cover readable data only.".into()
                } else {
                    "* Sebagian file tidak terukur. Total hanya mencakup data yang terbaca.".into()
                };
            }
            if tx
                .send(UiMsg::ScanComplete {
                    gen_id,
                    games,
                    notice,
                })
                .is_ok()
            {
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
    let scan_gen_for_analyze = scan_gen.clone();
    let ana_gen_for_analyze = analyze_gen.clone();
    ui.on_analyze(move || {
        let Some(u) = w.upgrade() else { return };
        if u.get_busy() || u.get_analyzing() || u.get_running() {
            return;
        }
        if let Some(reason) = estimate::idle_deferred() {
            applog::warn(
                applog::Category::Analyze,
                Some("ANALYZE_DEFERRED"),
                Some("Analisis"),
                reason,
                None,
            );
            u.set_notice(reason.into());
            return;
        }
        let method = compact::MODES
            .get(u.get_method() as usize)
            .copied()
            .unwrap_or("LZX");
        let expected_gen = scan_gen_for_analyze.load(std::sync::atomic::Ordering::Acquire);
        let expected_ana_gen = ana_gen_for_analyze.load(std::sync::atomic::Ordering::Acquire);
        struct AnalyzeTarget {
            gid: String,
            title: String,
            root: PathBuf,
            drive: String,
            cands: std::sync::Arc<Vec<estimate::Candidate>>,
        }
        struct UncachedTarget {
            target: AnalyzeTarget,
            fp: String,
        }
        let targets: Vec<AnalyzeTarget> = analysis
            .borrow()
            .iter()
            .filter(|g| {
                g.ready_ignoring_ds()
                    && !g.id.is_empty()
                    && estimate::has_sampleable_candidate(&g.candidate_list)
            })
            .map(|g| AnalyzeTarget {
                gid: g.id.clone(),
                title: g.title.clone(),
                root: g.path.clone(),
                drive: g.drive.clone(),
                cands: g.candidate_list.clone(),
            })
            .collect();
        if targets.is_empty() {
            return;
        }
        u.set_analyzing(true);
        let gen_ref = scan_gen_for_analyze.clone();
        let ana_gen_ref = ana_gen_for_analyze.clone();
        let tx = analysis_tx.clone();
        let weak = u.as_weak();
        let cancel = cancel_for_analyze.clone();
        cancel.store(false, std::sync::atomic::Ordering::Release);
        worker_analyze.send(move |worker_db| {
            let ana_started = std::time::Instant::now();
            let en = metrics::is_english();
            let mut cached_deltas: Vec<(String, estimate::EstimateResult)> = Vec::new();
            let mut uncached: Vec<UncachedTarget> = Vec::new();

            // Pass 1: instant SQLite cache lookup keyed by true `game.id` (vol:hi:lo)
            for target in targets {
                if cancel.load(std::sync::atomic::Ordering::Acquire)
                    || ana_gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected_ana_gen
                {
                    let _ = weak.upgrade_in_event_loop(|u| {
                        u.set_analyzing(false);
                        u.set_scan_progress("".into());
                    });
                    return;
                }
                let fp = estimate::fingerprint(&target.cands);
                if let Some(db) = worker_db.as_ref() {
                    match estimate::load_cache_status(db, &target.gid, &fp, method) {
                        Ok(estimate::CacheLookup::Hit(cached)) => {
                            cached_deltas.push((target.gid, cached));
                            continue;
                        }
                        Ok(estimate::CacheLookup::Unmeasurable) => {
                            continue;
                        }
                        _ => (),
                    }
                }
                uncached.push(UncachedTarget { target, fp });
            }

            // Publish cache hits immediately as lightweight delta
            if !cached_deltas.is_empty()
                && !uncached.is_empty()
                && !cancel.load(std::sync::atomic::Ordering::Acquire)
                && gen_ref.load(std::sync::atomic::Ordering::Acquire) == expected_gen
                && ana_gen_ref.load(std::sync::atomic::Ordering::Acquire) == expected_ana_gen
                && tx
                    .send(UiMsg::AnalyzeDelta {
                        expected_gen,
                        expected_ana_gen,
                        updates: std::mem::take(&mut cached_deltas),
                    })
                    .is_ok()
            {
                let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
            }

            // Pass 2: physical-disk-aware parallel estimation across uncached games (256 KiB slices)
            let total_uncached = uncached.len();
            let mut computed_db: Vec<(String, String, Option<estimate::EstimateResult>)> = Vec::new();
            let mut pending_ui: Vec<(String, estimate::EstimateResult)> = cached_deltas;

            if total_uncached > 0 {
                use std::collections::HashMap;
                use std::sync::{Condvar, Mutex, mpsc};
                let drives: Vec<String> =
                    uncached.iter().map(|x| x.target.drive.clone()).collect();
                let topos = resolve_topologies(&drives);
                struct AnaState {
                    queue: std::collections::VecDeque<usize>,
                    active_per_disk: HashMap<String, usize>,
                }
                let workers = std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
                    .clamp(2, 6)
                    .min(total_uncached);
                let state = Mutex::new(AnaState {
                    queue: interleave_by_disk(&topos),
                    active_per_disk: HashMap::new(),
                });
                let cv = Condvar::new();
                let (done_tx, done_rx) =
                    mpsc::channel::<(String, String, String, Option<estimate::EstimateResult>)>();
                let unc_ref = &uncached;
                let topos_ref = &topos;
                let state_ref = &state;
                let cv_ref = &cv;
                let cancel_ref = &cancel;
                let gen_ref_inner = &gen_ref;
                let ana_gen_inner = &ana_gen_ref;

                if let Some(first_title) = uncached.first().map(|x| x.target.title.clone()) {
                    let init = if en {
                        format!("Analyzing 0/{total_uncached} · {first_title}…")
                    } else {
                        format!("Analisis 0/{total_uncached} · {first_title}…")
                    };
                    let _ = weak.upgrade_in_event_loop(move |u| u.set_scan_progress(init.into()));
                }

                std::thread::scope(|scope| {
                    for _ in 0..workers {
                        let tx_w = done_tx.clone();
                        scope.spawn(move || {
                            let Ok(scratch) = compact::scratch_dir() else {
                                return;
                            };
                            loop {
                                let (idx, disk_key, is_hdd) = {
                                    let mut st = lock_unpoison(state_ref);
                                    loop {
                                        if cancel_ref.load(std::sync::atomic::Ordering::Acquire)
                                            || gen_ref_inner
                                                .load(std::sync::atomic::Ordering::Acquire)
                                                != expected_gen
                                            || ana_gen_inner
                                                .load(std::sync::atomic::Ordering::Acquire)
                                                != expected_ana_gen
                                            || st.queue.is_empty()
                                        {
                                            let _ = scratch.close();
                                            return;
                                        }
                                        let pick = st.queue.iter().position(|&i| {
                                            let t = &topos_ref[i];
                                            let cap = if t.is_hdd { 1 } else { 4 };
                                            st.active_per_disk
                                                .get(&t.disk_key)
                                                .copied()
                                                .unwrap_or(0)
                                                < cap
                                        });
                                        if let Some(pos) = pick {
                                            let i = st.queue.remove(pos).unwrap();
                                            let t = &topos_ref[i];
                                            *st.active_per_disk
                                                .entry(t.disk_key.clone())
                                                .or_default() += 1;
                                            break (i, t.disk_key.clone(), t.is_hdd);
                                        }
                                        st = wait_unpoison(cv_ref, st);
                                    }
                                };
                                let item = &unc_ref[idx];
                                let max_samples = if is_hdd { 6 } else { 12 };
                                let res = estimate::analyze_candidates_in_dir(
                                    &item.target.root,
                                    &item.target.cands,
                                    method,
                                    max_samples,
                                    cancel_ref,
                                    scratch.path(),
                                );
                                {
                                    let mut st = lock_unpoison(state_ref);
                                    if let Some(cnt) = st.active_per_disk.get_mut(&disk_key) {
                                        *cnt = cnt.saturating_sub(1);
                                    }
                                    cv_ref.notify_all();
                                }
                                let _ = tx_w.send((
                                    item.target.gid.clone(),
                                    item.target.title.clone(),
                                    item.fp.clone(),
                                    res,
                                ));
                            }
                        });
                    }
                    drop(done_tx);

                    let mut done_now = 0usize;
                    let mut last_ui =
                        std::time::Instant::now() - std::time::Duration::from_millis(200);
                    let mut last_delta =
                        std::time::Instant::now() - std::time::Duration::from_millis(200);
                    while let Ok((gid, title, fp, res)) = done_rx.recv() {
                        done_now += 1;
                        if let Some(r) = res {
                            pending_ui.push((gid.clone(), r));
                            computed_db.push((gid, fp, Some(r)));
                        } else if !cancel.load(std::sync::atomic::Ordering::Acquire) {
                            computed_db.push((gid, fp, None));
                        }
                        if done_now == total_uncached || last_ui.elapsed().as_millis() >= 100 {
                            last_ui = std::time::Instant::now();
                            let prog = if en {
                                format!("Analyzing {done_now}/{total_uncached} · {title}…")
                            } else {
                                format!("Analisis {done_now}/{total_uncached} · {title}…")
                            };
                            let _ = weak
                                .upgrade_in_event_loop(move |u| u.set_scan_progress(prog.into()));
                        }
                        if done_now < total_uncached
                            && !pending_ui.is_empty()
                            && last_delta.elapsed().as_millis() >= 180
                            && !cancel.load(std::sync::atomic::Ordering::Acquire)
                            && gen_ref.load(std::sync::atomic::Ordering::Acquire) == expected_gen
                            && ana_gen_ref.load(std::sync::atomic::Ordering::Acquire)
                                == expected_ana_gen
                        {
                            last_delta = std::time::Instant::now();
                            if tx
                                .send(UiMsg::AnalyzeDelta {
                                    expected_gen,
                                    expected_ana_gen,
                                    updates: std::mem::take(&mut pending_ui),
                                })
                                .is_ok()
                            {
                                let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
                            }
                        }
                    }
                });
            }

            // Persist any completed estimates even if cancelled mid-run so progress is never wasted.
            if let Some(db) = worker_db.as_mut()
                && !computed_db.is_empty()
                && let Err(e) = store::save_estimates_batch(db, method, &computed_db)
            {
                applog::error(
                    applog::Category::Storage,
                    Some("DB_EST_ERR"),
                    Some("Analisis"),
                    format!("Gagal menyimpan cache estimasi: {e}"),
                    None,
                );
            }

            if cancel.load(std::sync::atomic::Ordering::Acquire)
                || gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected_gen
                || ana_gen_ref.load(std::sync::atomic::Ordering::Acquire) != expected_ana_gen
            {
                applog::warn(
                    applog::Category::Analyze,
                    Some("ANALYZE_CANCEL"),
                    Some("Analisis"),
                    "Analisis estimasi dibatalkan sebelum selesai",
                    None,
                );
                let _ = weak.upgrade_in_event_loop(|u| {
                    u.set_analyzing(false);
                    u.set_scan_progress("".into());
                });
                return;
            }
            let measured_ok = computed_db.iter().filter(|x| x.2.is_some()).count();
            let unmeasurable = computed_db.len().saturating_sub(measured_ok);
            applog::ok(
                applog::Category::Analyze,
                Some("Analisis"),
                format!(
                    "Analisis {method} selesai dalam {} ms ({measured_ok} terukur, {unmeasurable} tanpa sampel layak)",
                    ana_started.elapsed().as_millis()
                ),
                None,
            );
            let note = if en {
                format!(
                    "{method} · ≈ Sample estimate (4 offsets/file · up to 12 weighted assets). Not guaranteed."
                )
            } else {
                format!(
                    "{method} · ≈ Estimasi sampel (4 titik/file · hingga 12 aset berbobot). Bukan jaminan."
                )
            };
            if tx
                .send(UiMsg::AnalyzeDone {
                    expected_gen,
                    expected_ana_gen,
                    updates: pending_ui,
                    note,
                })
                .is_ok()
            {
                let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
            }
        });
    });
    let scan_gen_ready = scan_gen.clone();
    let ana_gen_ready = analyze_gen.clone();
    let pending_rescan_ready = pending_rescan.clone();
    let trend_scope_ready = last_trend_scope.clone();
    let icon_cache_ready = icon_cache.clone();
    let icon_pending_ready: Rc<RefCell<std::collections::HashSet<String>>> =
        Rc::new(RefCell::new(std::collections::HashSet::new()));
    let icon_tx_ready = ui_msg_tx.clone();
    let worker_icons_ready = worker.clone();
    let lq_ready = live_queue.clone();
    let stats_ready = stats.clone();
    type KickFn = Rc<dyn Fn(&AppWindow)>;
    let kick_slot: Rc<RefCell<Option<KickFn>>> = Rc::new(RefCell::new(None));
    let kick_slot_ready = kick_slot.clone();
    ui.on_ready(move || {
        let Some(u) = weak.upgrade() else { return };
        let current_gen = scan_gen_ready.load(std::sync::atomic::Ordering::Acquire);
        let current_ana_gen = ana_gen_ready.load(std::sync::atomic::Ordering::Acquire);
        let mut need_refresh = false;
        let mut trigger_analyze = false;
        let mut trigger_rescan = false;
        let mut trigger_rekick = false;
        type IconReq = (
            String,
            String,
            String,
            Option<String>,
            PathBuf,
            Option<PathBuf>,
            Option<PathBuf>,
        );
        let mut load_icons_for: Vec<IconReq> = Vec::new();
        let queue_missing_icons = |games: &[Game],
                                   ic: &std::collections::HashMap<String, slint::Image>,
                                   pending: &mut std::collections::HashSet<String>,
                                   out: &mut Vec<IconReq>| {
            for g in games {
                if g.offline {
                    continue;
                }
                let k = g.path.to_string_lossy().into_owned();
                if !ic.contains_key(&k) && pending.insert(k.clone()) {
                    out.push((
                        k,
                        g.id.clone(),
                        g.platform.clone(),
                        g.app_id.clone(),
                        g.path.clone(),
                        g.launch_exe.clone(),
                        g.icon_exe.clone(),
                    ));
                }
            }
        };
        while let Ok(msg) = rx.try_recv() {
            match msg {
                UiMsg::Cached { games, icons } => {
                    if !icons.is_empty() {
                        let mut ic = icon_cache_ready.borrow_mut();
                        let mut pend = icon_pending_ready.borrow_mut();
                        for (k, raw) in icons {
                            if !ic.contains_key(&k)
                                && let Some((img, _)) = raw_icon_to_slint_and_rgba(raw)
                            {
                                pend.remove(&k);
                                ic.insert(k, img);
                            }
                        }
                        need_refresh = true;
                    }
                    if data.borrow().is_empty() {
                        {
                            let ic = icon_cache_ready.borrow();
                            let mut pend = icon_pending_ready.borrow_mut();
                            queue_missing_icons(&games, &ic, &mut pend, &mut load_icons_for);
                        }
                        data.replace(games);
                        need_refresh = true;
                    }
                }
                UiMsg::ScanPartial { gen_id, games } => {
                    if gen_id == current_gen {
                        {
                            let ic = icon_cache_ready.borrow();
                            let mut pend = icon_pending_ready.borrow_mut();
                            queue_missing_icons(&games, &ic, &mut pend, &mut load_icons_for);
                        }
                        data.replace(games);
                        need_refresh = true;
                    }
                }
                UiMsg::ScanComplete {
                    gen_id,
                    games,
                    notice,
                } => {
                    if gen_id < current_gen {
                        continue;
                    }
                    let has_uncached = games.iter().any(|g| {
                        g.ready_ignoring_ds()
                            && !g.id.is_empty()
                            && !g.estimate_checked
                            && g.estimate.is_none()
                            && estimate::has_sampleable_candidate(&g.candidate_list)
                    });
                    {
                        let ic = icon_cache_ready.borrow();
                        let mut pend = icon_pending_ready.borrow_mut();
                        queue_missing_icons(&games, &ic, &mut pend, &mut load_icons_for);
                    }
                    data.replace(games);
                    u.set_notice(notice.into());
                    u.set_scan_progress("".into());
                    u.set_scanning(false);
                    u.set_scan_fraction(0.0);
                    *trend_scope_ready.borrow_mut() = None;
                    need_refresh = true;
                    if pending_rescan_ready.swap(false, std::sync::atomic::Ordering::AcqRel) {
                        trigger_rescan = true;
                    } else {
                        trigger_analyze = has_uncached
                            && u.get_auto_estimate()
                            && !u.get_running()
                            && !u.get_in_tray();
                    }
                }
                UiMsg::AnalyzeDelta {
                    expected_gen,
                    expected_ana_gen,
                    updates,
                } => {
                    if expected_gen != current_gen || expected_ana_gen != current_ana_gen {
                        continue;
                    }
                    let mut list = data.borrow_mut();
                    for (gid, res) in updates {
                        if let Some(g) = list.iter_mut().find(|g| g.id == gid) {
                            g.covered = res.covered;
                            g.estimate = Some(res.potential);
                        }
                    }
                    need_refresh = true;
                }
                UiMsg::AnalyzeDone {
                    expected_gen,
                    expected_ana_gen,
                    updates,
                    note,
                } => {
                    if expected_gen != current_gen || expected_ana_gen != current_ana_gen {
                        continue;
                    }
                    if !updates.is_empty() {
                        let mut list = data.borrow_mut();
                        for (gid, res) in updates {
                            if let Some(g) = list.iter_mut().find(|g| g.id == gid) {
                                g.covered = res.covered;
                                g.estimate = Some(res.potential);
                            }
                        }
                    }
                    u.set_analyzing(false);
                    u.set_scan_progress("".into());
                    if !note.is_empty() {
                        u.set_notice(note.into());
                    }
                    need_refresh = true;
                }
                UiMsg::MethodEstimatesLoaded {
                    expected_gen,
                    expected_ana_gen,
                    updates,
                    need_reanalyze,
                } => {
                    if expected_gen != current_gen || expected_ana_gen != current_ana_gen {
                        continue;
                    }
                    {
                        let mut list = data.borrow_mut();
                        for (gid, lookup) in updates {
                            if let Some(g) = list.iter_mut().find(|g| g.id == gid) {
                                match lookup {
                                    estimate::CacheLookup::Hit(cached) => {
                                        g.covered = cached.covered;
                                        g.estimate = Some(cached.potential);
                                        g.estimate_checked = true;
                                    }
                                    estimate::CacheLookup::Unmeasurable => {
                                        g.covered = 0;
                                        g.estimate = None;
                                        g.estimate_checked = true;
                                    }
                                    estimate::CacheLookup::Miss => {
                                        g.covered = 0;
                                        g.estimate = None;
                                        g.estimate_checked = false;
                                    }
                                }
                            }
                        }
                    }
                    need_refresh = true;
                    if need_reanalyze
                        && u.get_auto_estimate()
                        && !u.get_busy()
                        && !u.get_running()
                        && !u.get_scanning()
                    {
                        trigger_analyze = true;
                    }
                }
                UiMsg::IconsLoaded {
                    items,
                    done_keys,
                    persist,
                } => {
                    {
                        let mut pend = icon_pending_ready.borrow_mut();
                        for k in done_keys {
                            pend.remove(&k);
                        }
                    }
                    let mut to_persist: Vec<(String, u32, u32, Vec<u8>)> = Vec::new();
                    let mut inserted_any = false;
                    {
                        let mut ic = icon_cache_ready.borrow_mut();
                        for (k, gid, raw) in items {
                            if let Some((img, rgba_opt)) = raw_icon_to_slint_and_rgba(raw) {
                                ic.insert(k, img);
                                inserted_any = true;
                                if persist
                                    && !gid.is_empty()
                                    && let Some((w, h, bytes)) = rgba_opt
                                {
                                    to_persist.push((gid, w, h, bytes));
                                }
                            }
                        }
                    }
                    if !to_persist.is_empty() {
                        worker_icons_ready.send(move |db| {
                            if let Some(conn) = db {
                                let _ = store::save_icon_cache_batch(conn, &to_persist);
                            }
                        });
                    }
                    if inserted_any {
                        sync_live_queue_ui_state(&u, &lq_ready, &icon_cache_ready.borrow());
                        need_refresh = true;
                    }
                }
                UiMsg::GameUpdated { game } => {
                    let mut list = data.borrow_mut();
                    if let Some(existing) = list
                        .iter_mut()
                        .find(|g| g.id == game.id || g.path == game.path)
                    {
                        *existing = *game;
                    }
                    need_refresh = true;
                }
                UiMsg::QueueSync => {
                    sync_live_queue_ui_state(&u, &lq_ready, &icon_cache_ready.borrow());
                    need_refresh = true;
                }
                UiMsg::QueueProgress {
                    root_key,
                    progress,
                    note,
                } => {
                    update_row_progress_in_model(&u.get_queue(), &root_key, progress, Some(&note));
                    update_row_progress_in_model(&u.get_games(), &root_key, progress, None);
                    if u.get_page() == 0 {
                        update_row_progress_in_model(
                            &u.get_quick_games(),
                            &root_key,
                            progress,
                            None,
                        );
                    }
                    if u.get_drawer_open() {
                        let mut gd = u.get_game_detail();
                        if gd.active && gd.key.as_str() == root_key {
                            gd.job_state = 2;
                            gd.job_progress = progress;
                            gd.job_status_label = note.into();
                            u.set_game_detail(gd);
                        }
                    }
                }
                UiMsg::ReKickLiveQueue => {
                    trigger_rekick = true;
                }
                UiMsg::LiveTelemetryReset { total_bytes, drive } => {
                    *stats_ready.borrow_mut() =
                        monitor::Live::new_for_drive(total_bytes, drive.clone());
                    u.set_active_job_drive(drive.into());
                    u.set_rate("—".into());
                    u.set_eta("—".into());
                    u.set_elapsed("00:00".into());
                    u.set_peak_rate("—".into());
                    u.set_chart(rows(vec![]));
                    u.set_bytes(format!("0 B / {}", iec(total_bytes)).into());
                    u.set_verified_saved("0 B".into());
                    sync_live_queue_ui_state(&u, &lq_ready, &icon_cache_ready.borrow());
                    need_refresh = true;
                }
                UiMsg::LiveBytes(bytes_done) => {
                    stats_ready.borrow_mut().done = bytes_done;
                }
            }
        }
        if !load_icons_for.is_empty() {
            let tx_ic = icon_tx_ready.clone();
            let weak_ic = u.as_weak();
            std::thread::spawn(move || {
                const RGBA_CHUNK: usize = 8;
                const FILE_CHUNK: usize = 2;
                let steam_r = discovery::steam_root();
                let mut batch = Vec::with_capacity(RGBA_CHUNK);
                let mut done_keys = Vec::with_capacity(RGBA_CHUNK);
                let mut file_in_batch = 0usize;
                for (key, gid, plat, app_id, path, launch_exe, icon_exe) in load_icons_for {
                    let sr = plat
                        .contains("Steam")
                        .then_some(steam_r.as_deref())
                        .flatten();
                    if let Some(raw) = icons::resolve_game_icon(
                        sr,
                        app_id.as_deref(),
                        launch_exe.as_deref(),
                        icon_exe.as_deref(),
                        &path,
                    ) {
                        if matches!(raw, icons::RawIcon::File(_)) {
                            file_in_batch += 1;
                        }
                        batch.push((key.clone(), gid, raw));
                    }
                    done_keys.push(key);
                    if batch.len() >= RGBA_CHUNK
                        || file_in_batch >= FILE_CHUNK
                        || done_keys.len() >= RGBA_CHUNK * 2
                    {
                        let send_items = std::mem::take(&mut batch);
                        let send_done = std::mem::take(&mut done_keys);
                        file_in_batch = 0;
                        if tx_ic
                            .send(UiMsg::IconsLoaded {
                                items: send_items,
                                done_keys: send_done,
                                persist: true,
                            })
                            .is_ok()
                        {
                            let _ = weak_ic.upgrade_in_event_loop(|u| u.invoke_ready());
                        }
                    }
                }
                if (!batch.is_empty() || !done_keys.is_empty())
                    && tx_ic
                        .send(UiMsg::IconsLoaded {
                            items: batch,
                            done_keys,
                            persist: true,
                        })
                        .is_ok()
                {
                    let _ = weak_ic.upgrade_in_event_loop(|u| u.invoke_ready());
                }
            });
        }
        if need_refresh {
            u.invoke_refresh();
        }
        if trigger_rescan {
            u.invoke_scan(false);
        } else if trigger_analyze {
            u.invoke_analyze();
        }
        if trigger_rekick && let Some(k) = kick_slot_ready.borrow().clone() {
            k(&u);
        }
    });
    let bench_cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let cancel_btn = bench_cancel.clone();
    ui.on_cancel_benchmark(move || {
        cancel_btn.store(true, std::sync::atomic::Ordering::Release);
    });
    struct BenchJobSpec {
        files: Vec<PathBuf>,
        fallback_root: Option<PathBuf>,
        max_slices_per_file: usize,
        target_label: String,
        target_game_key: String,
        target_game_ds: bool,
        proj_total_size: u128,
        proj_eligible: u128,
    }
    enum BenchOutcome {
        Ok(u64, usize, Vec<recommend::Measurement>),
        Cancelled,
        Err(String),
    }
    let run_benchmark_spec = {
        let weak = ui.as_weak();
        let cancel_flag = bench_cancel.clone();
        let worker_bench = worker.clone();
        Rc::new(move |spec: BenchJobSpec| {
            let Some(u) = weak.upgrade() else { return };
            if u.get_busy() || u.get_running() || u.get_scanning() {
                u.set_notice(
                    if metrics::is_english() {
                        "Wait for active scan or compression to finish before running a benchmark."
                    } else {
                        "Tunggu pemindaian atau kompresi selesai sebelum menjalankan uji 4 metode."
                    }
                    .into(),
                );
                return;
            }
            let en = metrics::is_english();
            worker_bench.cancel_idle_analysis();
            cancel_flag.store(false, std::sync::atomic::Ordering::Release);
            u.set_busy(true);
            u.set_testing(true);
            u.set_bench_results(Rc::new(VecModel::from(Vec::<BenchmarkRow>::new())).into());
            u.set_bench_error("".into());
            u.set_advice("".into());
            u.set_bench_recommended_method(-1);
            u.set_bench_skip_advice(false);
            u.set_bench_target_game_key(spec.target_game_key.as_str().into());
            u.set_bench_target_game_ds(spec.target_game_ds);
            u.set_bench_target_info(spec.target_label.as_str().into());
            u.set_bench_progress(0.08);
            u.set_bench_progress_text(
                if en {
                    "Reading multi-offset scratch samples…"
                } else {
                    "Membaca sampel multi-titik ke scratch…"
                }
                .into(),
            );

            let weak = u.as_weak();
            let cancel = cancel_flag.clone();
            worker_bench.send(move |_| {
                let mut files = spec.files;
                if files.is_empty()
                    && let Some(root) = spec.fallback_root.as_deref()
                    && let Some(f) = fs_first_large_sample(root)
                {
                    files.push(f);
                }
                let mut composite = Vec::new();
                let mut sampled_files = 0usize;
                for f in &files {
                    if cancel.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    if let Ok(part) = compact::read_composite_sample(f, spec.max_slices_per_file) {
                        composite.extend_from_slice(&part);
                        sampled_files += 1;
                    }
                }
                let outcome = if cancel.load(std::sync::atomic::Ordering::Acquire) {
                    BenchOutcome::Cancelled
                } else if composite.len() < compact::ESTIMATE_SAMPLE_BYTES {
                    BenchOutcome::Err(
                        if metrics::is_english() {
                            "Could not read a valid >=256 KiB regular asset file."
                        } else {
                            "Tidak dapat membaca file aset biasa minimal 256 KiB."
                        }
                        .into(),
                    )
                } else {
                    let sample_bytes = composite.len() as u64;
                    let w_step = weak.clone();
                    match compact::benchmark_buffer_cancellable(&composite, &cancel, |idx, mode| {
                        let step_num = idx + 1;
                        let prog = (idx as f32 + 0.2) / 4.0;
                        let mode_lbl = benchmark_method_display(mode);
                        let _ = w_step.upgrade_in_event_loop(move |u| {
                            let en = metrics::is_english();
                            u.set_bench_progress(prog);
                            u.set_bench_progress_text(
                                if en {
                                    format!("Testing {step_num}/4 · {mode_lbl}…")
                                } else {
                                    format!("Menguji {step_num}/4 · {mode_lbl}…")
                                }
                                .into(),
                            );
                        });
                    }) {
                        Ok(vals) => BenchOutcome::Ok(sample_bytes, sampled_files, vals),
                        Err(_) if cancel.load(std::sync::atomic::Ordering::Acquire) => {
                            BenchOutcome::Cancelled
                        }
                        Err(e) => BenchOutcome::Err(e.to_string()),
                    }
                };

                let _ = weak.upgrade_in_event_loop(move |u| {
                    let en = metrics::is_english();
                    u.set_busy(false);
                    u.set_testing(false);
                    match outcome {
                        BenchOutcome::Ok(sample_bytes, used_files, values) => {
                            let adv = recommend::choose_with_base(&values, sample_bytes);
                            let (brows, rec_id, skip_adv, adv_text) = build_benchmark_rows(
                                &values,
                                sample_bytes,
                                spec.proj_total_size,
                                spec.proj_eligible,
                                &adv,
                                en,
                            );
                            u.set_bench_progress(1.0);
                            u.set_bench_progress_text("".into());
                            u.set_bench_error("".into());
                            u.set_bench_recommended_method(rec_id);
                            u.set_bench_skip_advice(skip_adv);
                            u.set_advice(adv_text.into());
                            let info = if en {
                                format!(
                                    "{} · {} asset{} sampled ({} multi-offset composite)",
                                    spec.target_label,
                                    used_files,
                                    if used_files == 1 { "" } else { "s" },
                                    iec(u128::from(sample_bytes))
                                )
                            } else {
                                format!(
                                    "{} · {} aset diuji ({} sampel multi-titik)",
                                    spec.target_label,
                                    used_files,
                                    iec(u128::from(sample_bytes))
                                )
                            };
                            u.set_bench_target_info(info.into());
                            u.set_bench_results(Rc::new(VecModel::from(brows)).into());
                            u.set_bench_run_seq(u.get_bench_run_seq().wrapping_add(1));
                        }
                        BenchOutcome::Cancelled => {
                            u.set_bench_progress(0.0);
                            u.set_bench_progress_text("".into());
                            u.set_bench_error("".into());
                            u.set_notice(
                                if en {
                                    "4-method test cancelled; temporary scratch copies cleaned up."
                                } else {
                                    "Uji 4 metode dibatalkan; salinan sementara dibersihkan."
                                }
                                .into(),
                            );
                        }
                        BenchOutcome::Err(e) => {
                            applog::error(
                                applog::Category::Analyze,
                                Some("BENCH_ERR"),
                                Some(&spec.target_label),
                                format!("Uji kompresi gagal: {e}"),
                                None,
                            );
                            u.set_bench_progress(0.0);
                            u.set_bench_progress_text("".into());
                            u.set_bench_error(
                                if en {
                                    format!("Test failed: {e}")
                                } else {
                                    format!("Uji gagal: {e}")
                                }
                                .into(),
                            );
                        }
                    }
                });
            });
        })
    };
    let bench_pick = run_benchmark_spec.clone();
    ui.on_benchmark(move || {
        if let Some(file) = rfd::FileDialog::new()
            .set_title(if metrics::is_english() {
                "Select a game asset file (≥256 KiB)"
            } else {
                "Pilih file aset game minimal 256 KiB"
            })
            .pick_file()
        {
            let file_len = std::fs::metadata(&file)
                .map(|m| u128::from(m.len()))
                .unwrap_or(0);
            let fname = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            bench_pick(BenchJobSpec {
                files: vec![file],
                fallback_root: None,
                max_slices_per_file: 4,
                target_label: format!("{fname} ({})", iec(file_len)),
                target_game_key: String::new(),
                target_game_ds: false,
                proj_total_size: file_len,
                proj_eligible: file_len,
            });
        }
    });
    let bench_sel_data = library.clone();
    let bench_sel_run = run_benchmark_spec.clone();
    let bench_sel_weak = ui.as_weak();
    ui.on_benchmark_selected_game(move |key| {
        let Some(u) = bench_sel_weak.upgrade() else {
            return;
        };
        let en = metrics::is_english();
        let found = {
            let guard = bench_sel_data.borrow();
            guard
                .iter()
                .find(|g| g.path.to_string_lossy().as_ref() == key.as_str())
                .cloned()
        };
        let Some(g) = found else {
            u.set_bench_error(
                if en {
                    "Selected game was not found in Library."
                } else {
                    "Game terpilih tidak ditemukan di Library."
                }
                .into(),
            );
            return;
        };
        let mut picks: Vec<PathBuf> = estimate::select_samples(&g.candidate_list, 4)
            .into_iter()
            .map(|c| g.path.join(&c.rel))
            .collect();
        if picks.is_empty() {
            picks.extend(g.samples.iter().take(4).map(|(_, p)| p.clone()));
        }
        let proj_base = if g.saved > 0 { g.allocated } else { g.size };
        let proj_elig = if g.eligible > 0 {
            g.eligible
        } else {
            proj_base
        };
        bench_sel_run(BenchJobSpec {
            fallback_root: picks.is_empty().then(|| g.path.clone()),
            files: picks,
            max_slices_per_file: 4,
            target_label: format!("{} ({} · {})", g.title, g.drive, iec(proj_base)),
            target_game_key: key.to_string(),
            target_game_ds: g.is_direct_storage(),
            proj_total_size: proj_base,
            proj_eligible: proj_elig,
        });
    });
    {
        let weak_am = ui.as_weak();
        ui.on_benchmark_apply_method(move |method_id| {
            let Some(u) = weak_am.upgrade() else { return };
            u.set_method(method_id);
            u.invoke_set_method(method_id);
            let name = match method_id {
                1 => "LZX ★",
                3 => "XPRESS16K",
                2 => "XPRESS8K",
                _ => "XPRESS4K",
            };
            u.set_notice(
                if metrics::is_english() {
                    format!("Default compression method set to {name}.")
                } else {
                    format!("Metode kompresi default diubah ke {name}.")
                }
                .into(),
            );
        });
    }
    {
        let weak_cg = ui.as_weak();
        let ana_gen_cg = analyze_gen.clone();
        let worker_cg = worker.clone();
        ui.on_benchmark_compress_game(move |key, method_id, is_ds| {
            let Some(u) = weak_cg.upgrade() else { return };
            ana_gen_cg.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            worker_cg.cancel_idle_analysis();
            let pref_id = if method_id == 4 { 28 } else { 12 + method_id };
            u.set_method(method_id);
            u.invoke_preference(pref_id);
            u.invoke_quick_compress(key, is_ds);
        });
    }
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    };
    let pending = Arc::new(Mutex::new(None));
    let scheduled_rule_slot: Arc<Mutex<Option<schedule::ScheduleRule>>> =
        Arc::new(Mutex::new(None));
    let ds_overrides = Rc::new(RefCell::new(std::collections::HashSet::<String>::new()));
    let weak_hist = ui.as_weak();
    let worker_hist = worker.clone();
    ui.on_filter_history(move |_flt, _date_filter| {
        let Some(u) = weak_hist.upgrade() else { return };
        let weak = u.as_weak();
        worker_hist.send(move |worker_db| {
            let res = worker_db
                .as_ref()
                .map(store::history)
                .unwrap_or_else(|| store::connect().and_then(|db| store::history(&db)));
            if let Ok(history) = res {
                let _ = weak.upgrade_in_event_loop(move |u| apply_history_ui(&u, history));
            }
        });
    });
    let weak_job = ui.as_weak();
    let worker_job = worker.clone();
    ui.on_open_job(move |id_str| {
        let Some(u) = weak_job.upgrade() else { return };
        let Ok(job_id) = id_str.parse::<i64>() else {
            return;
        };
        let weak = u.as_weak();
        let id_owned = id_str.to_string();
        worker_job.send(move |worker_db| {
            let res = worker_db
                .as_ref()
                .map(|db| store::job_detail(db, job_id))
                .unwrap_or_else(|| store::connect().and_then(|db| store::job_detail(&db, job_id)));
            if let Ok(info) = res {
                let _ = weak.upgrade_in_event_loop(move |u| {
                    u.set_heading(
                        if metrics::is_english() {
                            format!("Job details #{job_id}")
                        } else {
                            format!("Detail pekerjaan #{job_id}")
                        }
                        .into(),
                    );
                    u.set_chosen(Row::default());
                    u.set_game_detail(GameDetail::default());
                    u.set_is_log_detail(false);
                    u.set_active_job_id(id_owned.into());
                    u.set_active_job_failed(info.failed_count as i32);
                    u.set_active_job_compress(info.is_compress);
                    u.set_detail(info.text.into());
                });
            }
        });
    });
    let slot_retry = pending.clone();
    let weak_retry = ui.as_weak();
    let worker_retry = worker.clone();
    ui.on_retry_job(move |id_str| {
        let Some(u) = weak_retry.upgrade() else { return };
        if u.get_busy() || u.get_running() {
            return;
        }
        let Ok(job_id) = id_str.parse::<i64>() else {
            return;
        };
        worker_retry.cancel_idle_analysis();
        let slot = slot_retry.clone();
        let weak = u.as_weak();
        u.set_busy(true);
        u.set_message(
            if metrics::is_english() {
                "Checking failed files for retry…"
            } else {
                "Memeriksa berkas gagal untuk dicoba lagi…"
            }
            .into(),
        );
        worker_retry.send(move |worker_db| {
            let en = metrics::is_english();
            let res = worker_db
                .as_ref()
                .ok_or_else(|| "Database tidak tersedia".to_owned())
                .and_then(|db| {
                    engine::prepare_retry_failed_job(db, job_id).map_err(|e| e.to_string())
                });
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_busy(false);
                match res {
                    Ok(plan) => {
                        let msg = if en {
                            format!(
                                "Retry job #{job_id} · {} · {} failed files · {}\n\nExisting history is unchanged.",
                                plan.title(),
                                plan.count(),
                                iec(plan.total())
                            )
                        } else {
                            format!(
                                "Coba lagi pekerjaan #{job_id} · {} · {} berkas gagal · {}\n\nRiwayat lama tidak diubah.",
                                plan.title(),
                                plan.count(),
                                iec(plan.total())
                            )
                        };
                        u.set_message(msg.into());
                        *lock_unpoison(&slot) = Some(vec![plan]);
                        u.set_reviewing(true);
                    }
                    Err(e) => {
                        u.set_message(
                            if en {
                                format!("Cannot retry: {e}")
                            } else {
                                format!("Tidak dapat mencoba lagi: {e}")
                            }
                            .into(),
                        );
                        u.set_finished(true);
                    }
                }
            });
        });
    });
    let weak_exp = ui.as_weak();
    let worker_exp = worker.clone();
    ui.on_export_history(move || {
        let Some(u) = weak_exp.upgrade() else { return };
        let en = metrics::is_english();
        let Some(dest) = rfd::FileDialog::new()
            .set_title(if en {
                "Save history CSV"
            } else {
                "Simpan riwayat CSV"
            })
            .set_file_name("gamesqueeze-riwayat.csv")
            .save_file()
        else {
            return;
        };
        let flt = u.get_history_filter();
        let date_str = u.get_history_date().to_string();
        let weak = u.as_weak();
        worker_exp.send(move |worker_db| {
            let res = worker_db
                .as_ref()
                .map(store::history)
                .unwrap_or_else(|| store::connect().and_then(|db| store::history(&db)));
            if let Ok(entries) = res {
                let filtered: Vec<_> = entries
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
                    .collect();
                let csv = export::history_to_csv(&filtered);
                let write_res = std::fs::write(&dest, csv);
                let _ = weak.upgrade_in_event_loop(move |u| match write_res {
                    Ok(()) => u.set_notice(
                        if metrics::is_english() {
                            format!("History exported to {}", dest.display())
                        } else {
                            format!("Riwayat diekspor ke {}", dest.display())
                        }
                        .into(),
                    ),
                    Err(e) => u.set_notice(
                        if metrics::is_english() {
                            format!("Export failed: {e}")
                        } else {
                            format!("Ekspor gagal: {e}")
                        }
                        .into(),
                    ),
                });
            }
        });
    });
    let weak_ex = ui.as_weak();
    let worker_ex = worker.clone();
    let pending_rescan_ex = pending_rescan.clone();
    ui.on_save_exclusions(move |raw| {
        let Some(u) = weak_ex.upgrade() else { return };
        let raw_s = raw.to_string();
        let weak = u.as_weak();
        let pr = pending_rescan_ex.clone();
        worker_ex.send(move |worker_db| {
            let res = worker_db
                .as_ref()
                .and_then(|db| engine::save_exclusions(db, &raw_s).ok())
                .or_else(|| {
                    store::connect()
                        .ok()
                        .and_then(|db| engine::save_exclusions(&db, &raw_s).ok())
                });
            if let Some(norm) = res {
                let _ = weak.upgrade_in_event_loop(move |u| {
                    u.set_excluded_exts(norm.into());
                    u.set_notice(
                        if metrics::is_english() {
                            "Extension exclusions saved. Rescanning…"
                        } else {
                            "Aturan pengecualian ekstensi disimpan. Memindai ulang…"
                        }
                        .into(),
                    );
                    if u.get_scanning() {
                        pr.store(true, std::sync::atomic::Ordering::Release);
                    } else {
                        u.invoke_scan(false);
                    }
                });
            }
        });
    });
    let weak_tsg = ui.as_weak();
    let sched_tsg = approved_sched.clone();
    let worker_tsg = worker.clone();
    ui.on_toggle_schedule_game(move |game_id| {
        let gid = game_id.to_string();
        {
            let mut list = sched_tsg.borrow_mut();
            if let Some(pos) = list.iter().position(|id| id == &gid) {
                list.remove(pos);
            } else {
                list.push(gid.clone());
            }
        }
        if let Some(u) = weak_tsg.upgrade() {
            u.invoke_refresh();
        }
        worker_tsg.send(move |worker_db| {
            if let Some(db) = worker_db.as_ref() {
                let _ = schedule::toggle_approved(db, &gid);
            } else if let Ok(db) = store::connect() {
                let _ = schedule::toggle_approved(&db, &gid);
            }
        });
    });
    let slot_undo = pending.clone();
    let weak_undo = ui.as_weak();
    let worker_undo = worker.clone();
    ui.on_undo_job(move |id_str| {
        let Some(u) = weak_undo.upgrade() else { return };
        if u.get_busy() || u.get_running() {
            return;
        }
        let Ok(job_id) = id_str.parse::<i64>() else {
            return;
        };
        worker_undo.cancel_idle_analysis();
        let slot = slot_undo.clone();
        let weak = u.as_weak();
        u.set_busy(true);
        u.set_message(
            if metrics::is_english() {
                "Checking job files for restore…"
            } else {
                "Memeriksa berkas pekerjaan untuk pemulihan…"
            }
            .into(),
        );
        worker_undo.send(move |worker_db| {
            let en = metrics::is_english();
            let res = worker_db
                .as_ref()
                .ok_or_else(|| "Database tidak tersedia".to_owned())
                .and_then(|db| engine::prepare_undo_job(db, job_id).map_err(|e| e.to_string()));
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_busy(false);
                match res {
                    Ok(plan) => {
                        let msg = if en {
                            format!(
                                "Restore job #{job_id} · {} · {} files · {}\n\nOnly files unchanged since that job are restored.",
                                plan.title(),
                                plan.count(),
                                iec(plan.total())
                            )
                        } else {
                            format!(
                                "Pulihkan hasil pekerjaan #{job_id} · {} · {} file · {}\n\nHanya berkas yang belum berubah sejak pekerjaan tersebut yang dipulihkan.",
                                plan.title(),
                                plan.count(),
                                iec(plan.total())
                            )
                        };
                        u.set_message(msg.into());
                        *lock_unpoison(&slot) = Some(vec![plan]);
                        u.set_reviewing(true);
                    }
                    Err(e) => {
                        u.set_message(
                            if en {
                                format!("Cannot restore: {e}")
                            } else {
                                format!("Tidak dapat memulihkan: {e}")
                            }
                            .into(),
                        );
                        u.set_finished(true);
                    }
                }
            });
        });
    });
    ui.on_open_folder(move |path| {
        let p = PathBuf::from(path.as_str());
        if p.is_dir() {
            let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
        }
    });

    // Shared batch/single review runner supporting per-game DirectStorage opt-in (h07_consent)
    let run_review = {
        let weak_r = ui.as_weak();
        let lib_r = library.clone();
        let slot_r = pending.clone();
        let worker_r = worker.clone();
        let ds_ovr_r = ds_overrides.clone();
        Rc::new(move |key: String, index: i32, include_all_ds: bool| {
            let Some(u) = weak_r.upgrade() else { return };
            if u.get_busy() || u.get_running() {
                return;
            }
            let smart = index == 4;
            let method = if index == -1 {
                None
            } else if smart {
                Some("LZX")
            } else {
                let Some(m) = compact::MODES.get(index as usize) else {
                    return;
                };
                Some(*m)
            };
            worker_r.cancel_idle_analysis();
            let data = lib_r.borrow();
            let all = key.is_empty();
            let updates_only = key.as_str() == "__updates__";
            let drive_prefix = key.as_str().strip_prefix("__drive__:");
            let has_drive_prefix = drive_prefix.is_some();
            let in_scope = |g: &Game| -> bool {
                if updates_only {
                    g.update_info.has_candidates()
                } else if let Some(drv) = drive_prefix {
                    g.drive.eq_ignore_ascii_case(drv)
                } else if all {
                    true
                } else {
                    g.path.to_str() == Some(key.as_str())
                }
            };
            let per_game_ds = ds_ovr_r.borrow().clone();
            let en = metrics::is_english();
            let ds_rows: Vec<Row> = if method.is_some() {
                data.iter()
                    .filter(|g| in_scope(g) && g.ready_ignoring_ds() && g.is_direct_storage())
                    .map(|g| {
                        let k = g.path.to_string_lossy().into_owned();
                        Row {
                            key: k.as_str().into(),
                            name: g.title.as_str().into(),
                            meta: g.ds.confidence.badge_localized(en).into(),
                            selected: include_all_ds || per_game_ds.contains(&k),
                            ..Default::default()
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let ds_skipped = ds_rows.iter().filter(|r| !r.selected).count();
            u.set_ds_candidates(rows(ds_rows));
            let targets = data
                .iter()
                .filter(|g| {
                    if !in_scope(g) {
                        return false;
                    }
                    if method.is_none() {
                        return g.restore || g.path.to_str() == Some(key.as_str());
                    }
                    let k = g.path.to_string_lossy();
                    let ds_opted = include_all_ds || per_game_ds.contains(k.as_ref());
                    g.ready() || (ds_opted && g.ready_ignoring_ds())
                })
                .map(|g| {
                    let k = g.path.to_string_lossy();
                    let allow_ds = g.is_direct_storage()
                        && (include_all_ds || per_game_ds.contains(k.as_ref()));
                    (
                        g.title.clone(),
                        g.path.clone(),
                        g.update_info.last_method.clone(),
                        g.estimate,
                        g.samples.first().map(|(_, p)| p.clone()),
                        allow_ds,
                    )
                })
                .collect::<Vec<_>>();
            let excluded = data.len().saturating_sub(targets.len());
            let est_sum: u128 = targets.iter().filter_map(|t| t.3).sum();
            let est_count = targets.iter().filter(|t| t.3.is_some()).count();
            let slot = slot_r.clone();
            let weak = u.as_weak();
            u.set_busy(true);
            u.set_message(
                if en {
                    "Checking assets and free space…"
                } else {
                    "Memeriksa aset dan ruang kosong…"
                }
                .into(),
            );
            worker_r.send(move |worker_db| {
                let en = metrics::is_english();
                let mut plans = vec![];
                let mut lines = vec![];
                match worker_db.as_ref() {
                    Some(db) => {
                        for (name, path, last_m, est, sample_file, allow_ds) in targets {
                            let chosen_method = if smart {
                                let pick = sample_file
                                    .as_deref()
                                    .and_then(|sf| compact::samples(sf, &compact::MODES).ok())
                                    .map(|ms| recommend::choose(&ms));
                                match pick {
                                    Some(recommend::Advice::Skip) => {
                                        lines.push(if en {
                                            format!("Skip {name} (Smart): sample savings <3%")
                                        } else {
                                            format!("Lewati {name} (Smart): penghematan sampel <3%")
                                        });
                                        continue;
                                    }
                                    Some(recommend::Advice::Use(m)) => Some(m),
                                    _ => Some("LZX"),
                                }
                            } else if updates_only {
                                last_m
                                    .as_deref()
                                    .and_then(|lm| compact::MODES.iter().copied().find(|m| *m == lm))
                                    .or(method)
                            } else {
                                method
                            };
                            let prep = if allow_ds {
                                engine::prepare_with_ds(db, &path, chosen_method, true)
                            } else {
                                engine::prepare(db, &path, chosen_method)
                            };
                            match prep {
                                Ok(plan) => {
                                    let est_txt = est
                                        .map(|e| {
                                            if en {
                                                format!(" · ≈ save {}", iec(e))
                                            } else {
                                                format!(" · ≈ hemat {}", iec(e))
                                            }
                                        })
                                        .unwrap_or_default();
                                    let ds_note = if allow_ds {
                                        if en {
                                            " · DS batch consent"
                                        } else {
                                            " · persetujuan DS batch ini"
                                        }
                                    } else {
                                        ""
                                    };
                                    lines.push(format!(
                                        "{name} ({}{ds_note}) · {} {} · {}{est_txt}\n{}",
                                        chosen_method.unwrap_or(if en {
                                            "Decompress"
                                        } else {
                                            "Dekompresi"
                                        }),
                                        plan.count(),
                                        if en { "files" } else { "file" },
                                        iec(plan.total()),
                                        path.display()
                                    ));
                                    plans.push(plan);
                                }
                                Err(e) => lines.push(if en {
                                    format!("Skip {name}: {e}")
                                } else {
                                    format!("Lewati {name}: {e}")
                                }),
                            }
                        }
                    }
                    None => lines.push(if en {
                        "Database unavailable".into()
                    } else {
                        "Basis data tidak tersedia".into()
                    }),
                }
                if all || has_drive_prefix {
                    lines.push(if en {
                        format!(
                            "{excluded} installation(s) skipped (including {ds_skipped} DirectStorage hints)."
                        )
                    } else {
                        format!(
                            "{excluded} instalasi dilewati (termasuk {ds_skipped} indikasi DirectStorage)."
                        )
                    });
                }
                let est_header = if est_count > 0 && method.is_some() {
                    if en {
                        format!(
                            "\nEstimated savings: ≈ {} ({est_count} of {} games analyzed)",
                            iec(est_sum),
                            plans.len().max(est_count)
                        )
                    } else {
                        format!(
                            "\nEstimasi hemat: ≈ {} ({est_count} dari {} game teranalisis)",
                            iec(est_sum),
                            plans.len().max(est_count)
                        )
                    }
                } else {
                    String::new()
                };
                let summary = if en {
                    format!(
                        "{} · {} games · {} files · {}{est_header}\n\nClose games and updating launchers before starting.{} Cancelling keeps already completed files.\n\n{}",
                        if smart {
                            "Smart (heuristic)"
                        } else {
                            method.unwrap_or("Decompress")
                        },
                        plans.len(),
                        plans.iter().map(engine::Plan::count).sum::<usize>(),
                        iec(plans.iter().map(engine::Plan::total).sum()),
                        if smart {
                            " Smart is a size/speed heuristic, not an FPS prediction."
                        } else {
                            ""
                        },
                        lines.join("\n\n")
                    )
                } else {
                    format!(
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
                    )
                };
                let _ = weak.upgrade_in_event_loop(move |u| {
                    u.set_busy(false);
                    u.set_message(summary.into());
                    if !plans.is_empty() {
                        *lock_unpoison(&slot) = Some(plans);
                        u.set_reviewing(true);
                    } else {
                        u.set_finished(true);
                    }
                });
            });
        })
    };
    {
        let rev_fn = run_review.clone();
        let ds_clear = ds_overrides.clone();
        let weak_r = ui.as_weak();
        ui.on_review(move |key, index| {
            if weak_r.upgrade().is_none_or(|u| !u.get_reviewing()) {
                ds_clear.borrow_mut().clear();
            }
            rev_fn(key.to_string(), index, false);
        });
    }
    {
        let rev_fn = run_review.clone();
        let ds_clear = ds_overrides.clone();
        ui.on_review_override(move |key, index| {
            ds_clear.borrow_mut().clear();
            rev_fn(key.to_string(), index, true);
        });
    }
    {
        let rev_fn = run_review.clone();
        let ds_tog = ds_overrides.clone();
        let weak_tog = ui.as_weak();
        ui.on_toggle_ds_game(move |game_key| {
            let k = game_key.to_string();
            {
                let mut set = ds_tog.borrow_mut();
                if !set.remove(&k) {
                    set.insert(k);
                }
            }
            if let Some(u) = weak_tog.upgrade() {
                u.set_ds_batch_override(false);
                rev_fn(u.get_chosen().key.to_string(), u.get_method(), false);
            }
        });
    }
    telemetry_local::bind(&ui);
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
                applog::info(
                    applog::Category::App,
                    Some("Shutdown"),
                    "Meminta shutdown Windows terencana setelah batch selesai",
                );
                if let Err(e) = power::request_windows_shutdown() {
                    applog::error(
                        applog::Category::App,
                        Some("SHUTDOWN_ERR"),
                        Some("Shutdown"),
                        format!("Shutdown Windows gagal: {e}"),
                        None,
                    );
                    u.set_notice(format!("Shutdown gagal: {e}").into());
                }
            });
        });
    }
    {
        let weak_sc = ui.as_weak();
        let data_sc = watched.clone();
        let worker_sc = worker.clone();
        let slot_sc = pending.clone();
        let sched_slot_sc = scheduled_rule_slot.clone();
        let last_sched_day = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let sched_checking = Arc::new(std::sync::atomic::AtomicBool::new(false));
        ui.on_check_schedule(move || {
            let Some(u) = weak_sc.upgrade() else { return };
            if u.get_running() || u.get_busy() || u.get_scanning() {
                return;
            }
            if sched_checking
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return;
            }
            let method_idx = u.get_method();
            type SchedCandidate = (String, String, PathBuf, Option<PathBuf>);
            let (all_roots, candidates): (Vec<PathBuf>, Vec<SchedCandidate>) = {
                let games = data_sc.borrow();
                let roots = games.iter().map(|g| g.path.clone()).collect();
                let cands = games
                    .iter()
                    .filter(|g| g.ready() && g.hints.is_empty() && g.ds.doc.is_none())
                    .map(|g| {
                        (
                            g.id.clone(),
                            g.title.clone(),
                            g.path.clone(),
                            g.samples.first().map(|(_, p)| p.clone()),
                        )
                    })
                    .collect();
                (roots, cands)
            };
            let weak = u.as_weak();
            let slot = slot_sc.clone();
            let sslot = sched_slot_sc.clone();
            let last_day_bg = last_sched_day.clone();
            let chk_bg = sched_checking.clone();
            worker_sc.send(move |worker_db| {
                struct ResetFlag(Arc<std::sync::atomic::AtomicBool>);
                impl Drop for ResetFlag {
                    fn drop(&mut self) {
                        self.0.store(false, Ordering::Release);
                    }
                }
                let _reset = ResetFlag(chk_bg);
                let Some(db) = worker_db.as_ref() else {
                    return;
                };
                let rule = schedule::load_rule(db);
                let Ok((hour, minute, today)) = db.query_row(
                    "SELECT CAST(strftime('%H','now','localtime') AS INTEGER), CAST(strftime('%M','now','localtime') AS INTEGER), CAST(strftime('%j','now','localtime') AS INTEGER)",
                    [],
                    |r| Ok((r.get::<_, u8>(0)?, r.get::<_, u8>(1)?, r.get::<_, u32>(2)?)),
                ) else {
                    return;
                };
                let prev = last_day_bg.load(Ordering::Acquire);
                let prev_opt = (prev != 0).then_some(prev);
                if !rule.is_due(hour, minute, prev_opt, today) {
                    return;
                }
                let approved: Vec<(String, PathBuf, Option<PathBuf>)> = candidates
                    .into_iter()
                    .filter(|(id, _, _, _)| rule.allows_game(id))
                    .map(|(_, title, path, sf)| (title, path, sf))
                    .collect();
                if approved.is_empty() {
                    return;
                }
                let cond = schedule::probe_windows_conditions(
                    engine::any_game_running(&all_roots),
                    approved.iter().any(|(_, p, _)| discovery::steam_patching(p)),
                    false,
                );
                let en = metrics::is_english();
                match schedule::check_conditions(&rule, cond) {
                    Ok(()) => {
                        last_day_bg.store(today, Ordering::Release);
                        let _ = weak.upgrade_in_event_loop(move |u| {
                            u.set_busy(true);
                            u.set_notice(
                                if en {
                                    "Schedule due: preparing approved games…"
                                } else {
                                    "Jadwal otomatis terpenuhi: menyiapkan game disetujui…"
                                }
                                .into(),
                            );
                        });
                        let smart = method_idx == 4;
                        let fallback_method = compact::MODES
                            .get(method_idx as usize)
                            .copied()
                            .unwrap_or("LZX");
                        let mut plans = Vec::new();
                        for (_, path, sample_file) in approved {
                            let chosen = if smart {
                                let sf = sample_file.or_else(|| fs_first_large_sample(&path));
                                match sf
                                    .as_deref()
                                    .and_then(|p| compact::samples(p, &compact::MODES).ok())
                                    .map(|ms| recommend::choose(&ms))
                                {
                                    Some(recommend::Advice::Skip) => continue,
                                    Some(recommend::Advice::Use(m)) => m,
                                    _ => "LZX",
                                }
                            } else {
                                fallback_method
                            };
                            // allow_ds is strictly false: DS games always need manual review
                            if let Ok(plan) = engine::prepare_with_ds(db, &path, Some(chosen), false)
                            {
                                plans.push(plan);
                            }
                        }
                        let _ = weak.upgrade_in_event_loop(move |u| {
                            u.set_busy(false);
                            if !plans.is_empty() && !u.get_running() {
                                *lock_unpoison(&slot) = Some(plans);
                                *lock_unpoison(&sslot) = Some(rule);
                                u.set_reviewing(true);
                                u.invoke_start();
                            } else if plans.is_empty() {
                                u.set_notice(
                                    if metrics::is_english() {
                                        "Schedule skipped: no eligible assets found in approved games."
                                    } else {
                                        "Jadwal dilewati: tidak ada aset layak pada game disetujui."
                                    }
                                    .into(),
                                );
                            }
                        });
                    }
                    Err(reason) => {
                        applog::warn(
                            applog::Category::Schedule,
                            Some("SCHED_DEFERRED"),
                            Some("Jadwal"),
                            format!("Jadwal otomatis ditunda: {reason}"),
                            None,
                        );
                        let msg = if en {
                            format!("Schedule deferred: {reason}")
                        } else {
                            format!("Jadwal ditunda: {reason}")
                        };
                        let _ = weak.upgrade_in_event_loop(move |u| u.set_notice(msg.into()));
                    }
                }
            });
        });
    }
    let quit_after_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let signal = Arc::new(AtomicU8::new(0));
    let live_qflag = quit_after_stop.clone();
    let live_signal = signal.clone();
    let live_data = library.clone();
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
    let ds_clear_start = ds_overrides.clone();
    let sched_slot_start = scheduled_rule_slot.clone();
    ui.on_start(move || {
        let Some(u) = weak.upgrade() else { return };
        if u.get_busy() || u.get_running() || !u.get_reviewing() {
            return;
        }
        worker_start.cancel_idle_analysis();
        ds_clear_start.borrow_mut().clear();
        u.set_ds_candidates(rows(vec![]));
        let Some(plan) = lock_unpoison(&pending).take() else {
            return;
        };
        let active_sched_rule = lock_unpoison(&sched_slot_start).take();
        let en = metrics::is_english();
        let total: usize = plan.iter().map(engine::Plan::count).sum();
        let volume: u128 = plan.iter().map(engine::Plan::total).sum();
        u.set_queue(rows(
            plan.iter()
                .map(|p| Row {
                    name: p.title().into(),
                    meta: format!(
                        "{} {}  ·  {}",
                        p.count(),
                        if en { "files" } else { "file" },
                        iec(p.total())
                    )
                    .into(),
                    ..Default::default()
                })
                .collect(),
        ));
        let first_drive = plan.first().map(engine::Plan::drive).unwrap_or_default();
        let (order, plan) = queue::schedule(plan);
        bind_order(&u, order);
        u.set_current(0);
        u.set_paused(false);
        u.set_stopping(false);
        u.set_rate("—".into());
        u.set_eta("—".into());
        u.set_chart(rows(vec![]));
        u.set_bytes(iec(volume).into());
        u.set_verified_saved("0 B".into());
        u.set_success(false);
        u.set_page(9);
        u.set_job_text(
            if en {
                "Re-verifying…"
            } else {
                "Memeriksa ulang…"
            }
            .into(),
        );
        u.set_message("".into());
        u.set_active_job_drive(first_drive.as_str().into());
        *stats.borrow_mut() = monitor::Live::new_for_drive(volume, first_drive);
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
        let all_roots: Vec<PathBuf> = watched.borrow().iter().map(|g| g.path.clone()).collect();
        let gaming_roots: Vec<PathBuf> = if mode == 3 {
            all_roots.clone()
        } else {
            Vec::new()
        };
        let want_shutdown = u.get_shutdown_after();
        u.set_shutdown_after(false);
        let control = signal.clone();
        control.store(0, Ordering::Release);
        let qflag_batch = quit_after_stop.clone();
        let weak = u.as_weak();
        worker_start.send(move |worker_db| {
            let last = std::cell::Cell::new(std::time::Instant::now());
            let result = match worker_db.as_mut() {
                Some(db) => {
                    let previous = std::cell::Cell::new(usize::MAX);
                    let _prio = performance::PriorityGuard::apply(mode);
                    let gate = || -> Result<(), Box<dyn std::error::Error>> {
                        if let Some(rule) = &active_sched_rule {
                            schedule::wait_while_conditions_lost(
                                rule,
                                &control,
                                || {
                                    schedule::probe_windows_conditions(
                                        engine::any_game_running(&all_roots),
                                        all_roots.iter().any(|p| discovery::steam_patching(p)),
                                        false,
                                    )
                                },
                                |reason| {
                                    let _ = weak.upgrade_in_event_loop(move |u| {
                                        u.set_gaming_wait(reason.is_some());
                                        if let Some(r) = reason {
                                            u.set_notice(format!("Jadwal dijeda: {r}").into());
                                        }
                                    });
                                },
                            )
                            .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
                        }
                        engine::wait_for_games(&control, &gaming_roots, &mut |waiting| {
                            let _ = weak.upgrade_in_event_loop(move |u| u.set_gaming_wait(waiting));
                        })
                    };
                    engine::batch(
                        db,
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
                                        if metrics::is_english() {
                                            format!("{done} / {total} files verified")
                                        } else {
                                            format!("{done} / {total} file terverifikasi")
                                        }
                                        .into(),
                                    );
                                });
                            }
                        },
                    )
                }
                None => Err("Database tidak tersedia".into()),
            };
            let success = result.is_ok();
            let en = metrics::is_english();
            let msg = match result {
                Ok(n) => {
                    if en {
                        format!("Done · {n} files verified")
                    } else {
                        format!("Selesai · {n} file terverifikasi")
                    }
                }
                Err(e) => {
                    if en {
                        format!("Stopped · {e}. Completed files remain changed.")
                    } else {
                        format!("Terhenti · {e}. File yang sudah selesai tetap berubah.")
                    }
                }
            };
            let _ = weak.upgrade_in_event_loop(move |u| {
                u.set_running(false);
                u.set_paused(false);
                u.set_stopping(false);
                u.set_gaming_wait(false);
                u.set_busy(false);
                u.set_success(success);
                if desktop::should_notify(u.get_notify_done(), u.get_worker_mode()) {
                    u.set_notice(
                        if en {
                            format!("Batch notification · {msg}")
                        } else {
                            format!("Notifikasi batch · {msg}")
                        }
                        .into(),
                    );
                    desktop::notify_balloon(
                        if en {
                            "GameSqueeze finished"
                        } else {
                            "GameSqueeze selesai"
                        },
                        &msg,
                    );
                }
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
    // =========================================================================
    // v2.1: 1-CLICK LIVE QUEUE, DISK-AWARE DEFERRAL, CUSTOM FOLDERS & AUTO-UPDATE
    // =========================================================================
    let sync_live_queue_ui = {
        let lq = live_queue.clone();
        let icons_q = icon_cache.clone();
        Rc::new(move |u: &AppWindow| {
            sync_live_queue_ui_state(u, &lq, &icons_q.borrow());
            u.invoke_refresh();
        })
    };

    {
        let weak_cfq = ui.as_weak();
        let lq_cfq = live_queue.clone();
        let sync_cfq = sync_live_queue_ui.clone();
        ui.on_clear_finished_queue(move || {
            if lq_cfq.clear_finished() > 0
                && let Some(u) = weak_cfq.upgrade()
            {
                sync_cfq(&u);
            }
        });
    }
    {
        let weak_caq = ui.as_weak();
        let lq_caq = live_queue.clone();
        let sig_caq = live_signal.clone();
        let sync_caq = sync_live_queue_ui.clone();
        let live_active_caq = live_worker_running.clone();
        ui.on_cancel_all_queue(move || {
            let Some(u) = weak_caq.upgrade() else { return };
            u.set_paused(false);
            u.set_stopping(true);
            sig_caq.store(2, Ordering::Release);
            if live_active_caq.load(Ordering::Acquire) || lq_caq.active_count() > 0 {
                lq_caq.clear_waiting();
                sync_caq(&u);
            }
        });
    }

    let kick_live_worker: Rc<dyn Fn(&AppWindow)> = {
        let lq = live_queue.clone();
        let active_flag = live_worker_running.clone();
        let sig = live_signal.clone();
        let data_all = live_data.clone();
        let tx_upd = ui_msg_tx.clone();
        let qflag = live_qflag.clone();
        let worker_idle_cancel = worker.clone();
        let sync_fn = sync_live_queue_ui.clone();
        Rc::new(move |u: &AppWindow| {
            sync_fn(u);
            if active_flag
                .compare_exchange(
                    false,
                    true,
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                )
                .is_err()
            {
                return;
            }
            worker_idle_cancel.cancel_idle_analysis();
            sig.store(0, Ordering::Release);
            let all_roots: Vec<PathBuf> = data_all
                .borrow()
                .iter()
                .filter(|g| !g.offline)
                .map(|g| g.path.clone())
                .collect();
            type GameMetaTuple = (
                String,
                String,
                Option<String>,
                Option<String>,
                Option<PathBuf>,
                String,
            );
            let game_meta: std::collections::HashMap<String, GameMetaTuple> = data_all
                .borrow()
                .iter()
                .map(|g| {
                    (
                        g.id.clone(),
                        (
                            g.title.clone(),
                            g.platform.clone(),
                            g.app_id.clone(),
                            g.build.clone(),
                            g.launch_exe.clone(),
                            g.engine_hint.clone(),
                        ),
                    )
                })
                .collect();
            let mode = u.get_worker_mode();
            let defer_ssd = u.get_defer_busy_ssd();
            let verify_full = u.get_verify_full();
            let notify_done = u.get_notify_done();
            let weak = u.as_weak();
            let lq_bg = lq.clone();
            let active_bg = active_flag.clone();
            let sig_bg = sig.clone();
            let tx_bg = tx_upd.clone();
            let qflag_bg = qflag.clone();

            // Bind LiveQueue reorder callback while active
            {
                let lq_re = lq.clone();
                let sync_re = sync_fn.clone();
                let w_re = u.as_weak();
                u.on_reorder(move |idx, delta| {
                    if let Ok(i) = usize::try_from(idx)
                        && lq_re.shift(i, delta)
                        && let Some(u) = w_re.upgrade()
                    {
                        sync_re(&u);
                    }
                });
            }

            std::thread::spawn(move || {
                let _prio = performance::PriorityGuard::apply(mode);
                let mut db = match store::connect() {
                    Ok(c) => c,
                    Err(e) => {
                        active_bg.store(false, std::sync::atomic::Ordering::Release);
                        let msg = e.to_string();
                        let _ = weak.upgrade_in_event_loop(move |u| {
                            u.set_running(false);
                            u.set_notice(msg.into());
                        });
                        return;
                    }
                };

                loop {
                    if sig_bg.load(Ordering::Acquire) == 2 {
                        lq_bg.clear_waiting();
                        break;
                    }
                    let busy_disks = engine::active_gaming_disks(&all_roots);
                    let Some(job) = lq_bg.next_runnable(&busy_disks, defer_ssd) else {
                        break;
                    };

                    let _ = tx_bg.send(UiMsg::QueueSync);
                    let _ = weak.upgrade_in_event_loop({
                        let title = job.title.clone();
                        let drv = job.drive.clone();
                        move |u| {
                            u.set_running(true);
                            u.set_stopping(false);
                            u.set_paused(false);
                            u.set_gaming_wait(false);
                            u.set_progress(0.0);
                            u.set_active_job_name(title.into());
                            u.set_active_job_drive(drv.into());
                            u.set_job_text(
                                if metrics::is_english() {
                                    "Preparing files…"
                                } else {
                                    "Menyiapkan berkas…"
                                }
                                .into(),
                            );
                            u.invoke_ready();
                        }
                    });

                    // Resolve Smart method on the fly if requested
                    let effective_method = match job.method {
                        Some("SMART") => {
                            let sample_path = fs_first_large_sample(&job.root);
                            match sample_path
                                .as_deref()
                                .and_then(|sf| compact::samples(sf, &compact::MODES).ok())
                                .map(|ms| recommend::choose(&ms))
                            {
                                Some(recommend::Advice::Use(m)) => Some(m),
                                _ => Some("LZX"),
                            }
                        }
                        other => other,
                    };

                    let prep =
                        engine::prepare_with_ds(&db, &job.root, effective_method, job.allow_ds);
                    match prep {
                        Ok(plan) => {
                            lq_bg.mark_running(&job.game_id);
                            let total_bytes = plan.total();
                            let _ = tx_bg.send(UiMsg::LiveTelemetryReset {
                                total_bytes,
                                drive: job.drive.clone(),
                            });
                            let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
                            let game_id_prog = job.game_id.clone();
                            let root_key_prog = job.root.to_string_lossy().into_owned();
                            let lq_prog = lq_bg.clone();
                            let weak_prog = weak.clone();
                            let tx_prog = tx_bg.clone();
                            let last_ui = std::cell::Cell::new(
                                std::time::Instant::now() - std::time::Duration::from_millis(200),
                            );
                            let acc_saved = std::cell::Cell::new(0i128);
                            let last_disk_chk = std::cell::Cell::new(std::time::Instant::now());
                            let job_disk = job.disk_key.clone();
                            let job_hdd = job.is_hdd;
                            let all_roots_gate = all_roots.clone();
                            let sig_gate = sig_bg.clone();
                            let weak_gate = weak.clone();

                            let mut gate = || -> Result<(), Box<dyn std::error::Error>> {
                                if mode == 3 {
                                    engine::wait_for_games(
                                        &sig_gate,
                                        &all_roots_gate,
                                        &mut |waiting| {
                                            let _ = weak_gate.upgrade_in_event_loop(move |u| {
                                                u.set_gaming_wait(waiting);
                                            });
                                        },
                                    )?;
                                }
                                // Physical disk deferral check every 2s during active file loop
                                if (job_hdd || defer_ssd)
                                    && !job_disk.is_empty()
                                    && last_disk_chk.get().elapsed().as_secs() >= 2
                                {
                                    last_disk_chk.set(std::time::Instant::now());
                                    let now_busy = engine::active_gaming_disks(&all_roots_gate);
                                    if now_busy.contains(&job_disk) {
                                        return Err("DISK_BUSY_DEFER".into());
                                    }
                                }
                                Ok(())
                            };

                            let run_res = engine::run_prepared(
                                &mut db,
                                plan,
                                &sig_bg,
                                verify_full,
                                &mut gate,
                                |done, total, bytes_done, delta| {
                                    acc_saved.set(acc_saved.get() + i128::from(delta));
                                    let frac = if total_bytes > 0 {
                                        (bytes_done as f32 / total_bytes as f32).clamp(0.0, 1.0)
                                    } else {
                                        done as f32 / total.max(1) as f32
                                    };
                                    let note_s = if metrics::is_english() {
                                        format!("{done} / {total} files")
                                    } else {
                                        format!("{done} / {total} file")
                                    };
                                    lq_prog.update_progress(&game_id_prog, frac, note_s.clone());
                                    let _ = tx_prog.send(UiMsg::LiveBytes(bytes_done));
                                    if done == total || last_ui.get().elapsed().as_millis() >= 120 {
                                        last_ui.set(std::time::Instant::now());
                                        let saved_s = if acc_saved.get() > 0 {
                                            format!("−{}", iec(acc_saved.get() as u128))
                                        } else if acc_saved.get() < 0 {
                                            format!("+{}", iec(acc_saved.get().unsigned_abs()))
                                        } else {
                                            "0 B".into()
                                        };
                                        let _ = tx_prog.send(UiMsg::QueueProgress {
                                            root_key: root_key_prog.clone(),
                                            progress: frac,
                                            note: note_s,
                                        });
                                        let _ = weak_prog.upgrade_in_event_loop(move |u| {
                                            u.set_progress(frac);
                                            u.set_bytes(
                                                format!(
                                                    "{} / {}",
                                                    iec(bytes_done),
                                                    iec(total_bytes)
                                                )
                                                .into(),
                                            );
                                            u.set_verified_saved(saved_s.into());
                                            u.set_job_text(
                                                if metrics::is_english() {
                                                    format!("{done} / {total} files verified")
                                                } else {
                                                    format!("{done} / {total} file terverifikasi")
                                                }
                                                .into(),
                                            );
                                            u.invoke_ready();
                                        });
                                    }
                                },
                            );

                            match run_res {
                                Ok(sum) => {
                                    let en = metrics::is_english();
                                    let saved_u = sum.before_bytes.saturating_sub(sum.after_bytes);
                                    let pct = if sum.before_bytes > 0 {
                                        (saved_u as f64 / sum.before_bytes as f64 * 100.0).round()
                                            as u32
                                    } else {
                                        0
                                    };
                                    let is_comp = effective_method.is_some();
                                    let m_lbl = effective_method.unwrap_or("WOF");
                                    let notice_msg = if sum.skipped_by_user {
                                        let skip_note = if en {
                                            format!(
                                                "Skipped by user ({} files completed)",
                                                sum.verified
                                            )
                                        } else {
                                            format!(
                                                "Dilewati pengguna ({} file selesai)",
                                                sum.verified
                                            )
                                        };
                                        lq_bg.mark_failed(&job.game_id, skip_note.clone());
                                        format!("{}: {skip_note}", job.title)
                                    } else {
                                        let row_summary = if is_comp
                                            && sum.verified == 0
                                            && sum.skipped > 0
                                        {
                                            if en {
                                                format!(
                                                    "Already dense · {} files skipped",
                                                    sum.skipped
                                                )
                                            } else {
                                                format!(
                                                    "Sudah padat · {} file dilewati",
                                                    sum.skipped
                                                )
                                            }
                                        } else if is_comp {
                                            if en {
                                                format!(
                                                    "Saved {} ({pct}%) · SHA-256 ✓",
                                                    iec(u128::from(saved_u))
                                                )
                                            } else {
                                                format!(
                                                    "Hemat {} ({pct}%) · SHA-256 ✓",
                                                    iec(u128::from(saved_u))
                                                )
                                            }
                                        } else if en {
                                            format!(
                                                "Decompressed {} files · SHA-256 ✓",
                                                sum.verified
                                            )
                                        } else {
                                            format!("Dekompresi {} file · SHA-256 ✓", sum.verified)
                                        };
                                        lq_bg.mark_done(&job.game_id, row_summary);
                                        let notif_title = if en {
                                            format!("GameSqueeze · {} finished", job.title)
                                        } else {
                                            format!("GameSqueeze · {} selesai", job.title)
                                        };
                                        let skip_suffix = if sum.skipped > 0 {
                                            if en {
                                                format!(" · {} already dense", sum.skipped)
                                            } else {
                                                format!(" · {} sudah padat", sum.skipped)
                                            }
                                        } else {
                                            String::new()
                                        };
                                        let notif_body = if is_comp
                                            && sum.verified == 0
                                            && sum.skipped > 0
                                        {
                                            if en {
                                                format!(
                                                    "Already dense · {} files skipped ({m_lbl}) — cannot be reduced further",
                                                    sum.skipped
                                                )
                                            } else {
                                                format!(
                                                    "Sudah padat · {} file dilewati ({m_lbl}) — tidak bisa diperkecil lagi",
                                                    sum.skipped
                                                )
                                            }
                                        } else if is_comp {
                                            if en {
                                                format!(
                                                    "Saved {} ({pct}%) · {} → {} · {m_lbl}{skip_suffix} · Integrity verified ✓",
                                                    iec(u128::from(saved_u)),
                                                    iec(u128::from(sum.before_bytes)),
                                                    iec(u128::from(sum.after_bytes))
                                                )
                                            } else {
                                                format!(
                                                    "Hemat {} ({pct}%) · {} → {} · {m_lbl}{skip_suffix} · Integritas terverifikasi ✓",
                                                    iec(u128::from(saved_u)),
                                                    iec(u128::from(sum.before_bytes)),
                                                    iec(u128::from(sum.after_bytes))
                                                )
                                            }
                                        } else if en {
                                            format!(
                                                "Decompressed {} files · {} → {} · Integrity verified ✓",
                                                sum.verified,
                                                iec(u128::from(sum.before_bytes)),
                                                iec(u128::from(sum.after_bytes))
                                            )
                                        } else {
                                            format!(
                                                "Dekompresi {} file · {} → {} · Integritas terverifikasi ✓",
                                                sum.verified,
                                                iec(u128::from(sum.before_bytes)),
                                                iec(u128::from(sum.after_bytes))
                                            )
                                        };
                                        if desktop::should_notify(notify_done, mode) {
                                            desktop::notify_balloon(&notif_title, &notif_body);
                                        }
                                        notif_body
                                    };
                                    // Fast single-game re-inspect so row, Hero Gauge, and Top Compressed update live!
                                    let excluded = engine::effective_exclusions(&db);
                                    let gskipped =
                                        store::load_game_wof_skipped_by_fid(&db, &job.game_id);
                                    let skip_m = effective_method
                                        .or_else(|| updates::last_method(&db, &job.game_id))
                                        .unwrap_or("LZX");
                                    let outcome = catalog::inspect_with_cache(
                                        &job.root,
                                        &excluded,
                                        None,
                                        None,
                                        Some(&gskipped),
                                        skip_m,
                                        job.is_hdd,
                                        if job.is_hdd { 1 } else { 4 },
                                        None,
                                    );
                                    let mut updated_g = outcome.game;
                                    if let Ok((m, r)) = engine::managed_from_walk(
                                        &db,
                                        &updated_g.id,
                                        &updated_g.wof_files,
                                    ) {
                                        updated_g.managed = m;
                                        updated_g.restore = r;
                                    }
                                    updated_g.wof_files.clear();
                                    if let Some((t, p, aid, bld, lex, eh)) =
                                        game_meta.get(&job.game_id)
                                    {
                                        updated_g.title = t.clone();
                                        updated_g.platform = p.clone();
                                        updated_g.app_id = aid.clone();
                                        updated_g.build = bld.clone();
                                        updated_g.launch_exe = lex.clone();
                                        updated_g.engine_hint = eh.clone();
                                    } else {
                                        updated_g.title = job.title.clone();
                                    }
                                    if let Ok(info) = updates::detect(
                                        &db,
                                        &updated_g.id,
                                        updated_g.build.as_deref(),
                                        updated_g.candidates,
                                    ) {
                                        updated_g.update_info = info;
                                    }
                                    let ds_sources = direct_storage::bundled_sources();
                                    let doc = direct_storage::match_source(
                                        ds_sources,
                                        &updated_g.platform,
                                        updated_g.app_id.as_deref(),
                                        updated_g.build.as_deref(),
                                    );
                                    updated_g.ds = direct_storage::classify(
                                        updated_g.hints.clone(),
                                        doc,
                                        !updated_g.incomplete,
                                        None,
                                    );
                                    updated_g.recent_jobs =
                                        store::recent_game_jobs(&db, &updated_g.id, 3);
                                    let _ = store::save_scan_batch(
                                        &mut db,
                                        std::slice::from_ref(&updated_g),
                                        &[(updated_g.id.clone(), outcome.wof_delta)],
                                        &[(updated_g.id.clone(), outcome.wof_skipped_delta)],
                                        1,
                                        false,
                                    );
                                    let recent_opt = store::history(&db).ok();
                                    let _ = tx_bg.send(UiMsg::GameUpdated {
                                        game: Box::new(updated_g),
                                    });
                                    let _ = tx_bg.send(UiMsg::QueueSync);
                                    let _ = weak.upgrade_in_event_loop(move |u| {
                                        u.set_notice(notice_msg.into());
                                        if let Some(hist) = recent_opt {
                                            apply_history_ui(&u, hist);
                                        }
                                        u.invoke_ready();
                                    });
                                }
                                Err(e) if e.to_string().contains("DISK_BUSY_DEFER") => {
                                    // Physical disk became busy mid-run -> defer cleanly & jump to other drives!
                                    lq_bg.defer_job(
                                        &job.game_id,
                                        if metrics::is_english() {
                                            format!("Deferred · {} busy (gaming)", job.drive)
                                        } else {
                                            format!("Tunda · {} sibuk (gaming)", job.drive)
                                        },
                                    );
                                    let _ = tx_bg.send(UiMsg::QueueSync);
                                    let msg = if metrics::is_english() {
                                        format!(
                                            "{} deferred (game running on {}); switching to other drives…",
                                            job.title, job.drive
                                        )
                                    } else {
                                        format!(
                                            "{} ditunda otomatis (sedang main di {}); lanjut ke drive lain…",
                                            job.title, job.drive
                                        )
                                    };
                                    let _ = weak.upgrade_in_event_loop(move |u| {
                                        u.set_notice(msg.into());
                                        u.invoke_ready();
                                    });
                                }
                                Err(e) => {
                                    lq_bg.mark_failed(&job.game_id, e.to_string());
                                    let _ = tx_bg.send(UiMsg::QueueSync);
                                    let msg = format!("{}: {e}", job.title);
                                    let _ = weak.upgrade_in_event_loop(move |u| {
                                        u.set_notice(msg.into());
                                        u.invoke_ready();
                                    });
                                }
                            }
                        }
                        Err(e) => {
                            lq_bg.mark_failed(&job.game_id, e.to_string());
                            let _ = tx_bg.send(UiMsg::QueueSync);
                            let msg = format!("{}: {e}", job.title);
                            let _ = weak.upgrade_in_event_loop(move |u| {
                                u.set_notice(msg.into());
                                u.invoke_ready();
                            });
                        }
                    }

                    // Reset single-item skip signal (3) after finishing/skipping active item
                    if sig_bg.load(Ordering::Acquire) == 3 {
                        sig_bg.store(0, Ordering::Release);
                    }
                }

                active_bg.store(false, std::sync::atomic::Ordering::Release);
                // Close lost-wakeup gap: if a new job became Pending right before `active_bg` cleared, re-kick.
                let snap_end = lq_bg.snapshot();
                let has_pending_left = !qflag_bg.load(Ordering::Acquire)
                    && sig_bg.load(Ordering::Acquire) != 2
                    && snap_end
                        .iter()
                        .any(|j| j.state == queue::LiveJobState::Pending);
                let def_left = snap_end
                    .iter()
                    .filter(|j| j.state == queue::LiveJobState::Deferred)
                    .count() as i32;
                let _ = tx_bg.send(UiMsg::QueueSync);
                if has_pending_left {
                    let _ = tx_bg.send(UiMsg::ReKickLiveQueue);
                }
                let _ = weak.upgrade_in_event_loop(move |u| {
                    if !has_pending_left {
                        u.set_running(false);
                        u.set_stopping(false);
                        u.set_paused(false);
                        u.set_gaming_wait(false);
                        u.set_active_job_drive("".into());
                        u.set_eta("—".into());
                        u.set_rate("—".into());
                        if def_left > 0 {
                            u.set_notice(
                                if metrics::is_english() {
                                    format!(
                                        "{def_left} job(s) deferred while gaming — will auto-resume when game closes."
                                    )
                                } else {
                                    format!(
                                        "{def_left} antrean ditunda karena disk sibuk (gaming) — lanjut otomatis setelah game ditutup."
                                    )
                                }
                                .into(),
                            );
                        }
                    }
                    u.invoke_ready();
                    if qflag_bg.load(std::sync::atomic::Ordering::Acquire) {
                        let _ = slint::quit_event_loop();
                    }
                });
            });
        })
    };
    *kick_slot.borrow_mut() = Some(kick_live_worker.clone());

    let enqueue_by_key = {
        let data_eq = library.clone();
        let lq_eq = live_queue.clone();
        let kick_eq = kick_live_worker.clone();
        let live_active_eq = live_worker_running.clone();
        Rc::new(
            move |u: &AppWindow, key: &str, method_opt: Option<&'static str>, allow_ds: bool| {
                if u.get_busy() || (u.get_running() && !live_active_eq.load(Ordering::Acquire)) {
                    u.set_notice(
                        if metrics::is_english() {
                            "Wait for the active batch or review operation to finish first."
                        } else {
                            "Tunggu operasi batch atau tinjauan aktif selesai terlebih dahulu."
                        }
                        .into(),
                    );
                    return;
                }
                let maybe_game = data_eq
                    .borrow()
                    .iter()
                    .find(|g| g.path.to_string_lossy() == key)
                    .cloned();
                let Some(g) = maybe_game else { return };
                let topo = storage::drive_topology(&g.drive);
                let job = queue::LiveJob {
                    game_id: if g.id.is_empty() {
                        key.to_owned()
                    } else {
                        g.id.clone()
                    },
                    title: g.title.clone(),
                    root: g.path.clone(),
                    drive: g.drive.clone(),
                    disk_key: topo.disk_key,
                    is_hdd: topo.is_hdd,
                    method: method_opt,
                    allow_ds,
                    state: queue::LiveJobState::Pending,
                    progress: 0.0,
                    note: String::new(),
                };
                if lq_eq.enqueue(job) {
                    kick_eq(u);
                }
            },
        )
    };

    {
        let weak_qc = ui.as_weak();
        let enq = enqueue_by_key.clone();
        ui.on_quick_compress(move |key, allow_ds| {
            let Some(u) = weak_qc.upgrade() else { return };
            let m_idx = u.get_method();
            let method = if m_idx == 4 {
                Some("SMART")
            } else {
                Some(compact::MODES.get(m_idx as usize).copied().unwrap_or("LZX"))
            };
            enq(&u, key.as_str(), method, allow_ds);
        });
    }
    {
        let weak_qrc = ui.as_weak();
        let data_qrc = library.clone();
        let enq = enqueue_by_key.clone();
        ui.on_quick_recompress(move |key| {
            let Some(u) = weak_qrc.upgrade() else { return };
            let (last_m, is_ds) = data_qrc
                .borrow()
                .iter()
                .find(|g| g.path.to_string_lossy() == key.as_str())
                .map(|g| {
                    (
                        g.update_info.last_method.clone(),
                        !g.hints.is_empty() || g.ds.doc.is_some(),
                    )
                })
                .unwrap_or((None, false));
            let method = last_m
                .as_deref()
                .and_then(|lm| compact::MODES.iter().copied().find(|m| *m == lm))
                .or_else(|| compact::MODES.get(u.get_method() as usize).copied())
                .unwrap_or("LZX");
            enq(&u, key.as_str(), Some(method), is_ds);
        });
    }
    {
        let weak_qr = ui.as_weak();
        let enq = enqueue_by_key.clone();
        ui.on_quick_restore(move |key| {
            if let Some(u) = weak_qr.upgrade() {
                enq(&u, key.as_str(), None, true);
            }
        });
    }
    {
        let weak_cg = ui.as_weak();
        let lq_cg = live_queue.clone();
        let data_cg = library.clone();
        let sig_cg = live_signal.clone();
        let sync_cg = sync_live_queue_ui.clone();
        ui.on_cancel_game(move |key| {
            let Some(u) = weak_cg.upgrade() else { return };
            let gid = data_cg
                .borrow()
                .iter()
                .find(|g| g.path.to_string_lossy() == key.as_str())
                .map(|g| {
                    if g.id.is_empty() {
                        key.to_string()
                    } else {
                        g.id.clone()
                    }
                })
                .unwrap_or_else(|| key.to_string());
            if lq_cg.remove_waiting(&gid) {
                sync_cg(&u);
            } else if lq_cg.is_active(&gid) {
                // Gracefully stop current game after active file finishes
                sig_cg.store(3, Ordering::Release);
                u.set_stopping(true);
            }
        });
    }
    {
        let weak_all = ui.as_weak();
        let data_all = library.clone();
        let lq_all = live_queue.clone();
        let kick_all = kick_live_worker.clone();
        let live_active_all = live_worker_running.clone();
        ui.on_compress_safe_all(move || {
            let Some(u) = weak_all.upgrade() else { return };
            if u.get_busy() || (u.get_running() && !live_active_all.load(Ordering::Acquire)) {
                return;
            }
            let scope = u.get_scope().to_string();
            let m_idx = u.get_method();
            let method = if m_idx == 4 {
                Some("SMART")
            } else {
                Some(compact::MODES.get(m_idx as usize).copied().unwrap_or("LZX"))
            };
            let mut topo_cache: std::collections::HashMap<String, storage::DriveTopology> =
                std::collections::HashMap::new();
            let mut enqueued_any = false;
            {
                let games = data_all.borrow();
                for g in games.iter().filter(|g| {
                    g.ready() && (scope.is_empty() || g.drive.eq_ignore_ascii_case(&scope))
                }) {
                    let key_str = g.path.to_string_lossy().into_owned();
                    let topo = topo_cache
                        .entry(g.drive.clone())
                        .or_insert_with(|| storage::drive_topology(&g.drive));
                    let job = queue::LiveJob {
                        game_id: if g.id.is_empty() {
                            key_str
                        } else {
                            g.id.clone()
                        },
                        title: g.title.clone(),
                        root: g.path.clone(),
                        drive: g.drive.clone(),
                        disk_key: topo.disk_key.clone(),
                        is_hdd: topo.is_hdd,
                        method,
                        allow_ds: false,
                        state: queue::LiveJobState::Pending,
                        progress: 0.0,
                        note: String::new(),
                    };
                    if lq_all.enqueue(job) {
                        enqueued_any = true;
                    }
                }
            }
            if enqueued_any {
                kick_all(&u);
            }
        });
    }
    {
        let weak_m = ui.as_weak();
        let data_m = library.clone();
        let worker_m = worker.clone();
        let tx_m = ui_msg_tx.clone();
        let scan_gen_m = scan_gen.clone();
        let ana_gen_m = analyze_gen.clone();
        ui.on_set_method(move |idx| {
            let Some(u) = weak_m.upgrade() else { return };
            let expected_ana_gen = ana_gen_m.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
            let expected_gen = scan_gen_m.load(std::sync::atomic::Ordering::Acquire);
            worker_m.cancel_idle_analysis();
            u.set_analyzing(false);
            let pref_id = if idx == 4 { 28 } else { 12 + idx };
            u.invoke_preference(pref_id);
            let method = compact::MODES.get(idx as usize).copied().unwrap_or("LZX");
            let targets: Vec<(String, std::sync::Arc<Vec<estimate::Candidate>>)> = data_m
                .borrow()
                .iter()
                .filter(|g| {
                    g.ready_ignoring_ds()
                        && !g.id.is_empty()
                        && estimate::has_sampleable_candidate(&g.candidate_list)
                })
                .map(|g| (g.id.clone(), g.candidate_list.clone()))
                .collect();
            if targets.is_empty() {
                u.invoke_refresh();
                return;
            }
            let tx = tx_m.clone();
            let weak = u.as_weak();
            let ana_gen_bg = ana_gen_m.clone();
            worker_m.send(move |worker_db| {
                let mut updates = Vec::with_capacity(targets.len());
                let mut need_reanalyze = false;
                for (gid, cands) in targets {
                    if ana_gen_bg.load(std::sync::atomic::Ordering::Acquire) != expected_ana_gen {
                        return;
                    }
                    let fp = estimate::fingerprint(&cands);
                    let lookup = worker_db
                        .as_ref()
                        .and_then(|db| estimate::load_cache_status(db, &gid, &fp, method).ok())
                        .unwrap_or(estimate::CacheLookup::Miss);
                    if matches!(lookup, estimate::CacheLookup::Miss) {
                        need_reanalyze = true;
                    }
                    updates.push((gid, lookup));
                }
                if tx
                    .send(UiMsg::MethodEstimatesLoaded {
                        expected_gen,
                        expected_ana_gen,
                        updates,
                        need_reanalyze,
                    })
                    .is_ok()
                {
                    let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
                }
            });
        });
    }
    {
        let weak_pd = ui.as_weak();
        let lq_pd = live_queue.clone();
        let data_pd = library.clone();
        let polling_pd = Arc::new(std::sync::atomic::AtomicBool::new(false));
        ui.on_poll_deferred(move || {
            let Some(u) = weak_pd.upgrade() else { return };
            if !lq_pd.has_deferred() || u.get_running() {
                return;
            }
            if polling_pd
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return;
            }
            let roots: Vec<PathBuf> = data_pd
                .borrow()
                .iter()
                .filter(|g| !g.offline)
                .map(|g| g.path.clone())
                .collect();
            let defer_ssd = u.get_defer_busy_ssd();
            let lq_bg = lq_pd.clone();
            let weak_bg = u.as_weak();
            let flag_bg = polling_pd.clone();
            let tx_pd = ui_msg_tx.clone();
            std::thread::spawn(move || {
                let busy = engine::active_gaming_disks(&roots);
                let can_resume = lq_bg.snapshot().iter().any(|j| {
                    j.state == queue::LiveJobState::Deferred
                        && (!busy.contains(&j.disk_key) || (!j.is_hdd && !defer_ssd))
                });
                flag_bg.store(false, Ordering::Release);
                if can_resume && tx_pd.send(UiMsg::ReKickLiveQueue).is_ok() {
                    let _ = weak_bg.upgrade_in_event_loop(|u| u.invoke_ready());
                }
            });
        });
    }

    // Custom Scan Folders & Non-Launcher Detector Callbacks
    {
        let weak_cf = ui.as_weak();
        let worker_cf = worker.clone();
        ui.on_add_custom_folder(move || {
            let Some(u) = weak_cf.upgrade() else { return };
            let en = metrics::is_english();
            if let Some(dir) = rfd::FileDialog::new()
                .set_title(if en {
                    "Select custom game folder or collection root"
                } else {
                    "Pilih folder game atau koleksi game Non-Launcher"
                })
                .pick_folder()
            {
                let weak = u.as_weak();
                worker_cf.send(move |worker_db| {
                    let res = worker_db
                        .as_ref()
                        .and_then(|db| store::add_custom_scan_root(db, &dir).ok())
                        .or_else(|| {
                            store::connect()
                                .ok()
                                .and_then(|db| store::add_custom_scan_root(&db, &dir).ok())
                        });
                    if let Some(list) = res {
                        let cnt = list.len() as i32;
                        let _ = weak.upgrade_in_event_loop(move |u| {
                            u.set_custom_folder_count(cnt);
                            u.invoke_scan(false);
                        });
                    }
                });
            }
        });
    }
    {
        let weak_rm = ui.as_weak();
        let worker_rm = worker.clone();
        ui.on_remove_custom_folder(move |path_s| {
            let Some(u) = weak_rm.upgrade() else { return };
            let p = PathBuf::from(path_s.as_str());
            let weak = u.as_weak();
            worker_rm.send(move |worker_db| {
                let res = worker_db
                    .as_ref()
                    .and_then(|db| store::remove_custom_scan_root(db, &p).ok())
                    .or_else(|| {
                        store::connect()
                            .ok()
                            .and_then(|db| store::remove_custom_scan_root(&db, &p).ok())
                    });
                if let Some(list) = res {
                    let cnt = list.len() as i32;
                    let _ = weak.upgrade_in_event_loop(move |u| {
                        u.set_custom_folder_count(cnt);
                        u.invoke_scan(false);
                    });
                }
            });
        });
    }
    {
        let weak_rs = ui.as_weak();
        ui.on_rescan_custom(move || {
            if let Some(u) = weak_rs.upgrade() {
                u.invoke_scan(false);
            }
        });
    }
    {
        let weak_fg = ui.as_weak();
        let worker_fg = worker.clone();
        ui.on_force_game(move |path_s| {
            let Some(u) = weak_fg.upgrade() else { return };
            let p = PathBuf::from(path_s.as_str());
            let weak = u.as_weak();
            worker_fg.send(move |worker_db| {
                let ok = worker_db
                    .as_ref()
                    .and_then(|db| store::add_forced_game(db, &p).ok())
                    .or_else(|| {
                        store::connect()
                            .ok()
                            .and_then(|db| store::add_forced_game(&db, &p).ok())
                    })
                    .is_some();
                if ok {
                    let _ = weak.upgrade_in_event_loop(|u| u.invoke_scan(false));
                }
            });
        });
    }
    {
        let weak_ig = ui.as_weak();
        let worker_ig = worker.clone();
        ui.on_ignore_folder(move |path_s| {
            let Some(u) = weak_ig.upgrade() else { return };
            let p = PathBuf::from(path_s.as_str());
            let weak = u.as_weak();
            worker_ig.send(move |worker_db| {
                let ok = worker_db
                    .as_ref()
                    .and_then(|db| store::add_ignored_folder(db, &p).ok())
                    .or_else(|| {
                        store::connect()
                            .ok()
                            .and_then(|db| store::add_ignored_folder(&db, &p).ok())
                    })
                    .is_some();
                if ok {
                    let _ = weak.upgrade_in_event_loop(|u| u.invoke_scan(false));
                }
            });
        });
    }

    // External GitHub links (KazumaS0w0/Gamesqueeze)
    ui.on_open_url(move |url| {
        let _ = desktop::open_external_url(url.as_str());
    });

    // Live Locale Refresh (re-translates History, Recent Activity, Trends, Logs, Queue, Game recent_jobs instantly on ID <-> EN switch!)
    {
        let weak_loc = ui.as_weak();
        let data_loc = library.clone();
        let sync_loc = sync_live_queue_ui.clone();
        let worker_loc = worker.clone();
        ui.on_refresh_locale(move || {
            let Some(u) = weak_loc.upgrade() else { return };
            let scope = u.get_scope().to_string();
            let game_ids: Vec<String> = data_loc
                .borrow()
                .iter()
                .filter(|g| !g.id.is_empty())
                .map(|g| g.id.clone())
                .collect();
            let en = metrics::is_english();
            for g in data_loc.borrow_mut().iter_mut() {
                if g.offline {
                    g.block_reason = Some(
                        if en {
                            "Offline drive or folder unreachable"
                        } else {
                            "Drive offline atau folder tidak terjangkau"
                        }
                        .into(),
                    );
                }
            }
            sync_logs_ui(&u, true);
            sync_loc(&u);
            u.set_notice("".into());
            u.set_update_status("".into());
            u.invoke_refresh();

            let weak = u.as_weak();
            let (tx_r, rx_r) = std::sync::mpsc::channel::<Vec<(String, Vec<String>)>>();
            let data_apply = data_loc.clone();
            worker_loc.send(move |worker_db| {
                let db_owned;
                let db_opt = match worker_db.as_ref() {
                    Some(db) => Some(db),
                    None => {
                        db_owned = store::connect().ok();
                        db_owned.as_ref()
                    }
                };
                if let Some(db) = db_opt {
                    let hist = store::history(db).ok();
                    let drv = (!scope.is_empty()).then_some(scope.as_str());
                    let trend = store::trend_for_drive(db, drv).ok();
                    let recent_map: Vec<(String, Vec<String>)> = game_ids
                        .into_iter()
                        .map(|id| {
                            let jobs = store::recent_game_jobs(db, &id, 3);
                            (id, jobs)
                        })
                        .collect();
                    let _ = tx_r.send(recent_map);
                    let _ = weak.upgrade_in_event_loop(move |u| {
                        if let Some(h) = hist {
                            apply_history_ui(&u, h);
                        }
                        if let Some((has_any, days)) = trend {
                            apply_trends_ui(&u, has_any, &days);
                        }
                        u.invoke_refresh();
                    });
                }
            });
            // Apply updated per-game recent_jobs once worker finishes without blocking UI
            let weak_jobs = u.as_weak();
            let mut tries = 0u8;
            let timer = Rc::new(slint::Timer::default());
            let timer_ref = timer.clone();
            timer.start(
                slint::TimerMode::Repeated,
                std::time::Duration::from_millis(60),
                move || {
                    tries = tries.saturating_add(1);
                    match rx_r.try_recv() {
                        Ok(pairs) => {
                            timer_ref.stop();
                            {
                                let mut games = data_apply.borrow_mut();
                                for (id, jobs) in pairs {
                                    if let Some(g) = games.iter_mut().find(|g| g.id == id) {
                                        g.recent_jobs = jobs;
                                    }
                                }
                            }
                            if let Some(u) = weak_jobs.upgrade() {
                                u.invoke_refresh();
                            }
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) | Err(_) if tries > 50 => {
                            timer_ref.stop();
                        }
                        Err(_) => (),
                    }
                },
            );
        });
    }

    // One-time Tutorial dismiss persistence (always saved on first close/skip/finish)
    {
        let weak_tut = ui.as_weak();
        ui.on_dismiss_tutorial(move |_| {
            if let Some(u) = weak_tut.upgrade() {
                u.invoke_preference(34);
            }
        });
    }

    // GitHub Auto-Update callbacks
    let latest_release: Arc<Mutex<Option<self_update::ReleaseInfo>>> = Arc::new(Mutex::new(None));
    let staged_exe: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
    {
        let weak_cu = ui.as_weak();
        let rel_slot = latest_release.clone();
        ui.on_check_update(move || {
            let Some(u) = weak_cu.upgrade() else { return };
            u.set_update_stage(1);
            u.set_update_status(
                if metrics::is_english() {
                    "Checking GitHub Releases (KazumaS0w0/Gamesqueeze)…"
                } else {
                    "Memeriksa rilis terbaru di GitHub (KazumaS0w0/Gamesqueeze)…"
                }
                .into(),
            );
            let weak = u.as_weak();
            let rel_rc = rel_slot.clone();
            let (tx_u, rx_u) =
                std::sync::mpsc::channel::<Result<Option<self_update::ReleaseInfo>, String>>();
            std::thread::spawn(move || {
                let res = self_update::check_latest(env!("CARGO_PKG_VERSION"));
                let _ = tx_u.send(res);
                let _ = weak.upgrade_in_event_loop(move |u| {
                    let en = metrics::is_english();
                    match rx_u.recv() {
                        Ok(Ok(Some(info))) => {
                            let ver = info.version.clone();
                            let notes: String =
                                info.notes.lines().take(3).collect::<Vec<_>>().join(" · ");
                            *lock_unpoison(&rel_rc) = Some(info);
                            u.set_update_stage(2);
                            u.set_update_available_ver(ver.as_str().into());
                            u.set_update_notes(notes.into());
                            u.set_update_status(
                                if en {
                                    format!("New version v{ver} is available!")
                                } else {
                                    format!("Versi baru v{ver} tersedia untuk diunduh!")
                                }
                                .into(),
                            );
                        }
                        Ok(Ok(None)) => {
                            u.set_update_stage(5);
                            u.set_update_status(
                                if en {
                                    format!(
                                        "Up to date (v{} is the latest version).",
                                        env!("CARGO_PKG_VERSION")
                                    )
                                } else {
                                    format!("Sudah versi terbaru (v{}).", env!("CARGO_PKG_VERSION"))
                                }
                                .into(),
                            );
                        }
                        Ok(Err(e)) => {
                            u.set_update_stage(6);
                            u.set_update_status(e.into());
                        }
                        Err(_) => {
                            u.set_update_stage(6);
                        }
                    }
                });
            });
        });
    }
    {
        let weak_du = ui.as_weak();
        let rel_slot = latest_release.clone();
        let staged_slot = staged_exe.clone();
        ui.on_download_update(move || {
            let Some(u) = weak_du.upgrade() else { return };
            let Some(info) = lock_unpoison(&rel_slot).clone() else {
                return;
            };
            u.set_update_stage(3);
            u.set_update_progress(0.05);
            u.set_update_status(
                if metrics::is_english() {
                    format!("Downloading v{}…", info.version)
                } else {
                    format!("Mengunduh v{}…", info.version)
                }
                .into(),
            );
            let weak = u.as_weak();
            let staged_rc = staged_slot.clone();
            let (tx_d, rx_d) = std::sync::mpsc::channel::<Result<PathBuf, String>>();
            std::thread::spawn(move || {
                let dest = std::env::temp_dir().join("GameSqueeze-update");
                let w_p = weak.clone();
                let mut last_tick =
                    std::time::Instant::now() - std::time::Duration::from_millis(100);
                let mut last_frac: f32 = -1.0;
                let res = self_update::download_update(&info, &dest, |dl, tot| {
                    if tot > 0 {
                        let frac = (dl as f32 / tot as f32).clamp(0.0, 1.0);
                        if dl == tot
                            || last_tick.elapsed().as_millis() >= 80
                            || (frac - last_frac).abs() >= 0.01
                        {
                            last_tick = std::time::Instant::now();
                            last_frac = frac;
                            let _ = w_p.upgrade_in_event_loop(move |u| u.set_update_progress(frac));
                        }
                    }
                });
                let _ = tx_d.send(res);
                let _ = weak.upgrade_in_event_loop(move |u| {
                    let en = metrics::is_english();
                    match rx_d.recv() {
                        Ok(Ok(path)) => {
                            *lock_unpoison(&staged_rc) = Some(path);
                            u.set_update_stage(4);
                            u.set_update_progress(1.0);
                            u.set_update_status(
                                if en {
                                    "Update downloaded & verified ✓ Ready to install and restart."
                                } else {
                                    "Pembaruan diunduh & terverifikasi ✓ Siap dipasang dan restart."
                                }
                                .into(),
                            );
                        }
                        Ok(Err(e)) => {
                            u.set_update_stage(6);
                            u.set_update_status(e.into());
                        }
                        Err(_) => {
                            u.set_update_stage(6);
                        }
                    }
                });
            });
        });
    }
    {
        let weak_au = ui.as_weak();
        let staged_slot = staged_exe.clone();
        ui.on_apply_update(move || {
            let Some(u) = weak_au.upgrade() else { return };
            let Some(path) = lock_unpoison(&staged_slot).clone() else {
                return;
            };
            match self_update::apply_update_and_relaunch(&path, u.get_running()) {
                Ok(()) => {
                    let _ = slint::quit_event_loop();
                }
                Err(e) => {
                    u.set_update_stage(6);
                    u.set_update_status(e.into());
                }
            }
        });
    }

    // Non-blocking startup auto-update check (max once per 24h; skipped when started hidden in --tray)
    if !silent
        && let Ok(db) = store::connect()
        && store::bool_setting(&db, "auto_update", true)
    {
        let now_s = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let last_chk = store::get_setting(&db, "last_update_check")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        if now_s.saturating_sub(last_chk) >= 86_400 {
            let _ = store::set_setting(&db, "last_update_check", &now_s.to_string());
            let weak_bg = ui.as_weak();
            let rel_bg = latest_release.clone();
            std::thread::spawn(move || {
                if let Ok(Some(info)) = self_update::check_latest(env!("CARGO_PKG_VERSION")) {
                    let ver = info.version.clone();
                    let notes: String = info.notes.lines().take(3).collect::<Vec<_>>().join(" · ");
                    *lock_unpoison(&rel_bg) = Some(info);
                    let _ = weak_bg.upgrade_in_event_loop(move |u| {
                        if u.get_update_stage() == 0 {
                            u.set_update_available_ver(ver.as_str().into());
                            u.set_update_notes(notes.into());
                            u.set_update_stage(2);
                            u.set_update_status(
                                if metrics::is_english() {
                                    format!("New version v{ver} available on GitHub!")
                                } else {
                                    format!("Versi baru v{ver} tersedia di GitHub!")
                                }
                                .into(),
                            );
                        }
                    });
                }
            });
        }
    }

    let res = desktop::run(&ui, instance, silent);
    applog::clear_ui_notifier();
    applog::info(
        applog::Category::App,
        Some("Shutdown"),
        "GameSqueeze ditutup secara bersih",
    );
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
fn drive_totals_aggregate_all_summary_fields() {
    let c1 = Game {
        drive: "C:".into(),
        size: 10,
        allocated: 8,
        saved: 2,
        estimate: Some(3),
        ..Default::default()
    };
    let d1 = Game {
        drive: "D:".into(),
        size: 20,
        allocated: 18,
        ..Default::default()
    };
    let c2 = Game {
        drive: "C:".into(),
        size: 5,
        allocated: 3,
        saved: 2,
        ..Default::default()
    };
    let stats = aggregate_drive_stats([&c1, &d1, &c2]);
    assert_eq!(stats.get("C:").copied(), Some((15, 11, 4, 3, true)));
    assert_eq!(stats.get("D:").copied(), Some((20, 18, 0, 0, false)));
}

#[test]
fn game_sort_modes_keep_their_ordering() {
    let alpha = Game {
        id: "a".into(),
        title: "Alpha".into(),
        size: 30,
        saved: 5,
        estimate: Some(10),
        ..Default::default()
    };
    let beta = Game {
        id: "b".into(),
        title: "Beta".into(),
        size: 50,
        saved: 2,
        ..Default::default()
    };
    let gamma = Game {
        id: "c".into(),
        title: "Gamma".into(),
        size: 40,
        saved: 9,
        estimate: Some(20),
        ..Default::default()
    };
    let sorted_ids = |sort_mode| {
        let mut items = vec![
            (&alpha, alpha.title.to_lowercase()),
            (&beta, beta.title.to_lowercase()),
            (&gamma, gamma.title.to_lowercase()),
        ];
        sort_filtered_games(&mut items, sort_mode);
        items
            .into_iter()
            .map(|(game, _)| game.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(sorted_ids(1), vec!["c", "a", "b"]);
    assert_eq!(sorted_ids(2), vec!["c", "a", "b"]);
    assert_eq!(sorted_ids(3), vec!["a", "b", "c"]);
    assert_eq!(sorted_ids(0), vec!["b", "c", "a"]);
}

fn fs_first_large_sample(root: &Path) -> Option<PathBuf> {
    let mut stack = vec![root.to_owned()];
    let mut best: Option<(u64, PathBuf)> = None;
    let mut visited = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            visited += 1;
            if visited > 1500 {
                break;
            }
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                if !engine::segment_excluded(&entry.file_name()) {
                    stack.push(entry.path());
                }
            } else if ft.is_file() {
                let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if len >= (1 << 20)
                    && engine::eligible(
                        entry.path().strip_prefix(root).unwrap_or(Path::new("")),
                        len,
                    )
                    && best.as_ref().is_none_or(|(b, _)| len > *b)
                {
                    best = Some((len, entry.path()));
                }
            }
        }
    }
    best.map(|(_, p)| p)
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
    slint::select_bundled_translation("id").unwrap();
    metrics::set_english_locale(false);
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
        click(80., 736.);
        assert_eq!(app.get_page(), 5);
        click(668., 456.);
        assert_eq!(choice.get(), 6);
        click(622., 80.);
        assert_eq!(app.get_settings_tab(), 2);
        for i in 0..5 {
            click(311. + 114. * i as f32, 255.);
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
                    pixel(225, 56),
                    [[10, 13, 18], [11, 15, 23], [0, 0, 0], [243, 246, 250]][i as usize]
                );
            }
            let background = pixel(14, 105);
            assert!(
                (94..118).any(|y| (18..40).any(|x| pixel(x, y) != background)),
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
        // Click Antrean sidebar item (WORKSPACE list)
        click(110., 250.);
        assert_eq!(app.get_page(), 9);
        app.set_page(0);
        // Click Top Bar Status Pill (1180px window; shifted left of 120px frameless window caption controls)
        click(994., 26.);
        assert_eq!(app.get_page(), 9);
        click(1088., 552.);
        assert_eq!(app.get_queue().row_data(1).unwrap().name, "Gamma");
        click(1046., 552.);
        assert_eq!(app.get_queue().row_data(0).unwrap().name, "Test");
        click(1046., 604.);
        assert_eq!(app.get_queue().row_data(1).unwrap().name, "Beta");
        assert_eq!(jobs.next(), Some(1));
        click(1088., 552.);
        assert_eq!(app.get_queue().row_data(1).unwrap().name, "Beta");
        assert_eq!(jobs.next(), Some(2));
        let mut live = monitor::Live::new(4194304);
        live.done = 1048576;
        live.refresh(&app);
        assert_eq!(app.get_chart().row_count(), 1);
        assert_eq!(app.get_eta(), "00:03");
        app.invoke_sample_load(false);
        app.invoke_sample_load(true);
        assert_eq!(app.get_cpu_value(), "—");
        app.invoke_sample_load(true);
        assert_eq!(app.get_cpu_chart().row_count(), 1);
        assert_eq!(app.get_write_chart().row_count(), 1);
        assert_eq!(app.get_read_chart().row_count(), 1);
        for (x, id) in [(358., 1), (427., 2), (496., 3), (289., 0)] {
            click(x, 275.);
            assert_eq!(app.get_metric(), id);
        }
        click(1016., 147.);
        assert!(app.get_paused());
        click(1016., 147.);
        assert!(!app.get_paused());
        app.set_page(1);
        let sample = Game {
            title: "Fixture".into(),
            platform: "Steam".into(),
            path: PathBuf::from(r"D:\Fixture"),
            drive: "D:".into(),
            size: 1048576,
            allocated: 1048576,
            ..Default::default()
        };
        let empty_icons = std::collections::HashMap::new();
        render(&app, &[sample], "", "", &empty_icons, &[], &[]);
        let row = app.get_games().row_data(0).unwrap();
        assert_eq!(row.saved_label, "0 B");
        assert_eq!(row.estimate_label, "—");
        assert!(row.meta.contains("Steam"));
        click(420., 344.);
        assert_eq!(app.get_view(), 1);
        assert_eq!(app.get_tiles().row_count(), 1);
        click(534., 344.);
        assert_eq!(app.get_view(), 2);
        app.set_volumes(rows(vec![Row {
            name: "D:".into(),
            can: true,
            ratio: 0.6,
            ..Default::default()
        }]));
        click(425., 402.);
        assert_eq!(app.get_page(), 2);
        click(994., 26.);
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
                &std::collections::HashMap::new(),
                &[],
                &[],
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
                    // Capture visual QA screenshots across sizes, themes, and locales into evidence/
                    capture_visual_qa(app.as_weak());
                });
            });
        });
    });
    slint::run_event_loop().unwrap();
    assert_eq!(app.get_page(), 9);
}

#[cfg(test)]
fn write_rgba_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(tag);
        out.extend_from_slice(body);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }
    let stride = (width as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * (height as usize));
    for y in 0..height as usize {
        raw.push(0);
        raw.extend_from_slice(&rgba[y * stride..(y + 1) * stride]);
    }
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.extend_from_slice(&[0x78, 0x01]);
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in &raw {
        s1 = (s1 + u32::from(b)) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    let mut offset = 0usize;
    while offset < raw.len() {
        let chunk_len = (raw.len() - offset).min(65535);
        let last = u8::from(offset + chunk_len == raw.len());
        zlib.push(last);
        let len16 = chunk_len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }
    zlib.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, png)
}

#[cfg(test)]
fn capture_visual_qa(weak: slint::Weak<AppWindow>) {
    use slint::Model;
    let app = weak.unwrap();
    let _ = slint::select_bundled_translation("id");
    app.set_in_tray(false);
    app.set_reduce(true);
    app.set_page(0);
    app.set_query("".into());
    app.set_scope("".into());
    let sample_games = vec![
        Game {
            id: "v1:1".into(),
            title: "Cyberpunk 2077".into(),
            platform: "Steam".into(),
            engine_hint: "REDengine".into(),
            drive: "D:".into(),
            path: PathBuf::from(r"D:\SteamLibrary\steamapps\common\Cyberpunk 2077"),
            size: 92 << 30,
            allocated: 62 << 30,
            saved: 30 << 30,
            eligible: 0,
            wof: 420,
            wof_logical: 86 << 30,
            candidates: 0,
            estimate: None,
            managed: true,
            restore: true,
            ..Default::default()
        },
        Game {
            id: "v3:2".into(),
            title: "Baldur's Gate 3".into(),
            platform: "GOG".into(),
            engine_hint: "Divinity 4.0".into(),
            drive: "E:".into(),
            path: PathBuf::from(r"E:\GOG Games\Baldurs Gate 3"),
            size: 138 << 30,
            allocated: 112 << 30,
            saved: 26 << 30,
            eligible: 0,
            wof: 310,
            wof_logical: 130 << 30,
            candidates: 0,
            estimate: None,
            managed: true,
            restore: true,
            ..Default::default()
        },
        Game {
            id: "v3:3".into(),
            title: "Red Dead Redemption 2".into(),
            platform: "Rockstar".into(),
            engine_hint: "RAGE Engine".into(),
            drive: "E:".into(),
            path: PathBuf::from(r"E:\Games\Red Dead Redemption 2"),
            size: 118 << 30,
            allocated: 94 << 30,
            saved: 24 << 30,
            eligible: 12 << 30,
            wof: 280,
            wof_logical: 102 << 30,
            candidates: 8,
            estimate: Some(4 << 30),
            managed: true,
            restore: true,
            ..Default::default()
        },
        Game {
            id: "v2:4".into(),
            title: "Forza Horizon 5".into(),
            platform: "Xbox".into(),
            engine_hint: "ForzaTech".into(),
            drive: "C:".into(),
            path: PathBuf::from(r"C:\XboxGames\Forza Horizon 5"),
            size: 112 << 30,
            allocated: 112 << 30,
            saved: 0,
            eligible: 96 << 30,
            candidates: 38,
            estimate: Some(34 << 30),
            hints: vec![r"Content\dstorage.dll".into()],
            ds: direct_storage::classify(
                vec![r"Content\dstorage.dll".into()],
                None,
                true,
                Some(1_700_000_000),
            ),
            ..Default::default()
        },
        Game {
            id: "v1:5".into(),
            title: "Elden Ring".into(),
            platform: "Epic".into(),
            engine_hint: "FromSoftware".into(),
            drive: "D:".into(),
            path: PathBuf::from(r"D:\Epic Games\Elden Ring"),
            size: 62 << 30,
            allocated: 62 << 30,
            saved: 0,
            eligible: 54 << 30,
            candidates: 24,
            estimate: Some(22 << 30),
            ..Default::default()
        },
        Game {
            id: "v1:6".into(),
            title: "Hollow Knight".into(),
            platform: "Non-Launcher".into(),
            engine_hint: "Unity".into(),
            drive: "D:".into(),
            path: PathBuf::from(r"D:\Games\Hollow Knight"),
            size: 34 << 30,
            allocated: 34 << 30,
            saved: 0,
            eligible: 30 << 30,
            candidates: 16,
            estimate: Some(18 << 30),
            ..Default::default()
        },
    ];
    // Synthetic normalized RGBA game icons (testing opaque full-bleed rounded-tile AND centered transparent silhouette!)
    let mut qa_icons = std::collections::HashMap::new();
    let make_opaque_tile = |r0: u8, g0: u8, b0: u8, r1: u8, g1: u8, b1: u8| -> slint::Image {
        let mut raw = vec![0u8; 64 * 64 * 4];
        for y in 0..64u32 {
            for x in 0..64u32 {
                let t = (x + y) as f32 / 126.0;
                let idx = ((y * 64 + x) * 4) as usize;
                raw[idx] = (f32::from(r0) * (1.0 - t) + f32::from(r1) * t) as u8;
                raw[idx + 1] = (f32::from(g0) * (1.0 - t) + f32::from(g1) * t) as u8;
                raw[idx + 2] = (f32::from(b0) * (1.0 - t) + f32::from(b1) * t) as u8;
                raw[idx + 3] = 255;
            }
        }
        let norm = icons::normalize_rgba_icon(
            &raw,
            64,
            64,
            icons::NORMALIZED_ICON_SIZE,
            icons::NORMALIZED_ICON_RADIUS,
        );
        slint::Image::from_rgba8(
            slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                &norm,
                icons::NORMALIZED_ICON_SIZE,
                icons::NORMALIZED_ICON_SIZE,
            ),
        )
    };
    let make_silhouette = |r: u8, g: u8, b: u8| -> slint::Image {
        // Off-center diamond emblem on transparent 64x64 canvas -> normalizer must center it cleanly!
        let mut raw = vec![0u8; 64 * 64 * 4];
        for y in 4..44i32 {
            for x in 6..46i32 {
                if (x - 26).abs() + (y - 24).abs() <= 16 {
                    let idx = ((y as u32 * 64 + x as u32) * 4) as usize;
                    raw[idx] = r;
                    raw[idx + 1] = g;
                    raw[idx + 2] = b;
                    raw[idx + 3] = 255;
                }
            }
        }
        let norm = icons::normalize_rgba_icon(
            &raw,
            64,
            64,
            icons::NORMALIZED_ICON_SIZE,
            icons::NORMALIZED_ICON_RADIUS,
        );
        slint::Image::from_rgba8(
            slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                &norm,
                icons::NORMALIZED_ICON_SIZE,
                icons::NORMALIZED_ICON_SIZE,
            ),
        )
    };
    qa_icons.insert(
        r"D:\SteamLibrary\steamapps\common\Cyberpunk 2077".to_owned(),
        make_opaque_tile(245, 224, 30, 220, 48, 92),
    );
    qa_icons.insert(
        r"E:\GOG Games\Baldurs Gate 3".to_owned(),
        make_opaque_tile(156, 39, 176, 56, 189, 248),
    );
    qa_icons.insert(
        r"E:\Games\Red Dead Redemption 2".to_owned(),
        make_opaque_tile(214, 42, 42, 46, 18, 18),
    );
    qa_icons.insert(
        r"D:\Epic Games\Elden Ring".to_owned(),
        make_silhouette(246, 204, 131),
    );
    qa_icons.insert(
        r"C:\XboxGames\Forza Horizon 5".to_owned(),
        make_silhouette(123, 224, 244),
    );
    // Leave Hollow Knight without image to verify tactical monogram fallback alongside real icons!
    let trend = vec![
        store::TrendDay {
            date: "2026-12-20".into(),
            saved: 0,
            restored: 0,
            net: Some(0),
            has_jobs: false,
        },
        store::TrendDay {
            date: "2026-12-21".into(),
            saved: 24 << 30,
            restored: 0,
            net: Some(24 << 30),
            has_jobs: true,
        },
        store::TrendDay {
            date: "2026-12-22".into(),
            saved: 0,
            restored: 2 << 30,
            net: Some(-(2i64 << 30)),
            has_jobs: true,
        },
        store::TrendDay {
            date: "2026-12-23".into(),
            saved: 26 << 30,
            restored: 0,
            net: Some(26 << 30),
            has_jobs: true,
        },
        store::TrendDay {
            date: "2026-12-24".into(),
            saved: 30 << 30,
            restored: 0,
            net: Some(30 << 30),
            has_jobs: true,
        },
    ];
    app.set_has_history(true);
    app.set_week(trend_bars(&trend));
    app.set_month(trend_bars(&trend));
    app.set_recent_activities(rows(vec![
        Row {
            name: "Cyberpunk 2077".into(),
            meta: "LZX · −30,0 GiB · Selesai".into(),
            can: true,
            ..Default::default()
        },
        Row {
            name: "Baldur's Gate 3".into(),
            meta: "LZX · −26,0 GiB · Selesai".into(),
            can: true,
            ..Default::default()
        },
        Row {
            name: "Red Dead Redemption 2".into(),
            meta: "LZX · −24,0 GiB · Selesai".into(),
            can: true,
            ..Default::default()
        },
    ]));
    render(&app, &sample_games, "", "", &qa_icons, &[], &[]);
    app.window().set_size(slint::LogicalSize::new(1240., 800.));

    let evidence_dir = PathBuf::from("evidence");
    let snap_weak = app.as_weak();
    let capture = move |name: &str| {
        let app = snap_weak.unwrap();
        let img = app.window().take_snapshot().unwrap();
        write_rgba_png(
            &evidence_dir.join(name),
            img.width(),
            img.height(),
            img.as_bytes(),
        )
        .unwrap();
    };
    let w1 = app.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(200), move || {
        capture("u04-dashboard-1240x800-id.png");
        let app = w1.unwrap();
        app.set_page(2);
        render(&app, &sample_games, "", "", &qa_icons, &[], &[]);
        app.window().set_size(slint::LogicalSize::new(1240., 800.));
        let w2 = app.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(200), move || {
            capture("u08-library-1040x700-compact-rail.png");
            let app = w2.unwrap();
            app.set_page(0);
            app.set_theme(3);
            slint::select_bundled_translation("en").unwrap();
            assert_eq!(app.get_pages().row_data(1).unwrap().as_str(), "Analytics");
            assert_eq!(app.get_pages().row_data(5).unwrap().as_str(), "Settings");
            metrics::set_english_locale(true);
            render(&app, &sample_games, "", "", &qa_icons, &[], &[]);
            app.window().set_size(slint::LogicalSize::new(800., 540.));
            let w3 = app.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(200), move || {
                capture("k05-dashboard-800x540-light-en.png");
                let app = w3.unwrap();
                let _ = slint::select_bundled_translation("id");
                metrics::set_english_locale(false);
                app.set_theme(0);
                // Render & capture Log viewer page with realistic mixed severity entries
                applog::clear_session_view();
                applog::info(
                    applog::Category::App,
                    Some("Startup"),
                    "GameSqueeze v1.0.0 dimulai (portable=false, tray=false)",
                );
                applog::ok(
                    applog::Category::Scan,
                    Some("Library"),
                    "Pemindaian selesai dalam 310 ms (35 game, 226113 berkas, 5431 folder)",
                    Some("wof_cache_hits=36126 · wof_cache_misses=10 · parsial=1".into()),
                );
                applog::warn(
                    applog::Category::Scan,
                    Some("SCAN_PARTIAL"),
                    Some("Wallpaper Engine"),
                    "Pemindaian parsial: 2 folder/berkas tidak terukur atau dilewati",
                    Some("Folder junction/reparse dilewati: projects\\workshop_link".into()),
                );
                applog::error(
                    applog::Category::Engine,
                    Some("WOF_JOB_ERR"),
                    Some("Hades"),
                    "Job #12 (Kompresi) terhenti: File sedang digunakan proses lain",
                    Some("file=Content\\Win\\Packages.pkg · error=WOF 80070020".into()),
                );
                app.set_log_dir(r"C:\Users\ferym\AppData\Local\GameSqueeze\logs".into());
                app.set_page(10);
                sync_logs_ui(&app, true);
                assert_eq!(app.get_log_errors(), 1);
                assert_eq!(app.get_log_warns(), 1);
                assert_eq!(app.get_log_oks(), 1);
                assert_eq!(app.get_log_infos(), 1);
                app.window().set_size(slint::LogicalSize::new(1240., 800.));
                let w4 = app.as_weak();
                slint::Timer::single_shot(std::time::Duration::from_millis(200), move || {
                    capture("k07-logs-1240x800-id.png");
                    let app = w4.unwrap();
                    app.set_page(5);
                    app.set_settings_tab(3);
                    let w5 = app.as_weak();
                    slint::Timer::single_shot(std::time::Duration::from_millis(160), move || {
                        capture("v21-settings-about-1240x800.png");
                        let app = w5.unwrap();
                        app.set_page(0);
                        render(&app, &sample_games, "", "", &qa_icons, &[], &[]);
                        app.set_tutorial_step(3);
                        app.set_tutorial_open(true);
                        let w6 = app.as_weak();
                        slint::Timer::single_shot(
                            std::time::Duration::from_millis(160),
                            move || {
                                capture("v21-tutorial-spotlight-1240x800.png");
                                let app = w6.unwrap();
                                app.set_tutorial_open(false);
                                // Capture new dynamic Queue & live telemetry graph screenshot
                                let q_chart: Vec<Row> = (0..60)
                                    .map(|i| {
                                        let v = 185.0
                                            + (i as f32 * 0.25).sin() * 52.0
                                            + (i as f32 * 0.6).cos() * 24.0
                                            + if i > 46 { 28.0 } else { 0.0 };
                                        Row {
                                            can: true,
                                            ratio: (v / 320.0).clamp(0.06, 1.0),
                                            meta: format!("−{} dtk · {:.1} MiB/s", 59 - i, v)
                                                .replace('.', ",")
                                                .into(),
                                            ..Default::default()
                                        }
                                    })
                                    .collect();
                                let q_items = vec![
                                    Row {
                                        key: r"D:\Epic Games\Elden Ring".into(),
                                        name: "Elden Ring".into(),
                                        meta: "142 / 318 file terverifikasi · SHA-256 aktif".into(),
                                        drive_label: "D:".into(),
                                        platform_label: "LZX ★".into(),
                                        icon: qa_icons
                                            .get(r"D:\Epic Games\Elden Ring")
                                            .cloned()
                                            .unwrap_or_default(),
                                        has_icon: true,
                                        monogram: "ER".into(),
                                        job_state: 2,
                                        job_progress: 0.46,
                                        restore: true,
                                        ..Default::default()
                                    },
                                    Row {
                                        key: r"D:\Games\Hollow Knight".into(),
                                        name: "Hollow Knight".into(),
                                        meta: "Menunggu giliran".into(),
                                        drive_label: "D:".into(),
                                        platform_label: "LZX ★".into(),
                                        monogram: "HK".into(),
                                        job_state: 3,
                                        can_override: true,
                                        restore: true,
                                        ..Default::default()
                                    },
                                    Row {
                                        key: r"C:\XboxGames\Forza Horizon 5".into(),
                                        name: "Forza Horizon 5".into(),
                                        meta: "Tunda · C: sibuk (gaming)".into(),
                                        drive_label: "C:".into(),
                                        platform_label: "LZX ★".into(),
                                        icon: qa_icons
                                            .get(r"C:\XboxGames\Forza Horizon 5")
                                            .cloned()
                                            .unwrap_or_default(),
                                        has_icon: true,
                                        monogram: "FH".into(),
                                        job_state: 4,
                                        can: true,
                                        restore: true,
                                        ..Default::default()
                                    },
                                    Row {
                                        key: r"D:\SteamLibrary\steamapps\common\Cyberpunk 2077"
                                            .into(),
                                        name: "Cyberpunk 2077".into(),
                                        meta: "Hemat 30,0 GiB (33%) · SHA-256 ✓".into(),
                                        drive_label: "D:".into(),
                                        platform_label: "LZX ★".into(),
                                        icon: qa_icons
                                            .get(r"D:\SteamLibrary\steamapps\common\Cyberpunk 2077")
                                            .cloned()
                                            .unwrap_or_default(),
                                        has_icon: true,
                                        monogram: "C2".into(),
                                        job_state: 6,
                                        job_progress: 1.0,
                                        ..Default::default()
                                    },
                                ];
                                app.set_page(9);
                                app.set_running(true);
                                app.set_paused(false);
                                app.set_gaming_wait(false);
                                app.set_current(0);
                                app.set_live_queue_count(3);
                                app.set_waiting_queue_count(2);
                                app.set_deferred_count(1);
                                app.set_finished_queue_count(1);
                                app.set_progress(0.46);
                                app.set_rate("248,4 MiB/s".into());
                                app.set_peak_rate("312,0 MiB/s".into());
                                app.set_eta("02:18".into());
                                app.set_elapsed("01:04".into());
                                app.set_bytes("28,5 / 62,0 GiB".into());
                                app.set_verified_saved("−9,8 GiB".into());
                                app.set_job_text("142 / 318 file terverifikasi".into());
                                app.set_chart_peak("320 MiB/s".into());
                                app.set_chart(rows(q_chart));
                                app.set_queue(rows(q_items));
                                app.window().set_size(slint::LogicalSize::new(1240., 800.));
                                let w7 = app.as_weak();
                                slint::Timer::single_shot(
                                    std::time::Duration::from_millis(180),
                                    move || {
                                        capture("v21-queue-1240x800.png");
                                        let app = w7.unwrap();
                                        app.set_running(false);
                                        // Capture redesigned Game Detail Inspector (normal game, 1240x800 Obsidian ID)
                                        app.set_page(2);
                                        app.set_theme(0);
                                        let _ = slint::select_bundled_translation("id");
                                        metrics::set_english_locale(false);
                                        render(&app, &sample_games, "", "", &qa_icons, &[], &[]);
                                        let gd_normal = build_game_detail(
                                            &sample_games[4],
                                            &qa_icons,
                                            &[],
                                            false,
                                        );
                                        app.set_heading(gd_normal.title.clone());
                                        app.set_game_detail(gd_normal);
                                        app.set_detail("open".into());
                                        app.window().set_size(slint::LogicalSize::new(1240., 800.));
                                        let w8 = app.as_weak();
                                        slint::Timer::single_shot(
                                            std::time::Duration::from_millis(320),
                                            move || {
                                                capture("v21-game-detail-1240x800-id.png");
                                                let app = w8.unwrap();
                                                // Capture DirectStorage Game Detail at minimum 800x540 Light EN
                                                app.set_theme(3);
                                                let _ = slint::select_bundled_translation("en");
                                                metrics::set_english_locale(true);
                                                let gd_ds = build_game_detail(
                                                    &sample_games[3],
                                                    &qa_icons,
                                                    &[],
                                                    true,
                                                );
                                                app.set_heading(gd_ds.title.clone());
                                                app.set_game_detail(gd_ds);
                                                app.set_detail("open".into());
                                                app.window()
                                                    .set_size(slint::LogicalSize::new(800., 540.));
                                                let w9 = app.as_weak();
                                                slint::Timer::single_shot(
                                                    std::time::Duration::from_millis(220),
                                                    move || {
                                                        capture(
                                                            "v21-game-detail-ds-800x540-light-en.png",
                                                        );
                                                        let app = w9.unwrap();
                                                        app.set_detail("".into());
                                                        // Capture redesigned 4-Method Benchmark view (1240x800 Obsidian ID)
                                                        app.set_theme(0);
                                                        let _ =
                                                            slint::select_bundled_translation("id");
                                                        metrics::set_english_locale(false);
                                                        app.set_page(3);
                                                        render(
                                                            &app,
                                                            &sample_games,
                                                            "",
                                                            "",
                                                            &qa_icons,
                                                            &[],
                                                            &[],
                                                        );
                                                        let sample_4m: u64 = 4 << 20;
                                                        let synth = vec![
                                                            recommend::Measurement {
                                                                mode: "LZX",
                                                                size: (sample_4m * 643 / 1000)
                                                                    as u32,
                                                                micros: 95_000,
                                                            },
                                                            recommend::Measurement {
                                                                mode: "XPRESS16K",
                                                                size: (sample_4m * 696 / 1000)
                                                                    as u32,
                                                                micros: 27_000,
                                                            },
                                                            recommend::Measurement {
                                                                mode: "XPRESS8K",
                                                                size: (sample_4m * 728 / 1000)
                                                                    as u32,
                                                                micros: 19_000,
                                                            },
                                                            recommend::Measurement {
                                                                mode: "XPRESS4K",
                                                                size: (sample_4m * 785 / 1000)
                                                                    as u32,
                                                                micros: 12_500,
                                                            },
                                                        ];
                                                        let adv = recommend::choose_with_base(
                                                            &synth, sample_4m,
                                                        );
                                                        let (brows, rec_id, skip_adv, adv_text) =
                                                            build_benchmark_rows(
                                                                &synth,
                                                                sample_4m,
                                                                92 << 30,
                                                                88 << 30,
                                                                &adv,
                                                                false,
                                                            );
                                                        app.set_bench_target_info(
                                                            "Cyberpunk 2077 (D: · 92,0 GiB) · 4 aset diuji (4,0 MiB sampel multi-titik)"
                                                                .into(),
                                                        );
                                                        app.set_bench_target_game_key(
                                                            r"D:\SteamLibrary\steamapps\common\Cyberpunk 2077"
                                                                .into(),
                                                        );
                                                        app.set_bench_target_game_ds(false);
                                                        app.set_bench_recommended_method(rec_id);
                                                        app.set_bench_skip_advice(skip_adv);
                                                        app.set_advice(adv_text.into());
                                                        app.set_bench_results(
                                                            Rc::new(VecModel::from(brows)).into(),
                                                        );
                                                        app.window().set_size(
                                                            slint::LogicalSize::new(1240., 800.),
                                                        );
                                                        let w10 = app.as_weak();
                                                        slint::Timer::single_shot(
                                                            std::time::Duration::from_millis(220),
                                                            move || {
                                                                capture(
                                                                    "v21-benchmark-1240x800-id.png",
                                                                );
                                                                let app = w10.unwrap();
                                                                app.set_page(9);
                                                                app.hide().unwrap();
                                                                slint::quit_event_loop().unwrap();
                                                            },
                                                        );
                                                    },
                                                );
                                            },
                                        );
                                    },
                                );
                            },
                        );
                    });
                });
            });
        });
    });
}

#[test]
fn compact_before_after_and_benchmark_rows_math() {
    metrics::set_english_locale(false);
    assert_eq!(
        compact_before_after(138 << 30, 112 << 30),
        "138,0 → 112,0 GiB"
    );
    assert_eq!(
        compact_before_after(2 << 30, 800 << 20),
        "2,0 GiB → 800,0 MiB"
    );
    let sample_4m: u64 = 4 << 20;
    let ms = vec![
        recommend::Measurement {
            mode: "LZX",
            size: (sample_4m * 60 / 100) as u32,
            micros: 100_000,
        },
        recommend::Measurement {
            mode: "XPRESS16K",
            size: (sample_4m * 68 / 100) as u32,
            micros: 30_000,
        },
        recommend::Measurement {
            mode: "XPRESS8K",
            size: (sample_4m * 74 / 100) as u32,
            micros: 20_000,
        },
        recommend::Measurement {
            mode: "XPRESS4K",
            size: (sample_4m * 82 / 100) as u32,
            micros: 10_000,
        },
    ];
    let adv = recommend::choose_with_base(&ms, sample_4m);
    assert_eq!(adv, recommend::Advice::Use("LZX"));
    let (rows_out, rec_id, skip, _) =
        build_benchmark_rows(&ms, sample_4m, 100 << 30, 100 << 30, &adv, true);
    assert_eq!(rows_out.len(), 4);
    assert_eq!(rec_id, 1);
    assert!(!skip);
    assert!(rows_out[0].is_recommended && rows_out[0].is_smallest);
    assert!(rows_out[3].is_fastest);
    assert!(rows_out[0].saving_ratio > rows_out[3].saving_ratio);
}

#[test]
fn game_detail_builder_structures_fields_and_cleans_path() {
    use slint::Model;
    let icons = std::collections::HashMap::new();

    // 1. Uncompressed non-DS game with verbatim \\?\ prefix
    let g_plain = Game {
        id: "vol:1".into(),
        title: "Assassin's Creed Valhalla".into(),
        platform: "Ubisoft".into(),
        drive: "E:".into(),
        path: PathBuf::from(r"\\?\E:\Games\Assassin's Creed Valhalla"),
        size: 153 << 30,
        allocated: 153 << 30,
        saved: 0,
        eligible: 150 << 30,
        candidates: 399,
        estimate: Some(675 << 20),
        ..Default::default()
    };
    let gd = build_game_detail(&g_plain, &icons, &[], false);
    assert!(gd.active);
    assert_eq!(
        gd.clean_path.as_str(),
        r"E:\Games\Assassin's Creed Valhalla"
    );
    assert_eq!(gd.key.as_str(), r"\\?\E:\Games\Assassin's Creed Valhalla");
    assert!(!gd.has_saved);
    assert_eq!(gd.coverage_ratio, 0.0);
    assert_eq!(gd.coverage_label.as_str(), "0%");
    assert_eq!(gd.ds_level, 0);
    assert_eq!(gd.ds_badge.as_str(), "Tidak terdeteksi");
    assert_eq!(
        gd.ds_url.as_str(),
        "https://github.com/microsoft/DirectStorage"
    );
    assert!(gd.can);
    assert!(!gd.can_override);
    assert!(!gd.restore);
    assert_eq!(gd.recent_jobs.row_count(), 0);

    // 2. DirectStorage indicated + partial scan issues + update + recent jobs (English)
    let g_ds = Game {
        id: "vol:2".into(),
        title: "Monster Hunter Wilds".into(),
        platform: "Steam".into(),
        engine_hint: "RE Engine".into(),
        drive: "D:".into(),
        path: PathBuf::from(r"\\?\D:\SteamLibrary\steamapps\common\MonsterHunterWilds"),
        size: 80 << 30,
        allocated: 60 << 30,
        saved: 20 << 30,
        wof_logical: 40 << 30,
        wof: 120,
        eligible: 40 << 30,
        candidates: 15,
        skipped_incompressible: 4,
        restore: true,
        hints: vec![r"dstorage.dll".into()],
        ds: direct_storage::classify(vec![r"dstorage.dll".into()], None, true, Some(1)),
        update_info: updates::UpdateInfo {
            changed_files: 3,
            old_build: Some("100".into()),
            new_build: Some("101".into()),
            ..Default::default()
        },
        issues: vec!["locked.pak".into()],
        issue_count: 2,
        recent_jobs: vec!["Dec 24 · LZX · Saved 20.0 GiB".into()],
        ..Default::default()
    };
    let gd_en = build_game_detail(&g_ds, &icons, &[], true);
    assert!(gd_en.has_saved);
    assert_eq!(gd_en.saved_pct_label.as_str(), "25%");
    assert!((gd_en.coverage_ratio - 0.5).abs() < 0.01);
    assert_eq!(gd_en.coverage_label.as_str(), "50%");
    assert_eq!(gd_en.ds_level, 1);
    assert!(gd_en.ds_evidence.as_str().contains("dstorage.dll"));
    assert_eq!(gd_en.update_build.as_str(), "Build 100 → 101");
    assert!(
        gd_en
            .update_summary
            .as_str()
            .contains("3 new/changed files")
    );
    assert_eq!(gd_en.issue_count, 2);
    assert!(gd_en.issues_text.as_str().contains("• locked.pak"));
    assert!(gd_en.issues_text.as_str().contains("1 more"));
    assert_eq!(gd_en.recent_jobs.row_count(), 1);
    assert!(!gd_en.can);
    assert!(gd_en.can_override);
    assert!(gd_en.restore);
    assert!(
        gd_en
            .restore_need_label
            .as_str()
            .contains("Restore requires")
    );
}
