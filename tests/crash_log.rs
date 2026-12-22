//! The log file. This test has its own process, because the panic hook is global.

use water_activity::crash::{MAX_LOG_BYTES, append, install};

#[test]
fn panics_and_warnings_are_written_and_the_log_has_a_limit() {
    let dir = std::env::temp_dir().join(format!("wa-crash-log-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // A full log of an earlier start is moved.
    let full = vec![b'x'; usize::try_from(MAX_LOG_BYTES).unwrap()];
    std::fs::write(dir.join("water-activity.log"), &full).unwrap();

    let path = install(&dir).unwrap();
    let old = std::fs::metadata(dir.join("water-activity.old.log")).unwrap();
    assert_eq!(old.len(), MAX_LOG_BYTES);

    log::warn!("a warning of a library");
    log::info!("not written");
    let thread = std::thread::Builder::new().name("probe".to_owned());
    let panicked = thread.spawn(|| panic!("simulated failure")).unwrap();
    assert!(panicked.join().is_err());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.contains("WARN crash_log: a warning of a library"),
        "{text}"
    );
    assert!(!text.contains("not written"), "{text}");
    assert!(text.contains("PANIC in thread probe"), "{text}");
    assert!(text.contains("simulated failure"), "{text}");
    assert!(text.contains(env!("CARGO_PKG_VERSION")), "{text}");

    std::fs::write(&path, &full).unwrap();
    append(&path, "too much");
    assert_eq!(std::fs::metadata(&path).unwrap().len(), MAX_LOG_BYTES);
    std::fs::remove_dir_all(&dir).unwrap();
}
