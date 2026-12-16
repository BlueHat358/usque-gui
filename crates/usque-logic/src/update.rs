//! Keputusan murni soal versi + update OTA (F27, laporan lapangan
//! BlueHat 16 Desember 2026):
//! - Bug 1: paket berjalan (AppImage/zip baru) vs komponen terpasang
//!   di sistem bisa beda versi diam-diam; GUI harus membandingkan
//!   dan menawarkan perbarui, tidak pernah downgrade diam-diam.
//! - OTA: cek rilis GitHub, pilih asset sesuai bentuk paket,
//!   verifikasi SHA256 sebelum apa pun dijalankan/dipasang.
//! - Bug 3: keputusan single-instance (instance kedua menampilkan
//!   jendela instance pertama lalu keluar).
//!
//! Tanpa jaringan/filesystem di sini: pemanggil menyuplai fakta.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

/// Versi semver sederhana x.y.z (prerelease/build diabaikan untuk
/// perbandingan rilis final; tag prerelease lama sudah dihapus).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// Parse "0.1.5", "v0.1.5", "0.1" (-> 0.1.0). Spasi di tepi
    /// ditoleransi (isi file VERSION). Selain itu None.
    pub fn parse(raw: &str) -> Option<Version> {
        let s = raw.trim();
        let s = s
            .strip_prefix('v')
            .or_else(|| s.strip_prefix('V'))
            .unwrap_or(s);
        // Buang akhiran prerelease/build untuk perbandingan dasar.
        let core = s.split(['-', '+']).next()?;
        let mut parts = core.split('.');
        let major: u64 = parts.next()?.parse().ok()?;
        let minor: u64 = match parts.next() {
            Some(p) => p.parse().ok()?,
            None => 0,
        };
        let patch: u64 = match parts.next() {
            Some(p) => p.parse().ok()?,
            None => 0,
        };
        if parts.next().is_some() {
            return None;
        }
        Some(Version {
            major,
            minor,
            patch,
        })
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch))
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Hubungan versi paket berjalan vs komponen terpasang (Bug 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstalledVersionDecision {
    /// Tidak ada komponen terpasang: tidak ada yang dibandingkan.
    NotInstalled,
    /// Terpasang sama dengan paket berjalan.
    UpToDate,
    /// Paket berjalan lebih baru: tawarkan "Perbarui komponen
    /// terpasang". `installed` None = instalasi lama sebelum file
    /// VERSION ada (versi tidak tercatat, dianggap lebih lama).
    PackageNewer { installed: Option<Version> },
    /// Terpasang lebih baru dari paket berjalan: beri tahu jujur,
    /// jangan tawarkan downgrade.
    InstalledNewer { installed: Version },
}

/// Keputusan Bug 1 dari fakta pemanggil:
/// - `running`: versi paket/GUI yang sedang berjalan.
/// - `installed`: versi komponen terpasang (file VERSION atau
///   status helper), None bila tidak tercatat/tidak terbaca.
/// - `helper_installed`: ada komponen terpasang di sistem (socket
///   helper / folder lib ada).
/// - `running_is_installed_gui`: GUI berjalan adalah binary
///   terpasang itu sendiri (mis. /usr/lib/usque-gui/usque-gui),
///   sehingga versi berjalan = versi terpasang secara definisi
///   walau VERSION belum tercatat.
pub fn installed_version_decision(
    running: Version,
    installed: Option<Version>,
    helper_installed: bool,
    running_is_installed_gui: bool,
) -> InstalledVersionDecision {
    if !helper_installed {
        return InstalledVersionDecision::NotInstalled;
    }
    match installed {
        Some(v) => match running.cmp(&v) {
            Ordering::Greater => InstalledVersionDecision::PackageNewer { installed: Some(v) },
            Ordering::Less => InstalledVersionDecision::InstalledNewer { installed: v },
            Ordering::Equal => InstalledVersionDecision::UpToDate,
        },
        None => {
            if running_is_installed_gui {
                // GUI terpasang menjalankan komponennya sendiri;
                // tanpa VERSION tidak ada bukti beda versi.
                InstalledVersionDecision::UpToDate
            } else {
                // Instalasi lama (sebelum VERSION dicatat) dan paket
                // berjalan bukan GUI terpasang: kasus persis laporan
                // lapangan (AppImage baru di atas install lama).
                InstalledVersionDecision::PackageNewer { installed: None }
            }
        }
    }
}

/// Bentuk paket yang sedang berjalan, menentukan asset OTA.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageForm {
    /// File .AppImage (env APPIMAGE menunjuk file-nya).
    AppImage,
    /// GUI terpasang di sistem (/usr/lib/usque-gui, /usr/bin, …).
    Installed,
    /// Folder paket zip hasil ekstrak (dist + scripts).
    Zip,
}

impl PackageForm {
    pub fn label_id(&self) -> &'static str {
        match self {
            PackageForm::AppImage => "AppImage",
            PackageForm::Installed => "terpasang di sistem",
            PackageForm::Zip => "paket zip",
        }
    }
}

/// Satu asset rilis GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// Rilis terbaru: versi dari redirect halaman rilis GitHub,
/// catatan dari feed atom, asset dari pola nama deterministik.
/// Sengaja TANPA api.github.com: API tanpa auth dibatasi
/// 60 request/jam per IP dan egress WARP adalah IP bersama,
/// sehingga cek update di lapangan kena HTTP 403 (16 Desember
/// 2026) walau rilisnya ada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: Version,
    pub name: String,
    pub notes: String,
    pub assets: Vec<ReleaseAsset>,
}

/// Repo rilis resmi.
pub const GITHUB_REPO: &str = "BlueHat358/usque-gui";

/// Halaman "rilis terbaru" GitHub: menjawab redirect 302 ke
/// `.../releases/tag/vX.Y.Z`. Halaman web biasa, bukan API
/// berkuota.
pub fn latest_release_url() -> String {
    format!("https://github.com/{GITHUB_REPO}/releases/latest")
}

/// Feed atom rilis (publik, tanpa kuota API) untuk catatan rilis.
pub fn releases_atom_url() -> String {
    format!("https://github.com/{GITHUB_REPO}/releases.atom")
}

/// Halaman rilis satu tag.
pub fn release_page_url(tag: &str) -> String {
    format!("https://github.com/{GITHUB_REPO}/releases/tag/{tag}")
}

/// Parse header Location redirect `releases/latest` menjadi
/// (tag, versi). Hanya menerima URL persis repo ini:
/// `https://github.com/BlueHat358/usque-gui/releases/tag/vX.Y.Z`
/// (query/fragment ditoleransi, path lain ditolak).
pub fn parse_latest_redirect_location(location: &str) -> Result<(String, Version), String> {
    let prefix = format!("https://github.com/{GITHUB_REPO}/releases/tag/");
    let rest = location
        .trim()
        .strip_prefix(&prefix)
        .ok_or_else(|| format!("redirect rilis tidak dikenali: {location}"))?;
    let tag = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    if tag.is_empty() {
        return Err(format!("redirect rilis tanpa tag: {location}"));
    }
    let version = Version::parse(&tag).ok_or_else(|| format!("tag rilis bukan semver: {tag}"))?;
    Ok((tag, version))
}

/// Asset rilis dari pola nama deterministik workflow rilis:
/// zip + AppImage, masing-masing dengan `.sha256`. Ukuran 0 =
/// belum diketahui (diisi pemanggil dari HEAD bila bisa).
pub fn deterministic_release_assets(version: Version) -> Vec<ReleaseAsset> {
    let tag = format!("v{version}");
    let names = [
        format!("usque-gui-v{version}-linux-amd64.zip"),
        format!("usque-gui-v{version}-x86_64.AppImage"),
    ];
    let mut assets = Vec::new();
    for name in names {
        for suffix in ["", ".sha256"] {
            let full = format!("{name}{suffix}");
            assets.push(ReleaseAsset {
                url: format!("https://github.com/{GITHUB_REPO}/releases/download/{tag}/{full}"),
                name: full,
                size: 0,
            });
        }
    }
    assets
}

/// ReleaseInfo dari tag hasil redirect + catatan (boleh kosong:
/// pemanggil mengisi tautan rilis sebagai cadangan).
pub fn release_info_from_tag(tag: &str, version: Version, notes: String) -> ReleaseInfo {
    ReleaseInfo {
        tag: tag.to_string(),
        version,
        name: format!("Usque GUI {tag}"),
        notes,
        assets: deterministic_release_assets(version),
    }
}

/// Ambil catatan rilis satu tag dari feed atom GitHub. Entri
/// dicocokkan lewat tautan `.../releases/tag/<tag>`; isi HTML
/// yang ter-escape di-decode dan tag-nya dibuang jadi teks polos
/// ringkas. None bila entri/isi tidak ditemukan (cek update
/// tidak boleh gagal hanya karena catatan).
pub fn parse_atom_release_notes(atom: &str, tag: &str) -> Option<String> {
    let marker = format!("/releases/tag/{tag}\"");
    for entry in atom.split("<entry>").skip(1) {
        let entry = entry.split("</entry>").next().unwrap_or(entry);
        if !entry.contains(&marker) {
            continue;
        }
        let title = extract_xml_text(entry, "title")
            .map(|t| decode_entities(&t).trim().to_string())
            .unwrap_or_default();
        let body = extract_xml_text(entry, "content")
            .map(|c| html_to_text(&decode_entities(&c)))
            .unwrap_or_default();
        let mut notes = String::new();
        if !title.is_empty() {
            notes.push_str(&title);
        }
        if !body.is_empty() {
            if !notes.is_empty() {
                notes.push_str("\n\n");
            }
            notes.push_str(&body);
        }
        if notes.trim().is_empty() {
            return None;
        }
        const MAX_NOTES_CHARS: usize = 3000;
        if notes.chars().count() > MAX_NOTES_CHARS {
            notes = notes.chars().take(MAX_NOTES_CHARS).collect();
            notes.push('…');
        }
        return Some(notes);
    }
    None
}

fn extract_xml_text(xml: &str, tag: &str) -> Option<String> {
    // <tag ...>isi</tag> — atribut apa pun ditoleransi.
    let open = format!("<{tag}");
    let start = xml.find(&open)? + open.len();
    let after = &xml[start..];
    let gt = after.find('>')?;
    if after[..gt].trim_end().ends_with('/') {
        return None; // elemen kosong <tag/>
    }
    let inner = &after[gt + 1..];
    let close = format!("</{tag}>");
    let end = inner.find(&close)?;
    Some(inner[..end].to_string())
}

/// Decode entitas XML/HTML dasar + numerik desimal/heksadesimal.
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        let Some(semi) = tail.find(';').filter(|&i| i <= 10) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse::<u32>().ok()))
                .and_then(char::from_u32),
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &tail[semi + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// HTML -> teks polos ringkas: elemen blok jadi baris baru,
/// tag lain dibuang, entitas tersisa di-decode, baris kosong
/// beruntun diringkas.
fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        out.push_str(&rest[..lt]);
        let tail = &rest[lt..];
        let Some(gt) = tail.find('>') else {
            break;
        };
        let tag = tail[1..gt].trim().to_ascii_lowercase();
        let name = tag
            .trim_start_matches('/')
            .split([' ', '/'])
            .next()
            .unwrap_or("");
        if matches!(
            name,
            "br" | "p"
                | "li"
                | "ul"
                | "ol"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "div"
                | "tr"
                | "pre"
                | "blockquote"
        ) {
            out.push('\n');
        }
        rest = &tail[gt + 1..];
    }
    out.push_str(rest);
    let decoded = decode_entities(&out);
    let mut lines: Vec<&str> = Vec::new();
    for line in decoded.lines() {
        let line = line.trim();
        if line.is_empty() {
            if lines.last().is_some_and(|l: &&str| !l.is_empty()) {
                lines.push("");
            }
        } else {
            lines.push(line);
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

/// Klasifikasi kegagalan cek update agar pesannya jujur dan
/// spesifik, bukan "status code 403" mentah.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckError {
    /// Jaringan putus/sesaat (reset, timeout, DNS, …).
    Network(String),
    /// HTTP 403/429: kemungkinan batas GitHub untuk IP bersama.
    RateLimited(u16),
    /// HTTP 404: tidak ada rilis/asset yang dicari.
    NotFound(String),
    /// HTTP lain.
    Http(u16),
    /// Respons tidak dikenali.
    Invalid(String),
}

impl UpdateCheckError {
    /// Inti pesan tanpa awalan konteks, agar jalur unduh bisa
    /// memakai klasifikasi yang sama dengan awalannya sendiri.
    pub fn detail_id(&self) -> String {
        match self {
            UpdateCheckError::Network(detail) => format!(
                "jaringan bermasalah ({detail}). Periksa koneksi lalu coba lagi."
            ),
            UpdateCheckError::RateLimited(status) => format!(
                "GitHub menjawab HTTP {status}, kemungkinan batas permintaan                  untuk IP bersama (mis. egress WARP). Coba lagi nanti."
            ),
            UpdateCheckError::NotFound(what) => {
                format!("{what} tidak ditemukan di GitHub.")
            }
            UpdateCheckError::Http(status) => {
                format!("GitHub menjawab HTTP {status}. Coba lagi nanti.")
            }
            UpdateCheckError::Invalid(detail) => {
                format!("respons GitHub tidak dikenali ({detail}).")
            }
        }
    }

    pub fn message_id(&self) -> String {
        format!("cek update gagal: {}", self.detail_id())
    }
}

/// Klasifikasi status HTTP cek update. None = status yang
/// ditangani pemanggil (200/redirect).
pub fn classify_update_http_status(status: u16, what: &str) -> Option<UpdateCheckError> {
    match status {
        200..=399 => None,
        403 | 429 => Some(UpdateCheckError::RateLimited(status)),
        404 => Some(UpdateCheckError::NotFound(what.to_string())),
        other => Some(UpdateCheckError::Http(other)),
    }
}

/// Kegagalan jaringan sesaat yang layak dicoba ulang sekali:
/// reset/timeout/koneksi tertutup. DNS permanen dan TLS tidak.
pub fn is_transient_network_error(detail: &str) -> bool {
    let d = detail.to_ascii_lowercase();
    [
        "connection reset",
        "reset by peer",
        "timed out",
        "timeout",
        "connection closed",
        "closed before",
        "broken pipe",
        "unexpected eof",
        "os error 104",
        "os error 110",
    ]
    .iter()
    .any(|p| d.contains(p))
}

/// Apakah rilis lebih baru dari versi berjalan.
pub fn update_available(running: Version, release: &ReleaseInfo) -> bool {
    release.version > running
}

/// Pilih asset OTA sesuai bentuk paket + asset SHA256 pasangannya.
/// AppImage -> `*.AppImage`; zip/terpasang -> `*-linux-amd64.zip`.
/// Asset `.sha256` wajib ada: tanpa checksum tidak ada install.
pub fn pick_release_asset(
    release: &ReleaseInfo,
    form: PackageForm,
) -> Result<(ReleaseAsset, ReleaseAsset), String> {
    let want = |name: &str| -> bool {
        match form {
            PackageForm::AppImage => name.ends_with(".AppImage"),
            PackageForm::Installed | PackageForm::Zip => name.ends_with("-linux-amd64.zip"),
        }
    };
    let asset = release
        .assets
        .iter()
        .find(|a| want(&a.name))
        .cloned()
        .ok_or_else(|| {
            format!(
                "rilis {} tidak punya asset untuk bentuk {}",
                release.tag,
                form.label_id()
            )
        })?;
    let sha_name = format!("{}.sha256", asset.name);
    let sha = release
        .assets
        .iter()
        .find(|a| a.name == sha_name)
        .cloned()
        .ok_or_else(|| {
            format!(
                "rilis {} tidak punya {sha_name}; update dibatalkan",
                release.tag
            )
        })?;
    Ok((asset, sha))
}

/// Parse isi file `.sha256` (`<hex>  <nama>` atau hex saja) dan
/// pastikan nama file cocok bila disebut. Kembalikan hex huruf
/// kecil 64 karakter.
pub fn parse_sha256_file(text: &str, asset_name: &str) -> Result<String, String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hex = parts.next().unwrap_or("");
        if hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        if let Some(named) = parts.next() {
            let named = named.trim_start_matches('*');
            let base = named.rsplit('/').next().unwrap_or(named);
            if base != asset_name {
                continue;
            }
        }
        return Ok(hex.to_ascii_lowercase());
    }
    Err(format!(
        "file SHA256 tidak memuat checksum untuk {asset_name}"
    ))
}

/// URL unduhan OTA hanya boleh https ke github.com /
/// host asset GitHub (objects/release-assets.githubusercontent.com,
/// tujuan redirect unduhan rilis; diverifikasi live 16 Desember 2026
/// redirect kini ke release-assets.githubusercontent.com).
/// api.github.com sengaja tidak diizinkan: cek update tidak
/// memakai API (kuota per IP bersama, lihat ReleaseInfo).
pub fn download_url_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Tolak userinfo/port menyamar.
    if host.contains('@') || host.contains(':') {
        return false;
    }
    matches!(
        host,
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    )
}

/// SHA-256 murni (FIPS 180-4) untuk verifikasi asset OTA tanpa
/// dependensi baru. Input utuh di memori (asset ±10 MB).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    // chunks_exact: kompatibel toolchain CI yang lebih lama
    // (as_chunks belum tentu ada).
    #[allow(clippy::chunks_exact_to_as_chunks)]
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

// ---------------------------------------------------------------------------
// Single-instance (Bug 3)
// ---------------------------------------------------------------------------

/// Path kunci + socket instance tunggal. Diutamakan
/// $XDG_RUNTIME_DIR (per-user, 0700, hilang saat logout); fallback
/// folder config.
pub fn instance_paths(runtime_dir: Option<&Path>, config_dir: &Path) -> (PathBuf, PathBuf) {
    let base = match runtime_dir {
        Some(d) if d.is_absolute() => d.to_path_buf(),
        _ => config_dir.to_path_buf(),
    };
    (
        base.join("usque-gui.instance.lock"),
        base.join("usque-gui.sock"),
    )
}

/// Keputusan instance dari fakta kunci/socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceDecision {
    /// Kunci bebas: proses ini instance utama, bind socket.
    Primary,
    /// Kunci dipegang + socket menjawab: kirim "show", lalu keluar.
    SecondaryShow,
    /// Kunci dipegang tetapi socket belum menjawab (instance utama
    /// baru start): tunggu sebentar lalu coba lagi, jangan membuat
    /// GUI/tray kedua.
    WaitForPrimary,
}

pub fn instance_decision(lock_acquired: bool, socket_reachable: bool) -> InstanceDecision {
    if lock_acquired {
        InstanceDecision::Primary
    } else if socket_reachable {
        InstanceDecision::SecondaryShow
    } else {
        InstanceDecision::WaitForPrimary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn version_parse_and_order() {
        assert_eq!(v("v0.1.5"), v("0.1.5"));
        assert_eq!(
            v(" 0.2 "),
            Version {
                major: 0,
                minor: 2,
                patch: 0
            }
        );
        assert!(v("0.1.5") > v("0.1.4"));
        assert!(v("0.2.0") > v("0.1.99"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert_eq!(Version::parse("bukan-versi"), None);
        assert_eq!(Version::parse("0.1.2.3"), None);
        assert_eq!(Version::parse(""), None);
        assert_eq!(v("0.1.5").to_string(), "0.1.5");
    }

    #[test]
    fn installed_decision_cases() {
        // Laporan lapangan: AppImage 0.1.4 di atas install 0.1.3
        // tanpa file VERSION (instalasi lama).
        assert_eq!(
            installed_version_decision(v("0.1.4"), None, true, false),
            InstalledVersionDecision::PackageNewer { installed: None }
        );
        // Dengan VERSION tercatat.
        assert_eq!(
            installed_version_decision(v("0.1.5"), Some(v("0.1.4")), true, false),
            InstalledVersionDecision::PackageNewer {
                installed: Some(v("0.1.4"))
            }
        );
        // Sama: diam.
        assert_eq!(
            installed_version_decision(v("0.1.5"), Some(v("0.1.5")), true, false),
            InstalledVersionDecision::UpToDate
        );
        // Terpasang lebih baru: jangan downgrade diam-diam.
        assert_eq!(
            installed_version_decision(v("0.1.4"), Some(v("0.1.5")), true, false),
            InstalledVersionDecision::InstalledNewer {
                installed: v("0.1.5")
            }
        );
        // Belum terpasang: bukan urusan banner ini.
        assert_eq!(
            installed_version_decision(v("0.1.5"), None, false, false),
            InstalledVersionDecision::NotInstalled
        );
        // GUI terpasang menjalankan dirinya, VERSION belum ada.
        assert_eq!(
            installed_version_decision(v("0.1.3"), None, true, true),
            InstalledVersionDecision::UpToDate
        );
    }

    #[test]
    fn redirect_location_parse() {
        let (tag, version) = parse_latest_redirect_location(
            "https://github.com/BlueHat358/usque-gui/releases/tag/v0.1.6",
        )
        .unwrap();
        assert_eq!(tag, "v0.1.6");
        assert_eq!(version, v("0.1.6"));
        // Query/fragment ditoleransi.
        assert!(parse_latest_redirect_location(
            "https://github.com/BlueHat358/usque-gui/releases/tag/v0.1.6?x=1"
        )
        .is_ok());
        // Repo/host/path lain ditolak.
        assert!(parse_latest_redirect_location(
            "https://github.com/OrangLain/usque-gui/releases/tag/v0.1.6"
        )
        .is_err());
        assert!(parse_latest_redirect_location(
            "https://github.com.evil.example/BlueHat358/usque-gui/releases/tag/v0.1.6"
        )
        .is_err());
        assert!(parse_latest_redirect_location("https://github.com/BlueHat358/usque-gui").is_err());
        assert!(parse_latest_redirect_location(
            "https://github.com/BlueHat358/usque-gui/releases/tag/bukan-semver"
        )
        .is_err());
    }

    #[test]
    fn deterministic_assets_and_pick() {
        let rel = release_info_from_tag("v0.1.6", v("0.1.6"), "catatan".to_string());
        assert!(update_available(v("0.1.5"), &rel));
        assert!(!update_available(v("0.1.6"), &rel));
        let (app, sha) = pick_release_asset(&rel, PackageForm::AppImage).unwrap();
        assert_eq!(app.name, "usque-gui-v0.1.6-x86_64.AppImage");
        assert_eq!(
            app.url,
            "https://github.com/BlueHat358/usque-gui/releases/download/v0.1.6/\
             usque-gui-v0.1.6-x86_64.AppImage"
        );
        assert_eq!(sha.name, "usque-gui-v0.1.6-x86_64.AppImage.sha256");
        let (zip, zip_sha) = pick_release_asset(&rel, PackageForm::Installed).unwrap();
        assert_eq!(zip.name, "usque-gui-v0.1.6-linux-amd64.zip");
        assert_eq!(zip_sha.name, "usque-gui-v0.1.6-linux-amd64.zip.sha256");
        let (zip2, _) = pick_release_asset(&rel, PackageForm::Zip).unwrap();
        assert_eq!(zip, zip2);
        for asset in &rel.assets {
            assert!(download_url_allowed(&asset.url), "{}", asset.url);
        }
        // Tanpa asset sha256: tolak.
        let mut no_sha = rel.clone();
        no_sha.assets.retain(|a| !a.name.ends_with(".sha256"));
        assert!(pick_release_asset(&no_sha, PackageForm::AppImage).is_err());
    }

    const RELEASES_ATOM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <entry>
    <id>tag:github.com,2008:Repository/1/v0.1.6</id>
    <link rel="alternate" type="text/html" href="https://github.com/BlueHat358/usque-gui/releases/tag/v0.1.6"/>
    <title>v0.1.6</title>
    <content type="html">&lt;h3&gt;Fixed&lt;/h3&gt;
&lt;ul&gt;&lt;li&gt;Cek update tanpa API GitHub &amp;amp; tanpa kuota.&lt;/li&gt;&lt;/ul&gt;</content>
  </entry>
  <entry>
    <id>tag:github.com,2008:Repository/1/v0.1.5</id>
    <link rel="alternate" type="text/html" href="https://github.com/BlueHat358/usque-gui/releases/tag/v0.1.5"/>
    <title>v0.1.5</title>
    <content type="html">&lt;p&gt;Catatan lama&lt;/p&gt;</content>
  </entry>
</feed>"#;

    #[test]
    fn atom_notes_parse() {
        let notes = parse_atom_release_notes(RELEASES_ATOM, "v0.1.6").unwrap();
        assert!(notes.contains("v0.1.6"), "{notes}");
        assert!(notes.contains("Fixed"), "{notes}");
        assert!(
            notes.contains("Cek update tanpa API GitHub & tanpa kuota."),
            "{notes}"
        );
        assert!(!notes.contains("Catatan lama"), "{notes}");
        assert!(!notes.contains('<'), "tag HTML harus hilang: {notes}");
        // Tag tidak ada di feed / feed rusak: None, bukan error.
        assert_eq!(parse_atom_release_notes(RELEASES_ATOM, "v9.9.9"), None);
        assert_eq!(parse_atom_release_notes("bukan xml", "v0.1.6"), None);
    }

    #[test]
    fn update_error_classification() {
        assert_eq!(classify_update_http_status(200, "rilis"), None);
        assert_eq!(classify_update_http_status(302, "rilis"), None);
        // Kasus lapangan: 403 dari IP bersama WARP.
        let e = classify_update_http_status(403, "rilis").unwrap();
        assert_eq!(e, UpdateCheckError::RateLimited(403));
        assert!(e.message_id().contains("batas"), "{}", e.message_id());
        assert_eq!(
            classify_update_http_status(429, "rilis"),
            Some(UpdateCheckError::RateLimited(429))
        );
        let e = classify_update_http_status(404, "rilis terbaru").unwrap();
        assert!(
            e.message_id().contains("tidak ditemukan"),
            "{}",
            e.message_id()
        );
        assert_eq!(
            classify_update_http_status(500, "rilis"),
            Some(UpdateCheckError::Http(500))
        );
        // Reset sesaat layak retry sekali; DNS/TLS tidak.
        assert!(is_transient_network_error(
            "tls connection init failed: Connection reset by peer (os error 104)"
        ));
        assert!(is_transient_network_error("operation timed out"));
        assert!(!is_transient_network_error("dns error: failed to lookup"));
        assert!(!is_transient_network_error("invalid certificate"));
        let e = UpdateCheckError::Network("connection reset".to_string());
        assert!(e.message_id().contains("jaringan"), "{}", e.message_id());
    }

    #[test]
    fn sha256_file_parse() {
        let hex = "a".repeat(64);
        assert_eq!(
            parse_sha256_file(
                &format!("{hex}  usque-gui-v0.1.5-x86_64.AppImage\n"),
                "usque-gui-v0.1.5-x86_64.AppImage"
            )
            .unwrap(),
            hex
        );
        assert_eq!(parse_sha256_file(&hex, "apa-saja").unwrap(), hex);
        // Nama tidak cocok: bukan checksum asset ini.
        assert!(parse_sha256_file(&format!("{hex}  file-lain.zip"), "usque.zip").is_err());
        assert!(parse_sha256_file("pendek", "x").is_err());
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Lintas batas blok 64 byte.
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn download_url_allowlist() {
        assert!(download_url_allowed(
            "https://github.com/BlueHat358/usque-gui/releases/download/v0.1.5/x.zip"
        ));
        assert!(download_url_allowed(
            "https://objects.githubusercontent.com/github-production-release-asset/x"
        ));
        // Host redirect asset GitHub saat ini (live 16 Des 2026).
        assert!(download_url_allowed(
            "https://release-assets.githubusercontent.com/github-production-release-asset/x"
        ));
        assert!(!download_url_allowed(
            "https://release-assets.githubusercontent.com.evil.example/x"
        ));
        assert!(!download_url_allowed("http://github.com/x"));
        assert!(!download_url_allowed("https://github.com.evil.example/x"));
        assert!(!download_url_allowed("https://user@github.com/x"));
        assert!(!download_url_allowed("https://github.com:8443/x"));
        assert!(!download_url_allowed("https://api.github.com/repos/x"));
    }

    #[test]
    fn instance_decision_cases() {
        assert_eq!(instance_decision(true, false), InstanceDecision::Primary);
        assert_eq!(instance_decision(true, true), InstanceDecision::Primary);
        assert_eq!(
            instance_decision(false, true),
            InstanceDecision::SecondaryShow
        );
        assert_eq!(
            instance_decision(false, false),
            InstanceDecision::WaitForPrimary
        );
        let (lock, sock) = instance_paths(
            Some(Path::new("/run/user/1000")),
            Path::new("/home/u/.config/usque-gui"),
        );
        assert_eq!(
            lock,
            PathBuf::from("/run/user/1000/usque-gui.instance.lock")
        );
        assert_eq!(sock, PathBuf::from("/run/user/1000/usque-gui.sock"));
        let (lock2, _) = instance_paths(None, Path::new("/home/u/.config/usque-gui"));
        assert_eq!(
            lock2,
            PathBuf::from("/home/u/.config/usque-gui/usque-gui.instance.lock")
        );
    }
}
