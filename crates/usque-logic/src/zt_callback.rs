//! Penangkapan token Zero Trust otomatis via callback scheme
//! `com.cloudflare.warp://` (F25, amendemen m8).
//!
//! Sesudah login SSO di `https://<team>.cloudflareaccess.com/warp`,
//! browser diarahkan ke callback
//! `com.cloudflare.warp://<team>.cloudflareaccess.com/auth?token=<JWT>`.
//! Di Android callback itu ditangkap intent-filter aplikasi; di Linux
//! ditangkap handler `x-scheme-handler/com.cloudflare.warp`.
//!
//! Validasi ketat meniru mekanisme George (usque-app
//! `zero_trust_callback.dart`): scheme persis `com.cloudflare.warp`,
//! host persis `<team>.cloudflareaccess.com`, path persis `/auth`,
//! tepat satu parameter query `token` tidak kosong, tanpa
//! userinfo/port/fragment, panjang maksimum 64 KiB. Callback hanya
//! diterima bila sesi enrollment sedang menunggu tim yang sama.

use serde::{Deserialize, Serialize};

/// Scheme callback enrollment WARP resmi.
pub const ZT_CALLBACK_SCHEME: &str = "com.cloudflare.warp";
/// Mime type handler scheme untuk .desktop.
pub const ZT_SCHEME_MIME: &str = "x-scheme-handler/com.cloudflare.warp";
/// Nama file .desktop handler callback.
pub const ZT_DESKTOP_ID: &str = "usque-gui-zt.desktop";
/// Panjang maksimum URL callback; di atas ini ditolak sebelum parsing.
pub const MAX_CALLBACK_LEN: usize = 64 * 1024;
/// Umur maksimum sesi enrollment menunggu callback (detik).
pub const ZT_SESSION_TTL_SECS: u64 = 600;

/// Callback yang lolos validasi bentuk (belum tentu cocok sesi).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZtCallback {
    /// Host ternormalisasi huruf kecil, mis. `namatim.cloudflareaccess.com`.
    pub host: String,
    /// Team token (JWT) hasil percent-decode.
    pub token: String,
}

/// Alasan callback ditolak. Semua penolakan bersifat diam-diam di
/// handler (exit 0 tanpa file token); enum ini untuk tes + log debug.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZtCallbackError {
    TooLong,
    BadScheme,
    HasFragment,
    BadAuthority,
    BadHost,
    BadPath,
    BadQuery,
    EmptyToken,
    TeamMismatch,
    NoSession,
}

fn valid_host_label(label: &str) -> bool {
    !label.is_empty()
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Host callback harus persis `<label>.cloudflareaccess.com` dengan
/// satu label tim yang valid.
fn valid_callback_host(host: &str) -> bool {
    match host.strip_suffix(".cloudflareaccess.com") {
        Some(team) => !team.contains('.') && valid_host_label(team),
        None => false,
    }
}

/// Percent-decode sederhana; `%` tanpa dua digit hex valid ditolak.
fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Parse + validasi bentuk callback tanpa konteks sesi.
pub fn parse_callback(uri: &str) -> Result<ZtCallback, ZtCallbackError> {
    if uri.len() > MAX_CALLBACK_LEN {
        return Err(ZtCallbackError::TooLong);
    }
    if uri.contains('#') {
        return Err(ZtCallbackError::HasFragment);
    }
    // Scheme persis (huruf scheme tidak peka kapital per RFC 3986).
    let (scheme, rest) = uri.split_once("://").ok_or(ZtCallbackError::BadScheme)?;
    if !scheme.eq_ignore_ascii_case(ZT_CALLBACK_SCHEME) {
        return Err(ZtCallbackError::BadScheme);
    }
    // Authority: sampai '/' pertama; tanpa userinfo, tanpa port.
    let (authority, path_query) = rest.split_once('/').ok_or(ZtCallbackError::BadPath)?;
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return Err(ZtCallbackError::BadAuthority);
    }
    let host = authority.to_ascii_lowercase();
    if !valid_callback_host(&host) {
        return Err(ZtCallbackError::BadHost);
    }
    // Path persis /auth diikuti query.
    let query = path_query
        .strip_prefix("auth?")
        .ok_or(ZtCallbackError::BadPath)?;
    // Tepat satu parameter query bernama token.
    let mut parts = query.split('&');
    let only = parts.next().ok_or(ZtCallbackError::BadQuery)?;
    if parts.next().is_some() {
        return Err(ZtCallbackError::BadQuery);
    }
    let (key, raw_value) = only.split_once('=').ok_or(ZtCallbackError::BadQuery)?;
    if key != "token" {
        return Err(ZtCallbackError::BadQuery);
    }
    let token = percent_decode(raw_value).ok_or(ZtCallbackError::BadQuery)?;
    if token.trim().is_empty() {
        return Err(ZtCallbackError::EmptyToken);
    }
    Ok(ZtCallback { host, token })
}

/// Validasi callback terhadap tim yang diharapkan sesi.
/// `expected_host = None` berarti tidak ada sesi menunggu: callback
/// ditolak `NoSession` (jalur "GUI tidak berjalan" memakai
/// `parse_callback` langsung, bukan fungsi ini).
pub fn validate_callback(
    uri: &str,
    expected_host: Option<&str>,
) -> Result<ZtCallback, ZtCallbackError> {
    let expected = expected_host.ok_or(ZtCallbackError::NoSession)?;
    let cb = parse_callback(uri)?;
    if cb.host != expected.to_ascii_lowercase() {
        return Err(ZtCallbackError::TeamMismatch);
    }
    Ok(cb)
}

/// State sesi enrollment yang ditulis GUI ke `zt-pending.json` saat
/// tombol Dapatkan token ditekan; handler `--zt-callback` membacanya
/// untuk tahu tim mana yang sedang ditunggu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZtPending {
    /// Host tim ternormalisasi, mis. `namatim.cloudflareaccess.com`.
    pub team: String,
    /// Unix detik saat sesi dimulai.
    pub dibuat_pada: u64,
}

impl ZtPending {
    /// Sesi masih segar (belum lewat TTL) pada `now_unix`?
    pub fn is_fresh(&self, now_unix: u64) -> bool {
        now_unix >= self.dibuat_pada && now_unix - self.dibuat_pada <= ZT_SESSION_TTL_SECS
    }
}

/// Sesi enrollment di sisi GUI: tim yang ditunggu + token yang sudah
/// diterima tetapi belum dikonsumsi UI.
#[derive(Debug, Default, Clone)]
pub struct ZtEnrollmentSession {
    expected_host: Option<String>,
    token: Option<String>,
}

impl ZtEnrollmentSession {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mulai sesi menunggu callback untuk host tim; mengembalikan URL
    /// enrollment yang dibuka di browser.
    pub fn begin(&mut self, team_host: &str) -> String {
        self.expected_host = Some(team_host.to_ascii_lowercase());
        self.token = None;
        crate::profiles::enrollment_url(team_host)
    }

    pub fn is_waiting(&self) -> bool {
        self.expected_host.is_some()
    }

    pub fn expected_host(&self) -> Option<&str> {
        self.expected_host.as_deref()
    }

    /// Terima callback mentah; true hanya bila valid DAN cocok tim
    /// sesi ini. Token tersimpan sampai `consume`.
    pub fn accept(&mut self, uri: &str) -> bool {
        match validate_callback(uri, self.expected_host.as_deref()) {
            Ok(cb) => {
                self.token = Some(cb.token);
                true
            }
            Err(_) => false,
        }
    }

    /// Ambil token yang diterima (sekali pakai) dan tutup sesi.
    pub fn consume(&mut self) -> Option<String> {
        let token = self.token.take();
        if token.is_some() {
            self.expected_host = None;
        }
        token
    }

    /// Batalkan sesi (token + tim yang ditunggu dibuang).
    pub fn cancel(&mut self) {
        self.expected_host = None;
        self.token = None;
    }
}

/// Render isi file .desktop handler scheme. Path exe di-quote bila
/// mengandung spasi/karakter khusus desktop-entry.
pub fn render_desktop_entry(exe_path: &str) -> String {
    let exec_path = if exe_path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '_' | '-'))
    {
        exe_path.to_string()
    } else {
        let escaped = exe_path.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    };
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Usque Zero Trust Callback\n\
         Comment=Menangkap token enrollment Zero Trust untuk Usque GUI\n\
         Exec={exec_path} --zt-callback %u\n\
         Terminal=false\n\
         NoDisplay=true\n\
         MimeType={ZT_SCHEME_MIME};\n"
    )
}

/// Apakah isi .desktop yang ada sudah menunjuk exe ini sebagai
/// handler `--zt-callback`?
pub fn desktop_entry_points_to(content: &str, exe_path: &str) -> bool {
    content.lines().any(|line| {
        line.strip_prefix("Exec=")
            .map(|exec| exec.contains(exe_path) && exec.contains("--zt-callback"))
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "com.cloudflare.warp://namatim.cloudflareaccess.com/auth?token=aaa.bbb.ccc";

    #[test]
    fn parse_callback_valid() {
        let cb = parse_callback(GOOD).unwrap();
        assert_eq!(cb.host, "namatim.cloudflareaccess.com");
        assert_eq!(cb.token, "aaa.bbb.ccc");
    }

    #[test]
    fn parse_callback_percent_decodes_token() {
        let cb = parse_callback(
            "com.cloudflare.warp://namatim.cloudflareaccess.com/auth?token=aaa%2Ebbb.ccc",
        )
        .unwrap();
        assert_eq!(cb.token, "aaa.bbb.ccc");
    }

    #[test]
    fn parse_callback_rejects_too_long_before_parsing() {
        let long = format!(
            "com.cloudflare.warp://namatim.cloudflareaccess.com/auth?token={}",
            "a".repeat(MAX_CALLBACK_LEN)
        );
        assert_eq!(parse_callback(&long), Err(ZtCallbackError::TooLong));
    }

    #[test]
    fn parse_callback_rejects_bad_scheme_fragment_authority() {
        assert_eq!(
            parse_callback("https://namatim.cloudflareaccess.com/auth?token=x"),
            Err(ZtCallbackError::BadScheme)
        );
        assert_eq!(
            parse_callback("com.cloudflare.warp://namatim.cloudflareaccess.com/auth?token=x#frag"),
            Err(ZtCallbackError::HasFragment)
        );
        assert_eq!(
            parse_callback("com.cloudflare.warp://user@namatim.cloudflareaccess.com/auth?token=x"),
            Err(ZtCallbackError::BadAuthority)
        );
        assert_eq!(
            parse_callback("com.cloudflare.warp://namatim.cloudflareaccess.com:443/auth?token=x"),
            Err(ZtCallbackError::BadAuthority)
        );
    }

    #[test]
    fn parse_callback_rejects_bad_host_and_path() {
        assert_eq!(
            parse_callback("com.cloudflare.warp://evil.example.com/auth?token=x"),
            Err(ZtCallbackError::BadHost)
        );
        assert_eq!(
            parse_callback("com.cloudflare.warp://sub.namatim.cloudflareaccess.com/auth?token=x"),
            Err(ZtCallbackError::BadHost)
        );
        assert_eq!(
            parse_callback("com.cloudflare.warp://namatim.cloudflareaccess.com/login?token=x"),
            Err(ZtCallbackError::BadPath)
        );
        assert_eq!(
            parse_callback("com.cloudflare.warp://namatim.cloudflareaccess.com/auth"),
            Err(ZtCallbackError::BadPath)
        );
    }

    #[test]
    fn parse_callback_rejects_bad_query() {
        // Token ganda.
        assert_eq!(
            parse_callback(
                "com.cloudflare.warp://namatim.cloudflareaccess.com/auth?token=a&token=b"
            ),
            Err(ZtCallbackError::BadQuery)
        );
        // Parameter lain.
        assert_eq!(
            parse_callback("com.cloudflare.warp://namatim.cloudflareaccess.com/auth?foo=a"),
            Err(ZtCallbackError::BadQuery)
        );
        // Token kosong.
        assert_eq!(
            parse_callback("com.cloudflare.warp://namatim.cloudflareaccess.com/auth?token="),
            Err(ZtCallbackError::EmptyToken)
        );
        // Percent-encoding rusak.
        assert_eq!(
            parse_callback("com.cloudflare.warp://namatim.cloudflareaccess.com/auth?token=%zz"),
            Err(ZtCallbackError::BadQuery)
        );
    }

    #[test]
    fn validate_callback_requires_matching_session_team() {
        assert!(validate_callback(GOOD, Some("namatim.cloudflareaccess.com")).is_ok());
        assert_eq!(
            validate_callback(GOOD, Some("timlain.cloudflareaccess.com")),
            Err(ZtCallbackError::TeamMismatch)
        );
        assert_eq!(
            validate_callback(GOOD, None),
            Err(ZtCallbackError::NoSession)
        );
    }

    #[test]
    fn session_begin_accept_consume_cancel() {
        let mut s = ZtEnrollmentSession::new();
        assert!(!s.is_waiting());
        assert!(!s.accept(GOOD), "tanpa sesi harus ditolak");
        let url = s.begin("NamaTim.cloudflareaccess.com");
        assert_eq!(url, "https://NamaTim.cloudflareaccess.com/warp");
        assert!(s.is_waiting());
        assert!(
            !s.accept("com.cloudflare.warp://timlain.cloudflareaccess.com/auth?token=x.y.z"),
            "tim lain harus ditolak"
        );
        assert!(s.accept(GOOD));
        assert_eq!(s.consume().as_deref(), Some("aaa.bbb.ccc"));
        assert!(!s.is_waiting(), "consume menutup sesi");
        assert_eq!(s.consume(), None);
        s.begin("namatim.cloudflareaccess.com");
        s.cancel();
        assert!(!s.is_waiting());
        assert!(!s.accept(GOOD));
    }

    #[test]
    fn pending_freshness_ttl() {
        let p = ZtPending {
            team: "namatim.cloudflareaccess.com".into(),
            dibuat_pada: 1000,
        };
        assert!(p.is_fresh(1000));
        assert!(p.is_fresh(1000 + ZT_SESSION_TTL_SECS));
        assert!(!p.is_fresh(1000 + ZT_SESSION_TTL_SECS + 1));
        assert!(!p.is_fresh(999));
    }

    #[test]
    fn desktop_entry_render_and_match() {
        let content = render_desktop_entry("/usr/local/bin/usque-gui");
        assert!(content.contains("MimeType=x-scheme-handler/com.cloudflare.warp;"));
        assert!(content.contains("Exec=/usr/local/bin/usque-gui --zt-callback %u"));
        assert!(desktop_entry_points_to(
            &content,
            "/usr/local/bin/usque-gui"
        ));
        assert!(!desktop_entry_points_to(&content, "/opt/lain/usque-gui"));
        let spaced = render_desktop_entry("/home/user/My Apps/usque-gui");
        assert!(spaced.contains("Exec=\"/home/user/My Apps/usque-gui\" --zt-callback %u"));
    }
}
