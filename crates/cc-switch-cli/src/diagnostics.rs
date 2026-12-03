//! The daemon redirects stderr to cli-proxy.log, truncated on each restart.
//! Install the log facade here so core diagnostics use that same destination.
use std::io::Write;

struct DaemonLogger;
static LOGGER: DaemonLogger = DaemonLogger;

impl log::Log for DaemonLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::max_level()
            && (metadata.target().starts_with("cc_switch_core")
                || metadata.target().starts_with("cc_switch_cli"))
    }
    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let message = cc_switch_core::diagnostic_text(&record.args().to_string());
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let _ = writeln!(
            std::io::stderr().lock(),
            "{timestamp} {} {}: {message}",
            record.level(),
            record.target()
        );
    }
    fn flush(&self) {
        let _ = std::io::stderr().lock().flush();
    }
}

pub fn install(enabled: bool, level: log::LevelFilter) {
    if !enabled {
        return;
    }
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(level.min(log::LevelFilter::Info));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn logger_process_worker() {
        let Ok(enabled) = std::env::var("CC_SWITCH_LOGGER_TEST") else {
            return;
        };
        super::install(enabled == "on", log::LevelFilter::Info);
        log::error!(target: "cc_switch_core::proxy", "upstream 429: Authorization: Bearer private-token api_key=private-key https://user:pass@example.com/path?token=private-query");
    }

    #[test]
    fn daemon_captures_core_diagnostics_without_credentials_and_honors_switch() {
        for enabled in ["on", "off"] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "diagnostics::tests::logger_process_worker",
                    "--nocapture",
                ])
                .env("CC_SWITCH_LOGGER_TEST", enabled)
                .output()
                .unwrap();
            assert!(output.status.success());
            let stderr = String::from_utf8(output.stderr).unwrap();
            assert_eq!(stderr.contains("upstream 429"), enabled == "on", "{stderr}");
            for credential in ["private-token", "private-key", "private-query", "user:pass"] {
                assert!(!stderr.contains(credential), "{stderr}");
            }
        }
    }
    #[test]
    fn logger_accepts_core_errors_and_honors_off() {
        use log::Log;
        super::install(true, log::LevelFilter::Info);
        let error = log::Metadata::builder()
            .target("cc_switch_core::proxy")
            .level(log::Level::Error)
            .build();
        assert!(super::LOGGER.enabled(&error));
        log::set_max_level(log::LevelFilter::Off);
        assert!(!super::LOGGER.enabled(&error));
    }
}
