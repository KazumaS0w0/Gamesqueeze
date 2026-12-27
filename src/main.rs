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

#[allow(clippy::too_many_arguments)]
fn render(
    ui: &AppWindow,
    data: &[Game],
    q: &str,
    scope: &str,
    ds: bool,
    selected: &std::collections::HashSet<String>,
    icon_cache: &std::collections::HashMap<String, slint::Image>,
    live_jobs: &[queue::LiveJob],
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
    let scoped_logical: u128 = active_data
        .iter()
        .filter(|g| scope.is_empty() || g.drive.eq_ignore_ascii_case(scope))
        .map(|g| g.size)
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
    ui.set_coverage(pot.coverage_label.into());
    ui.set_available(ready_estimates.len() as i32);
    ui.set_total(metrics::iec_opt(Some(scoped_logical)).into());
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
        map.into_iter()
            .enumerate()
            .map(|(idx, (name, n))| {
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
                } else if en {
                    "Not analyzed yet".into()
                } else {
                    "Belum dianalisis".into()
                };
                let accent_kind = if drv_saved == 0 {
                    0
                } else if name.eq_ignore_ascii_case("D:") || idx == 1 {
                    1
                } else {
                    2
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
                    accent_kind,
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
                && (page != 7 || (g.ready_ignoring_ds() && g.update_info.has_candidates()))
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
            let health_lbl = g.health().label_localized(en);
            let cov_lbl = health::coverage_label(g.wof_logical, g.wof_logical + g.eligible);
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
            let full_meta = if en {
                format!("{meta}   ·   Saved {}   ·   Potential {estimate}", iec(g.saved))
            } else {
                format!("{meta}   ·   Hemat {}   ·   Potensi {estimate}", iec(g.saved))
            };
            let evidence = if let Some(doc) = &g.ds.doc {
                if en {
                    format!(
                        "Documented: {} ({})\nChecked: {}",
                        doc.publisher, doc.https_url, doc.checked_at
                    )
                } else {
                    format!(
                        "Terdokumentasi: {} ({})\nDiperiksa: {}",
                        doc.publisher, doc.https_url, doc.checked_at
                    )
                }
            } else if g.hints.is_empty() {
                if en {
                    "No local hints found. Support unknown.".into()
                } else {
                    "Tidak ditemukan petunjuk lokal. Dukungan belum diketahui.".into()
                }
            } else {
                g.hints
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let recent = if g.recent_jobs.is_empty() {
                if en {
                    "No recent activity.".into()
                } else {
                    "Belum ada aktivitas.".into()
                }
            } else {
                g.recent_jobs.join("\n")
            };
            let restore_tip = if page == 8 && g.restore {
                let need = g.wof_logical.saturating_add(512 << 20);
                let avail = storage::capacity(&format!("{}\\", g.drive))
                    .map(|(_, f)| iec(u128::from(f)))
                    .unwrap_or_else(|| "—".into());
                if en {
                    format!("Needs {} · Available {avail}", iec(need))
                } else {
                    format!("Butuh {} · Tersedia {avail}", iec(need))
                }
            } else {
                String::new()
            };
            let issues_block = if g.issues.is_empty() {
                String::new()
            } else {
                let extra = g.issue_count.saturating_sub(g.issues.len());
                let suffix = if extra > 0 {
                    if en {
                        format!("\n… and {extra} more (see Log page)")
                    } else {
                        format!("\n… dan {extra} lainnya (lihat halaman Log)")
                    }
                } else {
                    String::new()
                };
                if en {
                    format!(
                        "\n\nPartial scan issues ({})\n{}{suffix}",
                        g.issue_count,
                        g.issues.join("\n")
                    )
                } else {
                    format!(
                        "\n\nCatatan pindai parsial ({})\n{}{suffix}",
                        g.issue_count,
                        g.issues.join("\n")
                    )
                }
            };
            let dense_note = if g.skipped_incompressible > 0 {
                if en {
                    format!(" ({} already dense)", g.skipped_incompressible)
                } else {
                    format!(" ({} sudah padat)", g.skipped_incompressible)
                }
            } else {
                String::new()
            };
            let detail_text = if en {
                format!(
                    "{full_meta}\n\n{}\n\nHealth: {health_lbl} · Compression coverage: {cov_lbl}\nLogical size: {} · Allocated: {} · {} WOF files\nCandidates: {} files / {}{dense_note}\n\nDirectStorage ({})\n{evidence}\nRuntime usage: Unverified\nDLL presence does not prove DirectStorage is used at runtime or GPU decompression is active.\nReference: https://github.com/microsoft/DirectStorage{issues_block}\n\nRecent activity\n{recent}",
                    g.path.display(),
                    iec(g.size),
                    iec(g.allocated),
                    g.wof,
                    g.candidates,
                    iec(g.eligible),
                    g.ds.confidence.badge_localized(true)
                )
            } else {
                format!(
                    "{full_meta}\n\n{}\n\nKesehatan: {health_lbl} · Cakupan kompresi: {cov_lbl}\nUkuran logis: {} · Alokasi: {} · {} file WOF\nKandidat: {} file / {}{dense_note}\n\nDirectStorage ({})\n{evidence}\nPenggunaan saat bermain: Belum diverifikasi\nKeberadaan DLL tidak membuktikan penggunaan DirectStorage saat bermain atau dekompresi GPU aktif.\nReferensi: https://github.com/microsoft/DirectStorage{issues_block}\n\nAktivitas terakhir\n{recent}",
                    g.path.display(),
                    iec(g.size),
                    iec(g.allocated),
                    g.wof,
                    g.candidates,
                    iec(g.eligible),
                    g.ds.confidence.badge_localized(false)
                )
            };
            let (mono_str, mono_tone) = icons::monogram(&g.title);
            let cached_icon = icon_cache.get(&key_str).cloned();
            let has_icon = cached_icon.is_some();
            let live_match = live_jobs
                .iter()
                .find(|j| {
                    !matches!(
                        j.state,
                        queue::LiveJobState::Done | queue::LiveJobState::Failed
                    ) && (j.game_id == g.id || j.root == g.path)
                });
            let (job_state, job_progress, job_action) = match live_match {
                Some(j) => (
                    match j.state {
                        queue::LiveJobState::Preparing => 1,
                        queue::LiveJobState::Running => 2,
                        queue::LiveJobState::Pending => 3,
                        queue::LiveJobState::Deferred => 4,
                        queue::LiveJobState::Done | queue::LiveJobState::Failed => 0,
                    },
                    j.progress,
                    if j.method.is_some() { 1 } else { 2 },
                ),
                None => (0, 0.0, 0),
            };
            let pct_num = if g.size > 0 && g.saved > 0 {
                (g.saved as f64 / g.size as f64 * 100.0).round() as u32
            } else {
                0
            };
            Row {
                key: key_str.as_str().into(),
                saving: if g.size > 0 {
                    (g.saved as f32 / g.size as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                },
                potential_ratio: g.estimate.unwrap_or(0) as f32 / largest,
                tooltip: restore_tip.into(),
                can: g.ready(),
                can_override: g.ready_ignoring_ds() && g.is_direct_storage(),
                restore: g.restore,
                selected: selected.contains(&key_str),
                name: g.title.as_str().into(),
                size: if g.offline { "—".into() } else { iec(g.size).into() },
                ratio: g.size as f32 / largest,
                detail: detail_text.into(),
                meta: meta.into(),
                saved_label: if g.offline { "—".into() } else { iec(g.saved).into() },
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
                job_action,
                ds_confirm: false,
                pct_label: format!("{pct_num}%").into(),
                before_label: iec(g.size).into(),
                after_label: iec(g.allocated).into(),
                ..Default::default()
            }
        })
        .collect();
    // Populate Dashboard Bento models: Quick Compress (Top 3 by highest potential) & Top Compressed Games (Top 4)
    if page == 0 {
        let mut quick_pool: Vec<&Row> = list
            .iter()
            .filter(|r| {
                (r.can || r.job_state > 0) && (scope.is_empty() || r.drive_label.as_str() == scope)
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
                        && (scope.is_empty() || r.drive_label.as_str() == scope)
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
                let mut row = list
                    .iter()
                    .find(|r| r.key.as_str() == g.path.to_string_lossy().as_ref())?
                    .clone();
                row.ratio = (g.saved as f32 / max_saved).clamp(0.05, 1.0);
                Some(row)
            })
            .collect();
        ui.set_top_compressed(rows(top_rows));
    }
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
            if en {
                format!(
                    "{} selected  ·  Potential {}",
                    sel_games.len(),
                    if has_est {
                        format!("≈ {}", iec(sel_pot))
                    } else {
                        "Not analyzed yet".into()
                    }
                )
            } else {
                format!(
                    "{} game dipilih  ·  Potensi {}",
                    sel_games.len(),
                    if has_est {
                        format!("≈ {}", iec(sel_pot))
                    } else {
                        "Belum dianalisis".into()
                    }
                )
            }
            .into(),
        );
    }
    if page == 5 {
        let approved = store::connect()
            .map(|db| schedule::load_rule(&db).approved_games)
            .unwrap_or_default();
        let sched_rows: Vec<Row> = active_data
            .iter()
            .filter(|g| g.ready() && g.hints.is_empty() && g.ds.doc.is_none() && !g.id.is_empty())
            .map(|g| Row {
                key: g.id.as_str().into(),
                name: g.title.as_str().into(),
                meta: format!("{} · {}", g.drive, iec(g.size)).into(),
                selected: approved.iter().any(|id| id == &g.id),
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
                name: if en { "Other" } else { "Lainnya" }.into(),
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

fn refresh_trends(ui: &AppWindow, scope: &str) {
    let drv = (!scope.is_empty()).then_some(scope);
    if let Ok((has_any, days)) = store::connect().and_then(|db| store::trend_for_drive(&db, drv)) {
        ui.set_has_history(has_any);
        ui.set_week(trend_bars(&days[days.len().saturating_sub(7)..]));
        ui.set_month(trend_bars(&days));
    }
}

enum UiMsg {
    Cached {
        games: Vec<Game>,
        stamp: String,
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
        stamp: String,
    },
    AnalyzeDelta {
        expected_gen: u64,
        updates: Vec<(String, estimate::EstimateResult)>,
    },
    AnalyzeDone {
        expected_gen: u64,
        updates: Vec<(String, estimate::EstimateResult)>,
        note: String,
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
    let mut entries = discovery::discover();
    let strict = store::bool_setting(&db, "detect_strict", false);
    let forced = store::forced_games(&db);
    let ignored = store::ignored_folders(&db);
    let mut known_keys: std::collections::HashSet<String> = entries
        .iter()
        .map(|g| discovery::norm_path_key(&g.path))
        .collect();
    if store::bool_setting(&db, "auto_scan_non_launcher", true) {
        let (nl_games, _) =
            discovery::discover_non_launcher(strict, &forced, &ignored, &known_keys);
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
                            let mut st = state_ref.lock().unwrap();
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
                                st = cv_ref.wait(st).unwrap();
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
                            let mut st = state_ref.lock().unwrap();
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
                        &ds_sources,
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
                    if g.ready() && !g.id.is_empty() {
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
            g.ready()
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
                            let mut st = state_ref.lock().unwrap();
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
                                st = cv_ref.wait(st).unwrap();
                            }
                        };
                        let (ref gid, ref root, _, ref cands, ref fp) = unc_ref[idx];
                        let max_samples = if is_hdd { 4 } else { 8 };
                        let res = estimate::analyze_candidates_in_dir(
                            root,
                            cands,
                            method,
                            max_samples,
                            cancel_ref,
                            scratch.path(),
                        );
                        {
                            let mut st = state_ref.lock().unwrap();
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
                seq: e.seq.to_string().into(),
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
    if on_log_page || full_list {
        ui.set_logs(log_rows(&entries, metrics::is_english()));
    }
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
    // Claim single-instance guard BEFORE touching SQLite or scratch directories (f04_single).
    let Some(instance) =
        desktop::instance(silent).map_err(|e| slint::PlatformError::Other(e.to_string()))?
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
                format!("Basis data siap (skema v3, WAL, job dipulihkan={recovered})"),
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
    if let Ok(db) = store::connect() {
        let dismissed = store::bool_setting(&db, "tutorial_dismissed", false);
        ui.set_tutorial_dismissed(dismissed);
        if !dismissed && !silent {
            ui.set_tutorial_open(true);
            ui.set_tutorial_step(0);
        }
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
    let selected = Rc::new(RefCell::new(std::collections::HashSet::<String>::new()));
    let icon_cache: Rc<RefCell<std::collections::HashMap<String, slint::Image>>> =
        Rc::new(RefCell::new(std::collections::HashMap::new()));
    let live_queue = queue::LiveQueue::new();
    let live_worker_running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stats = Rc::new(RefCell::new(monitor::Live::default()));
    let weak = ui.as_weak();
    wire_commands(&ui, data.clone());
    let cache = data.clone();
    let sel_filter = selected.clone();
    let icons_filter = icon_cache.clone();
    let lq_filter = live_queue.clone();
    let last_trend_scope: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let trend_scope_filter = last_trend_scope.clone();
    ui.on_filter(move |q, scope, ds| {
        if let Some(u) = weak.upgrade() {
            let live_snap = lq_filter.snapshot();
            render(
                &u,
                &cache.borrow(),
                &q,
                &scope,
                ds,
                &sel_filter.borrow(),
                &icons_filter.borrow(),
                &live_snap,
            );
            if u.get_page() == 0 || u.get_page() == 1 {
                let s = scope.to_string();
                let changed = trend_scope_filter.borrow().as_deref() != Some(s.as_str());
                if changed {
                    *trend_scope_filter.borrow_mut() = Some(s);
                    refresh_trends(&u, &scope);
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
                    let (cached, stamp) = store::load_cached_snapshot(conn);
                    let cached_icons = if cached.is_empty() {
                        Vec::new()
                    } else {
                        store::load_cached_icons(conn)
                    };
                    if !cached.is_empty()
                        && tx
                            .send(UiMsg::Cached {
                                games: cached,
                                stamp,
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
        if u.get_scanning() {
            if added.is_some() {
                u.set_notice(
                    if metrics::is_english() {
                        "Wait for the active scan to finish before dropping another folder."
                    } else {
                        "Tunggu pemindaian selesai lalu seret satu folder lagi."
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
            let mut entries = discovery::discover();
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
                    let (nl_games, nl_reports) =
                        discovery::discover_non_launcher(strict, &forced, &ignored, &known_keys);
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
                            score: c.score,
                            size_label: if c.approx_bytes > 0 {
                                iec(u128::from(c.approx_bytes)).into()
                            } else {
                                "".into()
                            },
                            reason: reason.into(),
                            is_game: c.verdict == game_detect::Verdict::Game,
                            needs_review: c.verdict == game_detect::Verdict::NeedsReview,
                            forced: c.signals.iter().any(|s| s.contains("Override")),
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
            let manual_pairs: Vec<(String, String)> = paths
                .iter()
                .map(|p| (p.display().to_string(), p.to_string_lossy().into_owned()))
                .collect();
            let _ = weak.upgrade_in_event_loop(move |u| {
                let manual_rows: Vec<Row> = manual_pairs
                    .into_iter()
                    .map(|(name, key)| Row {
                        name: name.into(),
                        key: key.into(),
                        ..Default::default()
                    })
                    .collect();
                u.set_manual_folders(rows(manual_rows));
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
                    let _ = weak.upgrade_in_event_loop(move |u| {
                        u.set_has_history(has_any);
                        u.set_week(trend_bars(&days[days.len().saturating_sub(7)..]));
                        u.set_month(trend_bars(&days));
                    });
                }
                if let Ok(history) = store::history(db) {
                    let _ = weak.upgrade_in_event_loop(move |u| {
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
                                    let mut st = state_ref.lock().unwrap();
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
                                        st = cv_ref.wait(st).unwrap();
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
                                    let mut st = state_ref.lock().unwrap();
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
                                &ds_sources,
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
                            if g.ready()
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
            let db = worker_db.as_ref();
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
            let stamp = db
                .and_then(|c| {
                    c.query_row("SELECT strftime('%H.%M','now','localtime')", [], |r| {
                        r.get::<_, String>(0)
                    })
                    .ok()
                })
                .unwrap_or_default();
            if tx
                .send(UiMsg::ScanComplete {
                    gen_id,
                    games,
                    notice,
                    stamp,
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
    ui.on_analyze(move || {
        let Some(u) = w.upgrade() else { return };
        if u.get_busy() || u.get_analyzing() {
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
                g.ready()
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
                if cancel.load(std::sync::atomic::Ordering::Acquire) {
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
                && tx
                    .send(UiMsg::AnalyzeDelta {
                        expected_gen,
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
                                    let mut st = state_ref.lock().unwrap();
                                    loop {
                                        if cancel_ref.load(std::sync::atomic::Ordering::Acquire)
                                            || gen_ref_inner
                                                .load(std::sync::atomic::Ordering::Acquire)
                                                != expected_gen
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
                                        st = cv_ref.wait(st).unwrap();
                                    }
                                };
                                let item = &unc_ref[idx];
                                let max_samples = if is_hdd { 4 } else { 8 };
                                let res = estimate::analyze_candidates_in_dir(
                                    &item.target.root,
                                    &item.target.cands,
                                    method,
                                    max_samples,
                                    cancel_ref,
                                    scratch.path(),
                                );
                                {
                                    let mut st = state_ref.lock().unwrap();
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
                        {
                            last_delta = std::time::Instant::now();
                            if tx
                                .send(UiMsg::AnalyzeDelta {
                                    expected_gen,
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
                    "{method} · ≈ Sample estimate (4–8 weighted assets by extension & size). Not guaranteed."
                )
            } else {
                format!(
                    "{method} · ≈ Estimasi sampel (4–8 aset berbobot per ekstensi & ukuran). Bukan jaminan."
                )
            };
            if tx
                .send(UiMsg::AnalyzeDone {
                    expected_gen,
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
    let trend_scope_ready = last_trend_scope.clone();
    let icon_cache_ready = icon_cache.clone();
    let icon_pending_ready: Rc<RefCell<std::collections::HashSet<String>>> =
        Rc::new(RefCell::new(std::collections::HashSet::new()));
    let icon_tx_ready = ui_msg_tx.clone();
    let worker_icons_ready = worker.clone();
    let lq_ready = live_queue.clone();
    let stats_ready = stats.clone();
    ui.on_ready(move || {
        let Some(u) = weak.upgrade() else { return };
        let current_gen = scan_gen_ready.load(std::sync::atomic::Ordering::Acquire);
        let mut need_refresh = false;
        let mut trigger_analyze = false;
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
                UiMsg::Cached {
                    games,
                    stamp,
                    icons,
                } => {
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
                        if !stamp.is_empty() {
                            u.set_scanned_at(stamp.into());
                        }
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
                    stamp,
                } => {
                    if gen_id < current_gen {
                        continue;
                    }
                    let has_uncached = games.iter().any(|g| {
                        g.ready()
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
                    if !stamp.is_empty() {
                        u.set_scanned_at(stamp.into());
                    }
                    u.set_notice(notice.into());
                    u.set_scan_progress("".into());
                    u.set_scanning(false);
                    u.set_scan_fraction(0.0);
                    *trend_scope_ready.borrow_mut() = None;
                    need_refresh = true;
                    trigger_analyze = has_uncached
                        && u.get_auto_estimate()
                        && !u.get_running()
                        && !u.get_in_tray();
                }
                UiMsg::AnalyzeDelta {
                    expected_gen,
                    updates,
                } => {
                    if expected_gen != current_gen {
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
                    updates,
                    note,
                } => {
                    if expected_gen != current_gen {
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
                const CHUNK_SIZE: usize = 4;
                let steam_r = discovery::steam_root();
                let mut batch = Vec::with_capacity(CHUNK_SIZE);
                let mut done_keys = Vec::with_capacity(CHUNK_SIZE);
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
                        batch.push((key.clone(), gid, raw));
                    }
                    done_keys.push(key);
                    if batch.len() >= CHUNK_SIZE || done_keys.len() >= CHUNK_SIZE * 2 {
                        let send_items = std::mem::take(&mut batch);
                        let send_done = std::mem::take(&mut done_keys);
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
        if trigger_analyze {
            u.invoke_analyze();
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
        let worker_bench = worker.clone();
        Rc::new(move |file: PathBuf| {
            let Some(u) = weak.upgrade() else { return };
            if u.get_busy() {
                return;
            }
            worker_bench.cancel_idle_analysis();
            cancel_flag.store(false, std::sync::atomic::Ordering::Release);
            u.set_busy(true);
            u.set_testing(true);
            u.set_results(rows(vec![]));
            u.set_advice("".into());
            u.set_sample(
                if metrics::is_english() {
                    "Testing scratch copy…"
                } else {
                    "Menguji salinan…"
                }
                .into(),
            );
            let weak = u.as_weak();
            let cancel = cancel_flag.clone();
            worker_bench.send(move |_| {
                let result = compact::benchmark_cancellable(&file, &cancel);
                let _ = weak.upgrade_in_event_loop(move |u| {
                    let en = metrics::is_english();
                    u.set_busy(false);
                    u.set_testing(false);
                    match result {
                        Ok(values) => {
                            u.set_advice(
                                match recommend::choose(&values) {
                                    recommend::Advice::Use(m) => {
                                        if en {
                                            format!(
                                                "Smart · {m} — fastest within 2 percentage points of best ratio (heuristic, not an FPS prediction)"
                                            )
                                        } else {
                                            format!(
                                                "Smart · {m} — tercepat dalam 2 poin persentase dari hasil terbaik (heuristik, bukan prediksi FPS)"
                                            )
                                        }
                                    }
                                    recommend::Advice::Skip => {
                                        if en {
                                            "Smart · Skip — best savings below 3%"
                                        } else {
                                            "Smart · Lewati — penghematan terbaik di bawah 3%"
                                        }
                                        .into()
                                    }
                                    recommend::Advice::Unknown => {
                                        if en {
                                            "Not enough data for a recommendation"
                                        } else {
                                            "Data belum cukup untuk rekomendasi"
                                        }
                                        .into()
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
                                        let ms = format!("{:.1} ms", micros as f64 / 1000.);
                                        let pct = format!("{:.1}%", 100.0 * (1.0 - ratio));
                                        Row {
                                            name: mode.into(),
                                            detail: if en { ms } else { ms.replace('.', ",") }.into(),
                                            size: iec(n.into()).into(),
                                            ratio: ratio.min(1.0),
                                            meta: if en { pct } else { pct.replace('.', ",") }.into(),
                                            ..Default::default()
                                        }
                                    })
                                    .collect(),
                            ));
                        }
                        Err(e) => {
                            applog::error(
                                applog::Category::Analyze,
                                Some("BENCH_ERR"),
                                Some(&file.file_name().unwrap_or_default().to_string_lossy()),
                                format!("Uji kompresi gagal: {e}"),
                                Some(file.display().to_string()),
                            );
                            u.set_sample(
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
    let bench_pick = run_benchmark_file.clone();
    ui.on_benchmark(move || {
        if let Some(file) = rfd::FileDialog::new()
            .set_title(if metrics::is_english() {
                "Select a game asset file (≥1 MiB)"
            } else {
                "Pilih file aset game minimal 1 MiB"
            })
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
            u.set_sample(
                if metrics::is_english() {
                    "No ≥1 MiB asset found in eligible games."
                } else {
                    "Tidak ada aset ≥1 MiB pada game yang layak."
                }
                .into(),
            );
        }
    });
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    };
    let pending = Arc::new(Mutex::new(None));
    let scheduled_rule_slot: Arc<Mutex<Option<schedule::ScheduleRule>>> =
        Arc::new(Mutex::new(None));
    let ds_overrides = Rc::new(RefCell::new(std::collections::HashSet::<String>::new()));
    let slot_sel = pending.clone();
    let weak_sel = ui.as_weak();
    let lib_sel = library.clone();
    let sel_for_review = selected.clone();
    let worker_sel = worker.clone();
    ui.on_review_selected(move |index| {
        let Some(u) = weak_sel.upgrade() else { return };
        if u.get_busy() {
            return;
        }
        let Some(&method) = compact::MODES.get(index as usize) else {
            return;
        };
        worker_sel.cancel_idle_analysis();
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
        u.set_ds_candidates(rows(vec![]));
        u.set_message(
            if metrics::is_english() {
                "Checking assets and free space…"
            } else {
                "Memeriksa aset dan ruang kosong…"
            }
            .into(),
        );
        worker_sel.send(move |worker_db| {
            let en = metrics::is_english();
            let mut plans = vec![];
            let mut lines = vec![];
            match worker_db.as_ref() {
                Some(db) => {
                    for (name, path) in targets {
                        match engine::prepare(db, &path, Some(method)) {
                            Ok(plan) => {
                                lines.push(format!(
                                    "{name} · {} {} · {}\n{}",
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
            let summary = if en {
                format!(
                    "{method} · {} games · {} files · {}\n\nClose games and updating launchers before starting. Cancelling keeps already completed files.\n\n{}",
                    plans.len(),
                    plans.iter().map(engine::Plan::count).sum::<usize>(),
                    iec(plans.iter().map(engine::Plan::total).sum()),
                    lines.join("\n\n")
                )
            } else {
                format!(
                    "{method} · {} game · {} file · {}\n\nTutup game dan launcher sebelum mulai. Pembatalan tidak membatalkan file yang selesai.\n\n{}",
                    plans.len(),
                    plans.iter().map(engine::Plan::count).sum::<usize>(),
                    iec(plans.iter().map(engine::Plan::total).sum()),
                    lines.join("\n\n")
                )
            };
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
            u.set_active_job_id(id_str);
            u.set_active_job_failed(info.failed_count as i32);
            u.set_active_job_compress(info.is_compress);
            u.set_detail(info.text.into());
        }
    });
    let slot_retry = pending.clone();
    let weak_retry = ui.as_weak();
    let worker_retry = worker.clone();
    ui.on_retry_job(move |id_str| {
        let Some(u) = weak_retry.upgrade() else { return };
        if u.get_busy() {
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
                        *slot.lock().unwrap() = Some(vec![plan]);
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
    // Legacy quick_restore placeholder replaced below by LiveQueue 1-click handler
    let _ = (&pending, &worker);
    let weak_exp = ui.as_weak();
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
                Ok(()) => u.set_notice(
                    if en {
                        format!("History exported to {}", dest.display())
                    } else {
                        format!("Riwayat diekspor ke {}", dest.display())
                    }
                    .into(),
                ),
                Err(e) => u.set_notice(
                    if en {
                        format!("Export failed: {e}")
                    } else {
                        format!("Ekspor gagal: {e}")
                    }
                    .into(),
                ),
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
            u.set_notice(
                if metrics::is_english() {
                    "Extension exclusions saved. Rescanning…"
                } else {
                    "Aturan pengecualian ekstensi disimpan. Memindai ulang…"
                }
                .into(),
            );
            u.invoke_scan(false);
        }
    });
    let weak_tsg = ui.as_weak();
    ui.on_toggle_schedule_game(move |game_id| {
        if let Ok(db) = store::connect()
            && schedule::toggle_approved(&db, game_id.as_str()).is_ok()
            && let Some(u) = weak_tsg.upgrade()
        {
            u.invoke_refresh();
        }
    });
    let slot_undo = pending.clone();
    let weak_undo = ui.as_weak();
    let worker_undo = worker.clone();
    ui.on_undo_job(move |id_str| {
        let Some(u) = weak_undo.upgrade() else { return };
        if u.get_busy() {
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
                        *slot.lock().unwrap() = Some(vec![plan]);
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
    let weak_rm = ui.as_weak();
    let worker_rm = worker.clone();
    ui.on_remove_folder(move |path| {
        let p = PathBuf::from(path.as_str());
        let weak = weak_rm.clone();
        worker_rm.send(move |worker_db| {
            let ok = worker_db
                .as_ref()
                .map(|db| store::remove_manual_conn(db, &p))
                .unwrap_or_else(|| store::remove_manual(&p))
                .is_ok();
            if ok {
                let _ = weak.upgrade_in_event_loop(|u| u.invoke_scan(false));
            }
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
            if u.get_busy() {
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
                        *slot.lock().unwrap() = Some(plans);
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
            let all_roots: Vec<PathBuf> = games.iter().map(|g| g.path.clone()).collect();
            let approved: Vec<(String, PathBuf)> = games
                .iter()
                .filter(|g| {
                    rule.allows_game(&g.id)
                        && g.ready()
                        && g.hints.is_empty()
                        && g.ds.doc.is_none()
                })
                .map(|g| (g.title.clone(), g.path.clone()))
                .collect();
            if approved.is_empty() {
                return;
            }
            let cond = schedule::probe_windows_conditions(
                engine::any_game_running(&all_roots),
                approved.iter().any(|(_, p)| discovery::steam_patching(p)),
                false,
            );
            let en = metrics::is_english();
            match schedule::check_conditions(&rule, cond) {
                Ok(()) => {
                    last_sched_day.set(Some(today));
                    let method = compact::MODES
                        .get(u.get_method() as usize)
                        .copied()
                        .unwrap_or("LZX");
                    worker_sc.cancel_idle_analysis();
                    u.set_busy(true);
                    u.set_notice(
                        if en {
                            "Schedule due: preparing approved games…"
                        } else {
                            "Jadwal otomatis terpenuhi: menyiapkan game disetujui…"
                        }
                        .into(),
                    );
                    let weak = u.as_weak();
                    let slot = slot_sc.clone();
                    let sslot = sched_slot_sc.clone();
                    worker_sc.send(move |worker_db| {
                        let mut plans = Vec::new();
                        if let Some(db) = worker_db.as_ref() {
                            for (_, path) in approved {
                                // allow_ds is strictly false: DS games always need manual review
                                if let Ok(plan) = engine::prepare_with_ds(db, &path, Some(method), false) {
                                    plans.push(plan);
                                }
                            }
                        }
                        let _ = weak.upgrade_in_event_loop(move |u| {
                            u.set_busy(false);
                            if !plans.is_empty() {
                                *slot.lock().unwrap() = Some(plans);
                                *sslot.lock().unwrap() = Some(rule);
                                u.set_reviewing(true);
                                u.invoke_start();
                            } else {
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
                    u.set_notice(
                        if en {
                            format!("Schedule deferred: {reason}")
                        } else {
                            format!("Jadwal ditunda: {reason}")
                        }
                        .into(),
                    );
                }
            }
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
        if u.get_busy() || !u.get_reviewing() {
            return;
        }
        worker_start.cancel_idle_analysis();
        ds_clear_start.borrow_mut().clear();
        u.set_ds_candidates(rows(vec![]));
        let Some(plan) = pending.lock().unwrap().take() else {
            return;
        };
        let active_sched_rule = sched_slot_start.lock().unwrap().take();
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
                    let _ = performance::apply(mode);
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
                    let res = engine::batch(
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
                    );
                    // Restore normal thread priority on the single persistent worker after batch finishes.
                    let _ = performance::apply(2);
                    res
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
        ui.on_cancel_all_queue(move || {
            let Some(u) = weak_caq.upgrade() else { return };
            u.set_paused(false);
            u.set_stopping(true);
            lq_caq.clear_waiting();
            sig_caq.store(2, Ordering::Release);
            sync_caq(&u);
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
                let _ = performance::apply(mode);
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
                let _ = db.busy_timeout(std::time::Duration::from_millis(500));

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
                            let total_files = plan.count().max(1);
                            let total_bytes = plan.total();
                            let _ = tx_bg.send(UiMsg::LiveTelemetryReset {
                                total_bytes,
                                drive: job.drive.clone(),
                            });
                            let _ = weak.upgrade_in_event_loop(|u| u.invoke_ready());
                            let game_id_prog = job.game_id.clone();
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
                                    lq_prog.update_progress(
                                        &game_id_prog,
                                        frac,
                                        if metrics::is_english() {
                                            format!("{done} / {total} files")
                                        } else {
                                            format!("{done} / {total} file")
                                        },
                                    );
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
                                        let _ = tx_prog.send(UiMsg::QueueSync);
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
                                    let row_summary = if is_comp
                                        && sum.verified == 0
                                        && sum.skipped > 0
                                    {
                                        if en {
                                            format!("Already dense · {} files skipped", sum.skipped)
                                        } else {
                                            format!("Sudah padat · {} file dilewati", sum.skipped)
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
                                        format!("Decompressed {} files · SHA-256 ✓", sum.verified)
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
                                        &ds_sources,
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
                                        u.set_notice(notif_body.into());
                                        if let Some(hist) = recent_opt {
                                            let r4: Vec<Row> = hist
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
                                            u.set_recent_activities(rows(r4));
                                            u.set_history(rows(
                                                hist.into_iter()
                                                    .map(|h| Row {
                                                        key: h.id.to_string().into(),
                                                        name: h.title.into(),
                                                        meta: h.summary.into(),
                                                        ..Default::default()
                                                    })
                                                    .collect(),
                                            ));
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
                                    let _ = total_files;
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

                let _ = performance::apply(2);
                active_bg.store(false, std::sync::atomic::Ordering::Release);
                let def_left = lq_bg
                    .snapshot()
                    .iter()
                    .filter(|j| j.state == queue::LiveJobState::Deferred)
                    .count() as i32;
                let _ = tx_bg.send(UiMsg::QueueSync);
                let _ = weak.upgrade_in_event_loop(move |u| {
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
                    u.invoke_ready();
                    if qflag_bg.load(std::sync::atomic::Ordering::Acquire) {
                        let _ = slint::quit_event_loop();
                    }
                });
            });
        })
    };

    let enqueue_by_key = {
        let data_eq = library.clone();
        let lq_eq = live_queue.clone();
        let kick_eq = kick_live_worker.clone();
        Rc::new(
            move |u: &AppWindow, key: &str, method_opt: Option<&'static str>, allow_ds: bool| {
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
        let enq = enqueue_by_key.clone();
        ui.on_compress_safe_all(move || {
            let Some(u) = weak_all.upgrade() else { return };
            let scope = u.get_scope().to_string();
            let m_idx = u.get_method();
            let method = if m_idx == 4 {
                Some("SMART")
            } else {
                Some(compact::MODES.get(m_idx as usize).copied().unwrap_or("LZX"))
            };
            let keys: Vec<String> = data_all
                .borrow()
                .iter()
                .filter(|g| g.ready() && (scope.is_empty() || g.drive.eq_ignore_ascii_case(&scope)))
                .map(|g| g.path.to_string_lossy().into_owned())
                .collect();
            for k in keys {
                enq(&u, &k, method, false);
            }
        });
    }
    {
        let weak_m = ui.as_weak();
        ui.on_set_method(move |idx| {
            if let Some(u) = weak_m.upgrade() {
                let pref_id = if idx == 4 { 28 } else { 12 + idx };
                u.invoke_preference(pref_id);
            }
        });
    }
    {
        let weak_pd = ui.as_weak();
        let lq_pd = live_queue.clone();
        let data_pd = library.clone();
        let kick_pd = kick_live_worker.clone();
        ui.on_poll_deferred(move || {
            let Some(u) = weak_pd.upgrade() else { return };
            if !lq_pd.has_deferred() || u.get_running() {
                return;
            }
            let roots: Vec<PathBuf> = data_pd
                .borrow()
                .iter()
                .filter(|g| !g.offline)
                .map(|g| g.path.clone())
                .collect();
            let busy = engine::active_gaming_disks(&roots);
            let defer_ssd = u.get_defer_busy_ssd();
            let can_resume = lq_pd.snapshot().iter().any(|j| {
                j.state == queue::LiveJobState::Deferred
                    && (!busy.contains(&j.disk_key) || (!j.is_hdd && !defer_ssd))
            });
            if can_resume {
                kick_pd(&u);
            }
        });
    }

    // Custom Scan Folders & Non-Launcher Detector Callbacks
    {
        let weak_cf = ui.as_weak();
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
                && let Ok(db) = store::connect()
                && let Ok(list) = store::add_custom_scan_root(&db, &dir)
            {
                u.set_custom_folder_count(list.len() as i32);
                u.invoke_scan(false);
            }
        });
    }
    {
        let weak_rm = ui.as_weak();
        ui.on_remove_custom_folder(move |path_s| {
            let Some(u) = weak_rm.upgrade() else { return };
            if let Ok(db) = store::connect()
                && let Ok(list) = store::remove_custom_scan_root(&db, Path::new(path_s.as_str()))
            {
                u.set_custom_folder_count(list.len() as i32);
                u.invoke_scan(false);
            }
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
        ui.on_force_game(move |path_s| {
            let Some(u) = weak_fg.upgrade() else { return };
            if let Ok(db) = store::connect()
                && store::add_forced_game(&db, Path::new(path_s.as_str())).is_ok()
            {
                u.invoke_scan(false);
            }
        });
    }
    {
        let weak_ig = ui.as_weak();
        ui.on_ignore_folder(move |path_s| {
            let Some(u) = weak_ig.upgrade() else { return };
            if let Ok(db) = store::connect()
                && store::add_ignored_folder(&db, Path::new(path_s.as_str())).is_ok()
            {
                u.invoke_scan(false);
            }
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
        ui.on_refresh_locale(move || {
            let Some(u) = weak_loc.upgrade() else { return };
            if let Ok(db) = store::connect() {
                if let Ok(hist) = store::history(&db) {
                    let r4: Vec<Row> = hist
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
                    u.set_recent_activities(rows(r4));
                    let flt = u.get_history_filter();
                    u.set_history(rows(
                        hist.into_iter()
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
                    ));
                }
                for g in data_loc.borrow_mut().iter_mut() {
                    if !g.id.is_empty() {
                        g.recent_jobs = store::recent_game_jobs(&db, &g.id, 3);
                    }
                    if g.offline {
                        g.block_reason = Some(
                            if metrics::is_english() {
                                "Offline drive or folder unreachable"
                            } else {
                                "Drive offline atau folder tidak terjangkau"
                            }
                            .into(),
                        );
                    }
                }
            }
            let scope = u.get_scope().to_string();
            refresh_trends(&u, &scope);
            sync_logs_ui(&u, true);
            sync_loc(&u);
            u.set_notice("".into());
            u.set_update_status("".into());
            u.invoke_refresh();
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
                            *rel_rc.lock().unwrap() = Some(info);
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
            let Some(info) = rel_slot.lock().unwrap().clone() else {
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
                let res = self_update::download_update(&info, &dest, |dl, tot| {
                    if tot > 0 {
                        let frac = dl as f32 / tot as f32;
                        let _ = w_p.upgrade_in_event_loop(move |u| u.set_update_progress(frac));
                    }
                });
                let _ = tx_d.send(res);
                let _ = weak.upgrade_in_event_loop(move |u| {
                    let en = metrics::is_english();
                    match rx_d.recv() {
                        Ok(Ok(path)) => {
                            *staged_rc.lock().unwrap() = Some(path);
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
            let Some(path) = staged_slot.lock().unwrap().clone() else {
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

    // Non-blocking startup auto-update check (max once per 24h)
    if let Ok(db) = store::connect()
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
            std::thread::spawn(move || {
                if let Ok(Some(info)) = self_update::check_latest(env!("CARGO_PKG_VERSION")) {
                    let ver = info.version;
                    let _ = weak_bg.upgrade_in_event_loop(move |u| {
                        u.set_update_available_ver(ver.as_str().into());
                        u.set_update_stage(2);
                        u.set_update_status(
                            if metrics::is_english() {
                                format!("New version v{ver} available on GitHub!")
                            } else {
                                format!("Versi baru v{ver} tersedia di GitHub!")
                            }
                            .into(),
                        );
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
        let empty_sel = std::collections::HashSet::new();
        let empty_icons = std::collections::HashMap::new();
        render(
            &app,
            &[sample],
            "",
            "",
            false,
            &empty_sel,
            &empty_icons,
            &[],
        );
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
                false,
                &std::collections::HashSet::new(),
                &std::collections::HashMap::new(),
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
    app.set_scanned_at("21.15".into());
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
    render(
        &app,
        &sample_games,
        "",
        "",
        false,
        &std::collections::HashSet::new(),
        &qa_icons,
        &[],
    );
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
        render(
            &app,
            &sample_games,
            "",
            "",
            false,
            &std::collections::HashSet::new(),
            &qa_icons,
            &[],
        );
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
            render(
                &app,
                &sample_games,
                "",
                "",
                false,
                &std::collections::HashSet::new(),
                &qa_icons,
                &[],
            );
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
                        render(
                            &app,
                            &sample_games,
                            "",
                            "",
                            false,
                            &std::collections::HashSet::new(),
                            &qa_icons,
                            &[],
                        );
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
                                        render(
                                            &app,
                                            &sample_games,
                                            "",
                                            "",
                                            false,
                                            &std::collections::HashSet::new(),
                                            &qa_icons,
                                            &[],
                                        );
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
                    });
                });
            });
        });
    });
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
