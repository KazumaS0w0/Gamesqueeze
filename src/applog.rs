use std::{
    cell::Cell,
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

const MAX_RING_ENTRIES: usize = 2000;
const MAX_REHYDRATE_ENTRIES: usize = 1000;
const MAX_REHYDRATE_BYTES: u64 = 512 * 1024;
const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024;
const MAX_ROTATED_BACKUPS: usize = 3;
const KEEP_DAILY_FILES: usize = 20;
const KEEP_CRASH_FILES: usize = 10;
const RETENTION_DAYS: i64 = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(i32)]
pub enum Level {
    Error = 0,
    Warn = 1,
    Ok = 2,
    Info = 3,
}

impl Level {
    pub fn as_i32(self) -> i32 {
        self as i32
    }

    pub fn code_str(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Ok => "OK",
            Self::Info => "INFO",
        }
    }

    pub fn padded(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN ",
            Self::Ok => "OK   ",
            Self::Info => "INFO ",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Error => "× ERROR",
            Self::Warn => "▲ WARN",
            Self::Ok => "✓ OK",
            Self::Info => "● INFO",
        }
    }

    pub fn from_token(s: &str) -> Option<Self> {
        match s.trim() {
            "ERROR" => Some(Self::Error),
            "WARN" => Some(Self::Warn),
            "OK" => Some(Self::Ok),
            "INFO" => Some(Self::Info),
            _ => None,
        }
    }

    pub fn from_filter(filter: i32) -> Option<Self> {
        match filter {
            1 => Some(Self::Error),
            2 => Some(Self::Warn),
            3 => Some(Self::Ok),
            4 => Some(Self::Info),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Category {
    App = 1,
    Scan = 2,
    Analyze = 3,
    Engine = 4,
    Storage = 5,
    Schedule = 6,
}

impl Category {
    pub fn code_str(self) -> &'static str {
        match self {
            Self::App => "APP",
            Self::Scan => "SCAN",
            Self::Analyze => "ANALYZE",
            Self::Engine => "ENGINE",
            Self::Storage => "STORAGE",
            Self::Schedule => "SCHEDULE",
        }
    }

    pub fn padded(self) -> &'static str {
        match self {
            Self::App => "APP     ",
            Self::Scan => "SCAN    ",
            Self::Analyze => "ANALYZE ",
            Self::Engine => "ENGINE  ",
            Self::Storage => "STORAGE ",
            Self::Schedule => "SCHEDULE",
        }
    }

    pub fn label_localized(self, en: bool) -> &'static str {
        if en {
            match self {
                Self::App => "App",
                Self::Scan => "Scan",
                Self::Analyze => "Analyze",
                Self::Engine => "Engine",
                Self::Storage => "Storage",
                Self::Schedule => "Schedule",
            }
        } else {
            match self {
                Self::App => "Aplikasi",
                Self::Scan => "Pindai",
                Self::Analyze => "Analisis",
                Self::Engine => "Mesin",
                Self::Storage => "Basis Data",
                Self::Schedule => "Jadwal",
            }
        }
    }

    pub fn from_token(s: &str) -> Option<Self> {
        match s.trim() {
            "APP" => Some(Self::App),
            "SCAN" => Some(Self::Scan),
            "ANALYZE" => Some(Self::Analyze),
            "ENGINE" => Some(Self::Engine),
            "STORAGE" => Some(Self::Storage),
            "SCHEDULE" => Some(Self::Schedule),
            _ => None,
        }
    }

    pub fn from_filter(filter: i32) -> Option<Self> {
        match filter {
            1 => Some(Self::App),
            2 => Some(Self::Scan),
            3 => Some(Self::Analyze),
            4 => Some(Self::Engine),
            5 => Some(Self::Storage),
            6 => Some(Self::Schedule),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    pub seq: u64,
    pub timestamp: String,
    pub time_short: String,
    pub level: Level,
    pub category: Category,
    pub code: Option<String>,
    pub target: Option<String>,
    pub message: String,
    pub detail: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogCounts {
    pub total: usize,
    pub errors: usize,
    pub warns: usize,
    pub oks: usize,
    pub infos: usize,
    pub unread_errors: usize,
}

struct LocalStamp {
    date: String,
    full: String,
    short: String,
    compact: String,
    day_ordinal: i64,
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_date_ordinal(date: &str) -> Option<i64> {
    let mut parts = date.split('-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: i64 = parts.next()?.parse().ok()?;
    let d: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

fn local_now() -> LocalStamp {
    use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};
    let mut st = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut st) };
    let date = format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay);
    let short = format!("{:02}:{:02}:{:02}", st.wHour, st.wMinute, st.wSecond);
    let full = format!("{date} {short}.{:03}", st.wMilliseconds);
    let compact = format!(
        "{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
    );
    let day_ordinal = days_from_civil(
        i64::from(st.wYear),
        i64::from(st.wMonth),
        i64::from(st.wDay),
    );
    LocalStamp {
        date,
        full,
        short,
        compact,
        day_ordinal,
    }
}

fn sanitize_single_line(s: &str) -> String {
    s.replace("\r\n", " ;; ")
        .replace(['\n', '\r'], " ;; ")
        .trim()
        .to_owned()
}

fn restore_multiline(s: &str) -> String {
    s.replace(" ;; ", "\n")
}

/// Format one `LogEntry` into an aligned, human-readable, lossless-parseable `.log` line.
pub fn format_log_line(e: &LogEntry) -> String {
    let mut out = format!(
        "{} | {} | {} | ",
        e.timestamp,
        e.level.padded(),
        e.category.padded()
    );
    if let Some(code) = &e.code
        && !code.is_empty()
    {
        out.push('[');
        out.push_str(&sanitize_single_line(code));
        out.push_str("] ");
    }
    if let Some(target) = &e.target
        && !target.is_empty()
    {
        out.push_str(&sanitize_single_line(target));
        out.push_str(" :: ");
    }
    out.push_str(&sanitize_single_line(&e.message));
    if let Some(detail) = &e.detail
        && !detail.is_empty()
    {
        out.push_str(" | detail=");
        out.push_str(&sanitize_single_line(detail));
    }
    out
}

/// Parse one line produced by `format_log_line` back into a `LogEntry`.
pub fn parse_log_line(line: &str, seq: u64) -> Option<LogEntry> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut parts = line.splitn(4, " | ");
    let ts = parts.next()?.trim();
    let lvl = Level::from_token(parts.next()?)?;
    let cat = Category::from_token(parts.next()?)?;
    let rest = parts.next()?.trim();
    if ts.len() < 19 {
        return None;
    }
    let time_short = ts.get(11..19).unwrap_or(ts).to_owned();

    let (head, detail) = match rest.split_once(" | detail=") {
        Some((h, d)) => (
            h.trim(),
            (!d.trim().is_empty()).then(|| restore_multiline(d.trim())),
        ),
        None => (rest, None),
    };

    let (code, after_code) = if let Some(stripped) = head.strip_prefix('[')
        && let Some((c, rem)) = stripped.split_once("] ")
    {
        (Some(c.trim().to_owned()), rem.trim())
    } else {
        (None, head)
    };

    let (target, message) = match after_code.split_once(" :: ") {
        Some((t, m)) => (Some(t.trim().to_owned()), restore_multiline(m.trim())),
        None => (None, restore_multiline(after_code)),
    };

    Some(LogEntry {
        seq,
        timestamp: ts.to_owned(),
        time_short,
        level: lvl,
        category: cat,
        code,
        target,
        message,
        detail,
    })
}

/// Format an entry into a rich multi-line block suitable for the right Detail Drawer or clipboard.
pub fn format_entry_detail(e: &LogEntry, en: bool) -> String {
    let mut lines = Vec::with_capacity(8);
    if en {
        lines.push(format!("Timestamp : {}", e.timestamp));
        lines.push(format!("Level     : {}", e.level.badge()));
        lines.push(format!("Category  : {}", e.category.label_localized(true)));
        if let Some(code) = &e.code {
            lines.push(format!("Code      : {code}"));
        }
        if let Some(target) = &e.target {
            lines.push(format!("Target    : {target}"));
        }
        lines.push(String::new());
        lines.push("Message".to_owned());
        lines.push(e.message.clone());
        if let Some(detail) = &e.detail {
            lines.push(String::new());
            lines.push("Technical Details".to_owned());
            lines.push(detail.clone());
        }
    } else {
        lines.push(format!("Waktu     : {}", e.timestamp));
        lines.push(format!("Tingkat   : {}", e.level.badge()));
        lines.push(format!("Kategori  : {}", e.category.label_localized(false)));
        if let Some(code) = &e.code {
            lines.push(format!("Kode      : {code}"));
        }
        if let Some(target) = &e.target {
            lines.push(format!("Target    : {target}"));
        }
        lines.push(String::new());
        lines.push("Pesan".to_owned());
        lines.push(e.message.clone());
        if let Some(detail) = &e.detail {
            lines.push(String::new());
            lines.push("Rincian Teknis".to_owned());
            lines.push(detail.clone());
        }
    }
    lines.join("\n")
}

/// Format filtered or full entries into a clean human-readable `.log` export report.
pub fn format_plain_export(entries: &[LogEntry]) -> String {
    let mut errs = 0usize;
    let mut warns = 0usize;
    let mut oks = 0usize;
    let mut infos = 0usize;
    for e in entries {
        match e.level {
            Level::Error => errs += 1,
            Level::Warn => warns += 1,
            Level::Ok => oks += 1,
            Level::Info => infos += 1,
        }
    }
    let now = local_now();
    let mut out = String::with_capacity(entries.len() * 140 + 256);
    out.push_str(&format!(
        "# GameSqueeze Log Export · v{} · {}\n",
        env!("CARGO_PKG_VERSION"),
        now.full
    ));
    out.push_str(&format!(
        "# Summary: total={} | ERROR={} | WARN={} | OK={} | INFO={}\n",
        entries.len(),
        errs,
        warns,
        oks,
        infos
    ));
    out.push_str("# Format : TIMESTAMP               | LEVEL | CATEGORY | [CODE] Target :: Message | detail=...\n\n");
    for e in entries {
        out.push_str(&format_log_line(e));
        out.push('\n');
    }
    out
}

/// Format entries into RFC 8259 JSON Lines (`.jsonl`), one valid JSON object per line.
pub fn format_jsonl_export(entries: &[LogEntry]) -> String {
    let mut out = String::with_capacity(entries.len() * 180);
    for e in entries {
        let obj = serde_json::json!({
            "seq": e.seq,
            "timestamp": e.timestamp,
            "level": e.level.code_str(),
            "category": e.category.code_str(),
            "code": e.code,
            "target": e.target,
            "message": e.message,
            "detail": e.detail,
        });
        out.push_str(&obj.to_string());
        out.push('\n');
    }
    out
}

fn daily_file_path(dir: &Path, date: &str) -> PathBuf {
    dir.join(format!("gamesqueeze-{date}.log"))
}

fn rotate_if_oversized(dir: &Path, date: &str, max_bytes: u64) -> io::Result<()> {
    let active = daily_file_path(dir, date);
    let Ok(meta) = fs::metadata(&active) else {
        return Ok(());
    };
    if meta.len() < max_bytes {
        return Ok(());
    }
    // Atomically move the active log to a staging name FIRST so a sharing violation / AV lock
    // never destroys existing .1/.2/.3 backups.
    let staging = dir.join(format!("gamesqueeze-{date}.rotating.log"));
    let _ = fs::remove_file(&staging);
    fs::rename(&active, &staging)?;

    let oldest = dir.join(format!("gamesqueeze-{date}.{MAX_ROTATED_BACKUPS}.log"));
    let _ = fs::remove_file(&oldest);
    for idx in (1..MAX_ROTATED_BACKUPS).rev() {
        let from = dir.join(format!("gamesqueeze-{date}.{idx}.log"));
        let to = dir.join(format!("gamesqueeze-{date}.{}.log", idx + 1));
        if from.exists() {
            let _ = fs::rename(&from, &to);
        }
    }
    let first_backup = dir.join(format!("gamesqueeze-{date}.1.log"));
    fs::rename(&staging, &first_backup)?;
    Ok(())
}

fn daily_sort_key(name: &str) -> (&str, u32) {
    let stem = name
        .strip_prefix("gamesqueeze-")
        .and_then(|s| s.strip_suffix(".log"))
        .unwrap_or(name);
    if let Some((date_part, num_part)) = stem.split_once('.') {
        (date_part, num_part.parse::<u32>().unwrap_or(u32::MAX))
    } else {
        (stem, 0)
    }
}

fn prune_old_logs(dir: &Path, today_ordinal: i64, keep_daily: usize, keep_crashes: usize) {
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut daily_files: Vec<(String, PathBuf)> = Vec::new();
    let mut crash_files: Vec<(String, PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if name.starts_with("gamesqueeze-") && name.ends_with(".log") {
            daily_files.push((name, path));
        } else if name.starts_with("crash-") && name.ends_with(".log") {
            crash_files.push((name, path));
        }
    }
    // Sort newest date first, and within the same date: active (.log = 0) before .1 before .2 before .3.
    daily_files.sort_by(|a, b| {
        let (da, na) = daily_sort_key(&a.0);
        let (db, nb) = daily_sort_key(&b.0);
        db.cmp(da).then_with(|| na.cmp(&nb))
    });
    for (idx, (name, path)) in daily_files.into_iter().enumerate() {
        let date_part = name
            .strip_prefix("gamesqueeze-")
            .and_then(|s| s.get(..10))
            .unwrap_or_default();
        let too_old =
            parse_date_ordinal(date_part).is_some_and(|ord| today_ordinal - ord > RETENTION_DAYS);
        if idx >= keep_daily || too_old {
            let _ = fs::remove_file(path);
        }
    }
    crash_files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in crash_files.into_iter().skip(keep_crashes) {
        let _ = fs::remove_file(path);
    }
}

fn rehydrate_tail(path: &Path, next_seq: &mut u64) -> (VecDeque<LogEntry>, usize) {
    let Ok(mut f) = File::open(path) else {
        return (VecDeque::new(), 0);
    };
    let Ok(meta) = f.metadata() else {
        return (VecDeque::new(), 0);
    };
    let len = meta.len();
    if len == 0 {
        return (VecDeque::new(), 0);
    }
    let start = len.saturating_sub(MAX_REHYDRATE_BYTES);
    if start > 0 && f.seek(SeekFrom::Start(start)).is_err() {
        return (VecDeque::new(), 0);
    }
    let mut raw = Vec::new();
    if f.read_to_end(&mut raw).is_err() {
        return (VecDeque::new(), 0);
    }
    let text = String::from_utf8_lossy(&raw);
    let mut lines = text.lines();
    // If we sought mid-file, drop the first potentially truncated line.
    if start > 0 {
        lines.next();
    }
    let mut ring = VecDeque::new();
    let mut panic_unread = 0usize;
    for line in lines {
        if let Some(entry) = parse_log_line(line, *next_seq) {
            *next_seq += 1;
            if entry.level == Level::Error && entry.code.as_deref() == Some("PANIC") {
                panic_unread += 1;
            }
            if ring.len() >= MAX_REHYDRATE_ENTRIES {
                ring.pop_front();
            }
            ring.push_back(entry);
        }
    }
    (ring, panic_unread)
}

struct LoggerState {
    dir: Option<PathBuf>,
    active_date: String,
    writer: Option<BufWriter<File>>,
    bytes_written: u64,
    rotation_retry_at: u64,
    next_seq: u64,
    entries: VecDeque<LogEntry>,
    unread_errors: usize,
}

impl LoggerState {
    fn new() -> Self {
        Self {
            dir: None,
            active_date: String::new(),
            writer: None,
            bytes_written: 0,
            rotation_retry_at: MAX_LOG_FILE_BYTES,
            next_seq: 1,
            entries: VecDeque::with_capacity(256),
            unread_errors: 0,
        }
    }

    fn ensure_writer(&mut self, date: &str, day_ordinal: i64) {
        let Some(dir) = self.dir.clone() else {
            return;
        };
        let date_changed = self.active_date != date;
        let need_rotate = self.bytes_written >= self.rotation_retry_at;
        if self.writer.is_some() && !date_changed && !need_rotate {
            return;
        }
        if let Some(mut w) = self.writer.take() {
            let _ = w.flush();
        }
        let _ = fs::create_dir_all(&dir);
        if date_changed && !self.active_date.is_empty() {
            prune_old_logs(&dir, day_ordinal, KEEP_DAILY_FILES, KEEP_CRASH_FILES);
            self.rotation_retry_at = MAX_LOG_FILE_BYTES;
        }
        let rot_ok = rotate_if_oversized(&dir, date, MAX_LOG_FILE_BYTES).is_ok();
        let path = daily_file_path(&dir, date);
        if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
            self.bytes_written = file.metadata().map(|m| m.len()).unwrap_or(0);
            self.rotation_retry_at = if rot_ok {
                MAX_LOG_FILE_BYTES
            } else {
                // Active log was temporarily locked (e.g. AV scanner): back off 1 MiB before retry.
                self.bytes_written.saturating_add(1024 * 1024)
            };
            self.active_date = date.to_owned();
            self.writer = Some(BufWriter::new(file));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        level: Level,
        category: Category,
        code: Option<&str>,
        target: Option<&str>,
        message: String,
        detail: Option<String>,
        flush_sync: bool,
    ) -> LogEntry {
        let stamp = local_now();
        let entry = LogEntry {
            seq: self.next_seq,
            timestamp: stamp.full,
            time_short: stamp.short,
            level,
            category,
            code: code.filter(|s| !s.is_empty()).map(str::to_owned),
            target: target.filter(|s| !s.is_empty()).map(str::to_owned),
            message,
            detail: detail.filter(|s| !s.trim().is_empty()),
        };
        self.next_seq += 1;
        if level == Level::Error {
            self.unread_errors = (self.unread_errors + 1).min(MAX_RING_ENTRIES);
        }
        if self.entries.len() >= MAX_RING_ENTRIES {
            self.entries.pop_front();
        }
        self.entries.push_back(entry.clone());

        self.ensure_writer(&stamp.date, stamp.day_ordinal);
        if let Some(w) = self.writer.as_mut() {
            let line = format_log_line(&entry);
            if writeln!(w, "{line}").is_ok() {
                self.bytes_written += (line.len() + 1) as u64;
                let _ = w.flush();
                if flush_sync {
                    let _ = w.get_ref().sync_all();
                }
            }
        }
        entry
    }
}

type UiNotifier = Box<dyn Fn() + Send + Sync>;
static STATE: OnceLock<Mutex<LoggerState>> = OnceLock::new();
static LOG_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();
static NOTIFIER: OnceLock<Mutex<Option<UiNotifier>>> = OnceLock::new();
static NOTIFY_PENDING: AtomicBool = AtomicBool::new(false);

fn state() -> &'static Mutex<LoggerState> {
    STATE.get_or_init(|| Mutex::new(LoggerState::new()))
}

fn lock_state() -> MutexGuard<'static, LoggerState> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

fn log_dir_slot() -> &'static Mutex<Option<PathBuf>> {
    LOG_DIR.get_or_init(|| Mutex::new(None))
}

fn notifier_slot() -> &'static Mutex<Option<UiNotifier>> {
    NOTIFIER.get_or_init(|| Mutex::new(None))
}

fn notify_ui() {
    let guard = notifier_slot().lock().unwrap_or_else(|e| e.into_inner());
    let Some(cb) = guard.as_ref() else {
        return;
    };
    if !NOTIFY_PENDING.swap(true, Ordering::AcqRel) {
        cb();
    }
}

/// Clear coalesced notification flag when the UI thread drains log updates.
pub fn ack_ui_notify() {
    NOTIFY_PENDING.store(false, Ordering::Release);
}

pub fn set_ui_notifier(cb: impl Fn() + Send + Sync + 'static) {
    let mut guard = notifier_slot().lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(Box::new(cb));
    NOTIFY_PENDING.store(false, Ordering::Release);
}

pub fn clear_ui_notifier() {
    let mut guard = notifier_slot().lock().unwrap_or_else(|e| e.into_inner());
    *guard = None;
    NOTIFY_PENDING.store(false, Ordering::Release);
}

/// Initialize persistent file logging in `dir`, prune stale log files (>14 days),
/// and rehydrate today's existing entries so previous errors/crashes are immediately visible.
pub fn init(dir: PathBuf) {
    let stamp = local_now();
    let _ = fs::create_dir_all(&dir);
    prune_old_logs(&dir, stamp.day_ordinal, KEEP_DAILY_FILES, KEEP_CRASH_FILES);
    {
        let mut d = log_dir_slot().lock().unwrap_or_else(|e| e.into_inner());
        *d = Some(dir.clone());
    }
    let today_path = daily_file_path(&dir, &stamp.date);
    let mut st = lock_state();
    let mut seq = 1u64;
    let (rehydrated, panic_unread) = rehydrate_tail(&today_path, &mut seq);
    st.dir = Some(dir);
    st.entries = rehydrated;
    st.next_seq = seq;
    st.unread_errors = panic_unread.min(MAX_RING_ENTRIES);
    st.rotation_retry_at = MAX_LOG_FILE_BYTES;
    st.ensure_writer(&stamp.date, stamp.day_ordinal);
}

pub fn current_dir() -> Option<PathBuf> {
    log_dir_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

pub fn record(
    level: Level,
    category: Category,
    code: Option<&str>,
    target: Option<&str>,
    message: impl Into<String>,
    detail: Option<String>,
) {
    {
        let mut st = lock_state();
        st.push(
            level,
            category,
            code,
            target,
            message.into(),
            detail,
            level == Level::Error,
        );
    }
    notify_ui();
}

pub fn info(category: Category, target: Option<&str>, message: impl Into<String>) {
    record(Level::Info, category, None, target, message, None);
}

pub fn ok(
    category: Category,
    target: Option<&str>,
    message: impl Into<String>,
    detail: Option<String>,
) {
    record(Level::Ok, category, None, target, message, detail);
}

pub fn warn(
    category: Category,
    code: Option<&str>,
    target: Option<&str>,
    message: impl Into<String>,
    detail: Option<String>,
) {
    record(Level::Warn, category, code, target, message, detail);
}

pub fn error(
    category: Category,
    code: Option<&str>,
    target: Option<&str>,
    message: impl Into<String>,
    detail: Option<String>,
) {
    record(Level::Error, category, code, target, message, detail);
}

fn contains_ci(haystack: &str, needle_lower: &str, needle_is_ascii: bool) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if needle_is_ascii && haystack.is_ascii() {
        let nb = needle_lower.as_bytes();
        let hb = haystack.as_bytes();
        return hb.len() >= nb.len() && hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb));
    }
    haystack.to_lowercase().contains(needle_lower)
}

/// Fast zero-clone summary counts for badge/header updates when the Logs page is not open.
pub fn counts() -> LogCounts {
    let st = lock_state();
    let mut c = LogCounts {
        total: st.entries.len(),
        unread_errors: st.unread_errors,
        ..Default::default()
    };
    for entry in &st.entries {
        match entry.level {
            Level::Error => c.errors += 1,
            Level::Warn => c.warns += 1,
            Level::Ok => c.oks += 1,
            Level::Info => c.infos += 1,
        }
    }
    c
}

/// Return matching log entries ordered newest-first for immediate UI inspection.
pub fn snapshot_filtered(
    level_filter: i32,
    category_filter: i32,
    query: &str,
) -> (Vec<LogEntry>, LogCounts) {
    let want_level = Level::from_filter(level_filter);
    let want_cat = Category::from_filter(category_filter);
    let q = query.trim().to_lowercase();
    let q_ascii = q.is_ascii();

    let st = lock_state();
    let mut counts = LogCounts {
        total: st.entries.len(),
        unread_errors: st.unread_errors,
        ..Default::default()
    };
    let mut out = Vec::with_capacity(st.entries.len());
    for entry in st.entries.iter().rev() {
        match entry.level {
            Level::Error => counts.errors += 1,
            Level::Warn => counts.warns += 1,
            Level::Ok => counts.oks += 1,
            Level::Info => counts.infos += 1,
        }
        if want_level.is_some_and(|l| entry.level != l) {
            continue;
        }
        if want_cat.is_some_and(|c| entry.category != c) {
            continue;
        }
        if !q.is_empty() {
            let hit = contains_ci(&entry.message, &q, q_ascii)
                || entry
                    .target
                    .as_deref()
                    .is_some_and(|s| contains_ci(s, &q, q_ascii))
                || entry
                    .code
                    .as_deref()
                    .is_some_and(|s| contains_ci(s, &q, q_ascii))
                || entry
                    .detail
                    .as_deref()
                    .is_some_and(|s| contains_ci(s, &q, q_ascii))
                || contains_ci(entry.category.code_str(), &q, q_ascii)
                || contains_ci(entry.level.code_str(), &q, q_ascii);
            if !hit {
                continue;
            }
        }
        out.push(entry.clone());
    }
    (out, counts)
}

pub fn mark_errors_read() {
    lock_state().unread_errors = 0;
}

/// Clear only the in-memory session view and unread error badge; on-disk daily audit logs stay intact.
pub fn clear_session_view() {
    {
        let mut st = lock_state();
        st.entries.clear();
        st.unread_errors = 0;
    }
    notify_ui();
}

/// Install a panic hook that synchronously flushes both the daily `.log` and a dedicated
/// `crash-YYYY-MM-DD-HHMMSS.log` with location, thread name, and full Rust backtrace.
pub fn install_panic_hook() {
    thread_local! {
        static IN_PANIC_HOOK: Cell<bool> = const { Cell::new(false) };
    }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        if IN_PANIC_HOOK.with(|f| f.replace(true)) {
            prev(panic_info);
            return;
        }
        struct ResetGuard;
        impl Drop for ResetGuard {
            fn drop(&mut self) {
                IN_PANIC_HOOK.with(|f| f.set(false));
            }
        }
        let _guard = ResetGuard;

        let payload = panic_info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| {
                panic_info
                    .payload()
                    .downcast_ref::<String>()
                    .map(String::as_str)
            })
            .unwrap_or("non-string panic payload");
        let location = panic_info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_owned());
        let thread_name = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_owned();
        let bt = std::backtrace::Backtrace::force_capture();
        let detail = format!("thread={thread_name} · location={location}\n{bt}");
        let msg = format!("Application panic: {payload}");
        let stamp = local_now();

        let log_line = match state().try_lock() {
            Ok(mut st) => {
                let entry = st.push(
                    Level::Error,
                    Category::App,
                    Some("PANIC"),
                    Some(&location),
                    msg.clone(),
                    Some(detail.clone()),
                    true,
                );
                format_log_line(&entry)
            }
            Err(_) => format!(
                "{} | ERROR | APP      | [PANIC] {} :: {}",
                stamp.full, location, msg
            ),
        };
        let dir = log_dir_slot().try_lock().ok().and_then(|g| g.clone());
        if let Some(dir) = dir {
            let crash_path = dir.join(format!("crash-{}.log", stamp.compact));
            if let Ok(mut f) = File::create(crash_path) {
                let report = format!(
                    "GameSqueeze Crash Report · v{}\nTimestamp : {}\nThread    : {}\nLocation  : {}\nMessage   : {}\n\nBacktrace:\n{}\n\nLog Line:\n{}\n",
                    env!("CARGO_PKG_VERSION"),
                    stamp.full,
                    thread_name,
                    location,
                    payload,
                    bt,
                    log_line,
                );
                let _ = f.write_all(report.as_bytes());
                let _ = f.sync_all();
            }
        }
        prev(panic_info);
    }));
}

/// Copy UTF-8 text to the Windows clipboard natively using CF_UNICODETEXT (no child process).
pub fn copy_to_clipboard(text: &str) -> io::Result<()> {
    use std::ffi::c_void;
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;
    unsafe extern "system" {
        fn OpenClipboard(hwnd_new_owner: *mut c_void) -> i32;
        fn EmptyClipboard() -> i32;
        fn SetClipboardData(format: u32, mem: *mut c_void) -> *mut c_void;
        fn CloseClipboard() -> i32;
        fn GlobalAlloc(flags: u32, bytes: usize) -> *mut c_void;
        fn GlobalLock(mem: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(mem: *mut c_void) -> i32;
        fn GlobalFree(mem: *mut c_void) -> *mut c_void;
    }
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Err(io::Error::last_os_error());
        }
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            let err = io::Error::last_os_error();
            CloseClipboard();
            return Err(err);
        }
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let err = io::Error::last_os_error();
            GlobalFree(hmem);
            CloseClipboard();
            return Err(err);
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr.cast::<u16>(), wide.len());
        GlobalUnlock(hmem);
        if EmptyClipboard() == 0 {
            let err = io::Error::last_os_error();
            GlobalFree(hmem);
            CloseClipboard();
            return Err(err);
        }
        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            let err = io::Error::last_os_error();
            GlobalFree(hmem);
            CloseClipboard();
            return Err(err);
        }
        CloseClipboard();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k07_log_format_parse_roundtrip() {
        let sample = LogEntry {
            seq: 42,
            timestamp: "2026-12-26 01:30:12.456".into(),
            time_short: "01:30:12".into(),
            level: Level::Error,
            category: Category::Engine,
            code: Some("WOF_FAIL".into()),
            target: Some("Hades".into()),
            message: "Kompresi gagal pada pakchunk0.pak".into(),
            detail: Some("WOF 80070020\nTutup game lalu coba lagi".into()),
        };
        let line = format_log_line(&sample);
        assert!(line.contains("| ERROR | ENGINE   | [WOF_FAIL] Hades :: "));
        assert!(!line.contains('\n'));
        let parsed = parse_log_line(&line, 42).expect("must parse cleanly");
        assert_eq!(parsed, sample);

        let minimal = LogEntry {
            seq: 1,
            timestamp: "2026-12-26 01:30:12.000".into(),
            time_short: "01:30:12".into(),
            level: Level::Info,
            category: Category::App,
            code: None,
            target: None,
            message: "Aplikasi dimulai".into(),
            detail: None,
        };
        let parsed_min = parse_log_line(&format_log_line(&minimal), 1).unwrap();
        assert_eq!(parsed_min, minimal);
    }

    #[test]
    fn k07_rotation_and_retention() {
        let dir = tempfile::tempdir().unwrap();
        let date = "2026-12-26";
        let active = daily_file_path(dir.path(), date);
        fs::write(&active, vec![b'x'; 2048]).unwrap();
        rotate_if_oversized(dir.path(), date, 1024).unwrap();
        assert!(!active.exists());
        assert!(dir.path().join("gamesqueeze-2026-12-26.1.log").exists());

        // Second rollover shifts .1 -> .2
        fs::write(&active, vec![b'y'; 2048]).unwrap();
        rotate_if_oversized(dir.path(), date, 1024).unwrap();
        assert!(dir.path().join("gamesqueeze-2026-12-26.2.log").exists());

        // Retention removes >14-day-old daily files and caps crash logs
        fs::write(dir.path().join("gamesqueeze-2026-11-01.log"), b"old").unwrap();
        fs::write(dir.path().join("gamesqueeze-2026-12-25.log"), b"recent").unwrap();
        for i in 0..12 {
            fs::write(
                dir.path().join(format!("crash-2026-12-26-0000{i:02}.log")),
                b"crash",
            )
            .unwrap();
        }
        let today = parse_date_ordinal("2026-12-26").unwrap();
        prune_old_logs(dir.path(), today, 20, 10);
        assert!(!dir.path().join("gamesqueeze-2026-11-01.log").exists());
        assert!(dir.path().join("gamesqueeze-2026-12-25.log").exists());
        let crash_left = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("crash-"))
            .count();
        assert_eq!(crash_left, 10);
    }

    #[test]
    fn k07_export_formats_and_rehydrate() {
        let dir = tempfile::tempdir().unwrap();
        let path = daily_file_path(dir.path(), "2026-12-26");
        let entries = vec![
            LogEntry {
                seq: 1,
                timestamp: "2026-12-26 01:10:00.000".into(),
                time_short: "01:10:00".into(),
                level: Level::Ok,
                category: Category::Scan,
                code: None,
                target: Some("Library".into()),
                message: "Scan selesai".into(),
                detail: Some("310 ms".into()),
            },
            LogEntry {
                seq: 2,
                timestamp: "2026-12-26 01:10:01.000".into(),
                time_short: "01:10:01".into(),
                level: Level::Error,
                category: Category::App,
                code: Some("PANIC".into()),
                target: Some("main.rs:10".into()),
                message: "Crash uji".into(),
                detail: Some("line1\nline2".into()),
            },
        ];
        let plain = format_plain_export(&entries);
        assert!(plain.contains("ERROR=1 | WARN=0 | OK=1 | INFO=0"));
        fs::write(&path, &plain).unwrap();

        let mut seq = 1u64;
        let (rehydrated, panic_unread) = rehydrate_tail(&path, &mut seq);
        assert_eq!(rehydrated.len(), 2);
        assert_eq!(panic_unread, 1);
        assert_eq!(rehydrated[1].detail.as_deref(), Some("line1\nline2"));

        let jsonl = format_jsonl_export(&entries);
        let parsed_lines: Vec<serde_json::Value> = jsonl
            .lines()
            .map(|l| serde_json::from_str(l).expect("valid JSONL line"))
            .collect();
        assert_eq!(parsed_lines.len(), 2);
        assert_eq!(parsed_lines[0]["level"], "OK");
        assert_eq!(parsed_lines[1]["code"], "PANIC");
    }

    #[test]
    fn k07_ring_filter_and_unread() {
        let mut st = LoggerState::new();
        st.push(
            Level::Info,
            Category::App,
            None,
            None,
            "Startup".into(),
            None,
            false,
        );
        st.push(
            Level::Warn,
            Category::Scan,
            Some("SCAN_REPARSE"),
            Some("Alpha"),
            "Junction dilewati".into(),
            Some("Alpha\\mods".into()),
            false,
        );
        st.push(
            Level::Error,
            Category::Engine,
            Some("WOF_FAIL"),
            Some("Beta"),
            "File terkunci".into(),
            None,
            false,
        );
        assert_eq!(st.unread_errors, 1);
        assert_eq!(st.entries.len(), 3);
    }

    #[test]
    fn s1_notifier_not_latched_before_registration() {
        use std::sync::{Arc, atomic::AtomicUsize};
        clear_ui_notifier();
        // Logging before UI notifier is registered must NOT latch NOTIFY_PENDING = true
        notify_ui();
        let hits = Arc::new(AtomicUsize::new(0));
        let h2 = hits.clone();
        set_ui_notifier(move || {
            h2.fetch_add(1, Ordering::SeqCst);
        });
        notify_ui();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        // Coalesces until acknowledged
        notify_ui();
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        ack_ui_notify();
        notify_ui();
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        clear_ui_notifier();
    }

    #[test]
    fn s4_prune_removes_oldest_rotation_first() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "gamesqueeze-2026-12-26.log",
            "gamesqueeze-2026-12-26.1.log",
            "gamesqueeze-2026-12-26.2.log",
            "gamesqueeze-2026-12-26.3.log",
        ] {
            fs::write(dir.path().join(name), b"x").unwrap();
        }
        let today = parse_date_ordinal("2026-12-26").unwrap();
        prune_old_logs(dir.path(), today, 2, 10);
        assert!(dir.path().join("gamesqueeze-2026-12-26.log").exists());
        assert!(dir.path().join("gamesqueeze-2026-12-26.1.log").exists());
        assert!(!dir.path().join("gamesqueeze-2026-12-26.2.log").exists());
        assert!(!dir.path().join("gamesqueeze-2026-12-26.3.log").exists());
    }
}
