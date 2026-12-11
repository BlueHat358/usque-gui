//! Level log diagnostik (F24). Log jaringan dan kegagalan penting
//! tidak boleh tenggelam di antara log UI (tombol X, tray, frame).
//! Build release menyembunyikan Debug secara bawaan; build dev
//! menampilkan semua. Redaksi rahasia berlaku di semua level.

/// Level satu baris log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    Error,
    Warning,
    Info,
    Debug,
}

impl LogLevel {
    pub fn label_id(&self) -> &'static str {
        match self {
            LogLevel::Error => "Error",
            LogLevel::Warning => "Warning",
            LogLevel::Info => "Info",
            LogLevel::Debug => "Debug",
        }
    }

    /// Awalan baris log/ekspor, mis. "[INFO]".
    pub fn tag(&self) -> &'static str {
        match self {
            LogLevel::Error => "[ERROR]",
            LogLevel::Warning => "[WARN]",
            LogLevel::Info => "[INFO]",
            LogLevel::Debug => "[DEBUG]",
        }
    }

    pub fn all() -> [LogLevel; 4] {
        [
            LogLevel::Error,
            LogLevel::Warning,
            LogLevel::Info,
            LogLevel::Debug,
        ]
    }
}

/// Satu baris log berlevel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub level: LogLevel,
    pub text: String,
}

impl LogEntry {
    pub fn render(&self) -> String {
        format!("{} {}", self.level.tag(), self.text)
    }
}

/// Filter level yang tampil di tab Diagnostik.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogFilter {
    pub error: bool,
    pub warning: bool,
    pub info: bool,
    pub debug: bool,
}

impl LogFilter {
    /// Bawaan build release: Error+Warning+Info (jaringan), Debug
    /// disembunyikan agar log rilis bersih dari kebisingan UI.
    pub fn release_default() -> Self {
        Self {
            error: true,
            warning: true,
            info: true,
            debug: false,
        }
    }

    /// Bawaan build dev: semua level tampil.
    pub fn dev_default() -> Self {
        Self {
            error: true,
            warning: true,
            info: true,
            debug: true,
        }
    }

    /// Bawaan sesuai jenis build pemanggil (`debug_assertions`).
    pub fn for_build(debug_build: bool) -> Self {
        if debug_build {
            Self::dev_default()
        } else {
            Self::release_default()
        }
    }

    pub fn shows(&self, level: LogLevel) -> bool {
        match level {
            LogLevel::Error => self.error,
            LogLevel::Warning => self.warning,
            LogLevel::Info => self.info,
            LogLevel::Debug => self.debug,
        }
    }
}

/// Render baris-baris yang lolos filter menjadi satu teks (untuk
/// tampilan TextEdit dan ekspor file).
pub fn render_filtered(entries: &[LogEntry], filter: &LogFilter) -> String {
    entries
        .iter()
        .filter(|e| filter.shows(e.level))
        .map(|e| e.render())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<LogEntry> {
        vec![
            LogEntry {
                level: LogLevel::Info,
                text: "TUN terhubung".into(),
            },
            LogEntry {
                level: LogLevel::Debug,
                text: "tombol X: close_requested".into(),
            },
            LogEntry {
                level: LogLevel::Error,
                text: "connect gagal".into(),
            },
            LogEntry {
                level: LogLevel::Warning,
                text: "lisensi ditolak".into(),
            },
        ]
    }

    #[test]
    fn release_default_hides_debug() {
        let f = LogFilter::release_default();
        assert!(!f.shows(LogLevel::Debug));
        assert!(f.shows(LogLevel::Error));
        assert!(f.shows(LogLevel::Warning));
        assert!(f.shows(LogLevel::Info));
        let text = render_filtered(&entries(), &f);
        assert!(!text.contains("close_requested"));
        assert!(text.contains("[INFO] TUN terhubung"));
        assert!(text.contains("[ERROR] connect gagal"));
        assert!(text.contains("[WARN] lisensi ditolak"));
    }

    #[test]
    fn dev_default_shows_all() {
        let text = render_filtered(&entries(), &LogFilter::dev_default());
        assert!(text.contains("[DEBUG] tombol X: close_requested"));
        assert_eq!(text.lines().count(), 4);
    }

    #[test]
    fn for_build_picks_default() {
        assert_eq!(LogFilter::for_build(true), LogFilter::dev_default());
        assert_eq!(LogFilter::for_build(false), LogFilter::release_default());
    }

    #[test]
    fn empty_filter_renders_empty() {
        let f = LogFilter {
            error: false,
            warning: false,
            info: false,
            debug: false,
        };
        assert_eq!(render_filtered(&entries(), &f), "");
    }
}
