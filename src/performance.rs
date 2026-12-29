use windows_sys::Win32::System::Threading::*;

#[test]
fn worker_priority() {
    std::thread::spawn(|| {
        for (mode, expected) in [
            (0, THREAD_PRIORITY_IDLE),
            (1, THREAD_PRIORITY_BELOW_NORMAL),
            (2, THREAD_PRIORITY_NORMAL),
            (3, THREAD_PRIORITY_BELOW_NORMAL),
        ] {
            apply(mode).unwrap();
            assert_eq!(unsafe { GetThreadPriority(GetCurrentThread()) }, expected);
        }
        {
            let _guard = PriorityGuard::apply(0).unwrap();
            assert_eq!(
                unsafe { GetThreadPriority(GetCurrentThread()) },
                THREAD_PRIORITY_IDLE
            );
        }
        assert_eq!(
            unsafe { GetThreadPriority(GetCurrentThread()) },
            THREAD_PRIORITY_NORMAL
        );
    })
    .join()
    .unwrap();
}

/// RAII guard that lowers/sets the current thread's scheduling priority and
/// restores `THREAD_PRIORITY_NORMAL` automatically on drop.
pub struct PriorityGuard {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl PriorityGuard {
    pub fn apply(mode: i32) -> std::io::Result<Self> {
        apply(mode)?;
        Ok(Self {
            _not_send: std::marker::PhantomData,
        })
    }
}

impl Drop for PriorityGuard {
    fn drop(&mut self) {
        unsafe {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);
        }
    }
}

pub fn apply(mode: i32) -> std::io::Result<()> {
    let priority = match mode {
        0 => THREAD_PRIORITY_IDLE,
        2 => THREAD_PRIORITY_NORMAL,
        _ => THREAD_PRIORITY_BELOW_NORMAL,
    };
    // This thread is created for one batch and exits when it finishes.
    if unsafe { SetThreadPriority(GetCurrentThread(), priority) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn preference(db: &rusqlite::Connection, update: Option<i32>) -> rusqlite::Result<i32> {
    if let Some(mode @ 0..=3) = update {
        db.execute(
            "INSERT OR REPLACE INTO settings(key,value) VALUES('worker_mode',?)",
            [mode.to_string()],
        )?;
    }
    db.query_row(
        "SELECT coalesce((SELECT value FROM settings WHERE key='worker_mode'),'1')",
        [],
        |row| {
            Ok(match row.get::<_, String>(0)?.as_str() {
                "0" => 0,
                "2" => 2,
                "3" => 3,
                _ => 1,
            })
        },
    )
}
#[test]
fn saved_mode() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch(include_str!("schema.sql")).unwrap();
    assert_eq!(preference(&db, None).unwrap(), 1);
    preference(&db, Some(3)).unwrap();
    assert_eq!(preference(&db, None).unwrap(), 3);
}
