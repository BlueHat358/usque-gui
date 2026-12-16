//! Update OTA dari dalam GUI (F27): Periksa update -> info versi +
//! catatan rilis -> Install update -> progress unduh -> verifikasi
//! SHA256 -> ganti AppImage/paket -> perbarui komponen terpasang
//! bila ada (password sekali) -> tombol Restart sekarang di GUI.
//! User tidak perlu browser/terminal. Tidak ada update diam-diam:
//! unduh/install hanya sesudah klik user; pemeriksaan otomatis
//! saat start (bila diaktifkan) hanya memeriksa + memberi tahu.
//!
//! Keamanan: URL unduhan + setiap redirect hanya https ke
//! github.com + host asset GitHub
//! (objects/release-assets.githubusercontent.com); asset diverifikasi
//! SHA256 dari asset `.sha256` rilis sebelum apa pun dijalankan
//! atau diganti; kegagalan unduh/verifikasi berhenti dengan file
//! lama utuh.
//!
//! Cek update sengaja TANPA api.github.com (v0.1.6): API tanpa
//! auth dibatasi 60 request/jam per IP dan egress WARP adalah IP
//! bersama, sehingga cek di lapangan kena HTTP 403. Versi
//! terbaru dibaca dari redirect halaman `releases/latest`,
//! catatan dari feed atom, asset dari pola nama deterministik
//! yang keberadaannya diverifikasi lewat HEAD.

use crate::core_proc::WakeTx;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;
use usque_logic::{PackageForm, ReleaseInfo};

/// Batas asset OTA (AppImage/zip ±10 MB; margin besar).
const MAX_ASSET_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ATOM_BYTES: u64 = 1024 * 1024;
/// Jeda sebelum satu-satunya retry kegagalan jaringan sesaat.
const RETRY_DELAY: Duration = Duration::from_secs(2);

pub enum OtaMsg {
    Log(String),
    DebugLog(String),
    /// Progress unduh asset (byte terunduh, total dari HEAD).
    Progress {
        downloaded: u64,
        total: u64,
    },
    /// Hasil periksa: Some(rilis) bila lebih baru, None bila
    /// sudah versi terbaru.
    CheckDone(Result<Option<ReleaseInfo>, String>),
    InstallDone(Result<OtaInstalled, String>),
    /// Fase unduh+verifikasi selesai (TUN boleh tetap jalan);
    /// install menunggu konfirmasi user.
    PreparedDone(Result<OtaPrepared, String>),
}

/// Asset update sudah terunduh + SHA256 terverifikasi di cache,
/// siap install kapan pun user mengonfirmasi.
#[derive(Debug, Clone)]
pub struct OtaPrepared {
    pub release: ReleaseInfo,
    pub plan: OtaPlan,
    pub asset_path: PathBuf,
}

/// Hasil install OTA sukses: GUI menawarkan "Restart sekarang".
#[derive(Debug, Clone)]
pub struct OtaInstalled {
    pub summary: String,
    /// Binary/AppImage versi baru yang dijalankan saat restart.
    pub restart_target: PathBuf,
    pub components_updated: bool,
}

/// Rencana install OTA dari keadaan GUI saat tombol ditekan.
#[derive(Debug, Clone)]
pub struct OtaPlan {
    pub form: PackageForm,
    /// Path file AppImage berjalan (form AppImage).
    pub appimage_path: Option<PathBuf>,
    /// Root paket zip berjalan (form Zip), untuk folder saudara
    /// versi baru pada jalur portabel.
    pub package_root: Option<PathBuf>,
    /// Perbarui komponen terpasang lewat staging+pkexec. False
    /// bila helper tidak terpasang, atau user memilih install
    /// paket saja agar TUN tetap jalan (komponen menyusul lewat
    /// pemberitahuan versi sesudah restart).
    pub update_components: bool,
}

/// Deteksi bentuk paket berjalan + path terkait.
pub fn detect_form() -> (PackageForm, Option<PathBuf>, Option<PathBuf>) {
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        let path = PathBuf::from(&appimage);
        if path.is_absolute() && path.exists() {
            return (PackageForm::AppImage, Some(path), None);
        }
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let exe_canon = std::fs::canonicalize(&exe).unwrap_or(exe.clone());
    let exe_s = exe_canon.to_string_lossy();
    if exe_s.starts_with("/usr/lib/usque-gui/")
        || exe_s.starts_with("/usr/bin/")
        || exe_s.starts_with("/usr/local/bin/")
    {
        return (PackageForm::Installed, None, None);
    }
    // Paket zip: root dari skrip discovery, atau folder di atas
    // dist/ tempat exe berada.
    let exe_dir = exe_canon.parent().map(|p| p.to_path_buf());
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let script = usque_logic::pick_existing(
        usque_logic::script_candidates(exe_dir.as_deref(), &cwd, "install-helper-dev.sh"),
        &|p: &Path| p.exists(),
    );
    let root = script
        .as_deref()
        .and_then(|s| std::fs::canonicalize(s).ok())
        .and_then(|s| usque_logic::package_root_from_script(&s))
        .or_else(|| {
            exe_dir.as_ref().and_then(|d| {
                if d.file_name().is_some_and(|n| n == "dist") {
                    d.parent().map(|p| p.to_path_buf())
                } else {
                    None
                }
            })
        });
    (PackageForm::Zip, None, root)
}

fn http_agent() -> ureq::Agent {
    http_agent_timeout(Duration::from_secs(60))
}

fn http_agent_timeout(timeout: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(timeout)
        .redirects(0)
        .user_agent(&format!("usque-gui/{}", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Klasifikasi error ureq jadi pesan jujur/spesifik (403/429
/// batas IP bersama, 404 tidak ditemukan, jaringan putus).
fn classify_ureq_error(e: ureq::Error, what: &str) -> usque_logic::UpdateCheckError {
    match e {
        ureq::Error::Status(code, _) => usque_logic::classify_update_http_status(code, what)
            .unwrap_or(usque_logic::UpdateCheckError::Http(code)),
        ureq::Error::Transport(t) => usque_logic::UpdateCheckError::Network(t.to_string()),
    }
}

/// Jalankan permintaan; kegagalan jaringan sesaat (connection
/// reset/timeout) dicoba ulang SEKALI sesudah jeda 2 detik.
/// Tidak ada loop retry otomatis lain tanpa klik user.
fn with_one_retry<T>(
    mut attempt: impl FnMut() -> Result<T, usque_logic::UpdateCheckError>,
) -> Result<T, usque_logic::UpdateCheckError> {
    match attempt() {
        Err(usque_logic::UpdateCheckError::Network(detail))
            if usque_logic::is_transient_network_error(&detail) =>
        {
            std::thread::sleep(RETRY_DELAY);
            attempt()
        }
        other => other,
    }
}

/// GET dengan redirect manual tervalidasi host (asset GitHub
/// me-redirect github.com -> host asset GitHub).
/// Kegagalan jaringan sesaat di satu hop dicoba ulang sekali.
fn get_validated(url: &str) -> Result<ureq::Response, String> {
    if !usque_logic::download_url_allowed(url) {
        return Err(format!("URL unduhan tidak diizinkan: {url}"));
    }
    let agent = http_agent();
    let mut current = url.to_string();
    for _ in 0..6 {
        let resp = with_one_retry(|| {
            agent
                .get(&current)
                .call()
                .map_err(|e| classify_ureq_error(e, "file update"))
        })
        .map_err(|e| format!("permintaan update gagal: {}", e.detail_id()))?;
        let status = resp.status();
        if (300..400).contains(&status) {
            let location = resp
                .header("Location")
                .ok_or_else(|| format!("redirect {status} tanpa Location dari {current}"))?
                .to_string();
            if !usque_logic::download_url_allowed(&location) {
                return Err(format!(
                    "redirect ke host tidak diizinkan dibatalkan: {location}"
                ));
            }
            current = location;
            continue;
        }
        if status != 200 {
            let e = usque_logic::classify_update_http_status(status, "file update")
                .unwrap_or(usque_logic::UpdateCheckError::Http(status));
            return Err(format!("permintaan update gagal: {}", e.detail_id()));
        }
        return Ok(resp);
    }
    Err("terlalu banyak redirect unduhan".to_string())
}

/// HEAD tervalidasi host mengikuti redirect manual; mengembalikan
/// Content-Length akhir bila server menyebutnya. Dipakai
/// memverifikasi keberadaan asset sebelum install ditawarkan
/// (404 = asset tidak ada) sekaligus ukuran untuk progress.
fn head_validated(url: &str, what: &str) -> Result<Option<u64>, usque_logic::UpdateCheckError> {
    if !usque_logic::download_url_allowed(url) {
        return Err(usque_logic::UpdateCheckError::Invalid(format!(
            "URL tidak diizinkan: {url}"
        )));
    }
    let agent = http_agent_timeout(Duration::from_secs(15));
    let mut current = url.to_string();
    for _ in 0..6 {
        let resp = with_one_retry(|| {
            agent
                .head(&current)
                .call()
                .map_err(|e| classify_ureq_error(e, what))
        })?;
        let status = resp.status();
        if (300..400).contains(&status) {
            let location = resp.header("Location").ok_or_else(|| {
                usque_logic::UpdateCheckError::Invalid(format!("redirect {status} tanpa Location"))
            })?;
            if !usque_logic::download_url_allowed(location) {
                return Err(usque_logic::UpdateCheckError::Invalid(format!(
                    "redirect ke host tidak diizinkan: {location}"
                )));
            }
            current = location.to_string();
            continue;
        }
        if let Some(e) = usque_logic::classify_update_http_status(status, what) {
            return Err(e);
        }
        return Ok(resp
            .header("Content-Length")
            .and_then(|v| v.trim().parse::<u64>().ok()));
    }
    Err(usque_logic::UpdateCheckError::Invalid(
        "terlalu banyak redirect".to_string(),
    ))
}

fn read_capped(resp: ureq::Response, cap: u64) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let mut reader = resp.into_reader().take(cap + 1);
    reader
        .read_to_end(&mut buf)
        .map_err(|e| format!("baca respons gagal: {e}"))?;
    if buf.len() as u64 > cap {
        return Err(format!("respons melebihi batas {cap} byte; dibatalkan"));
    }
    Ok(buf)
}

/// Periksa rilis terbaru di thread pekerja, tanpa API GitHub:
/// HEAD `releases/latest` (redirect ke tag), catatan dari feed
/// atom, asset deterministik diverifikasi HEAD.
pub fn check_latest(ctx: Option<eframe::egui::Context>) -> Receiver<OtaMsg> {
    let (tx, rx) = channel::<OtaMsg>();
    let tx = WakeTx::new(tx, ctx);
    std::thread::spawn(move || {
        let result = check_latest_inner().map_err(|e| e.message_id());
        tx.send(OtaMsg::CheckDone(result));
    });
    rx
}

fn check_latest_inner() -> Result<Option<ReleaseInfo>, usque_logic::UpdateCheckError> {
    use usque_logic::UpdateCheckError;
    let agent = http_agent_timeout(Duration::from_secs(15));
    let latest_url = usque_logic::latest_release_url();
    let resp = with_one_retry(|| {
        agent
            .head(&latest_url)
            .call()
            .map_err(|e| classify_ureq_error(e, "rilis terbaru"))
    })?;
    let status = resp.status();
    if let Some(e) = usque_logic::classify_update_http_status(status, "rilis terbaru") {
        return Err(e);
    }
    // GitHub menjawab 302 ke .../releases/tag/vX.Y.Z. Tanpa
    // redirect berarti belum ada rilis / respons tak dikenali.
    let location = resp.header("Location").ok_or_else(|| {
        UpdateCheckError::Invalid(format!(
            "halaman rilis terbaru menjawab HTTP {status} tanpa redirect ke tag"
        ))
    })?;
    let (tag, version) =
        usque_logic::parse_latest_redirect_location(location).map_err(UpdateCheckError::Invalid)?;
    let running = usque_logic::Version::parse(env!("CARGO_PKG_VERSION"))
        .ok_or_else(|| UpdateCheckError::Invalid("versi berjalan tidak valid".to_string()))?;
    if version <= running {
        return Ok(None);
    }
    // Catatan rilis dari feed atom; gagal apa pun tidak menggagalkan
    // cek — tampilkan versi + tautan rilis saja.
    let notes = fetch_release_notes(&tag)
        .unwrap_or_else(|| format!("Catatan rilis: {}", usque_logic::release_page_url(&tag)));
    let mut release = usque_logic::release_info_from_tag(&tag, version, notes);
    // Verifikasi keberadaan asset bentuk paket berjalan + SHA256
    // pasangannya sebelum install ditawarkan.
    let (form, _, _) = detect_form();
    let (asset, sha_asset) =
        usque_logic::pick_release_asset(&release, form).map_err(UpdateCheckError::Invalid)?;
    let size = head_validated(&asset.url, &format!("asset {}", asset.name))?;
    head_validated(&sha_asset.url, &format!("asset {}", sha_asset.name))?;
    if let Some(size) = size {
        if let Some(a) = release.assets.iter_mut().find(|a| a.name == asset.name) {
            a.size = size;
        }
    }
    Ok(Some(release))
}

/// Catatan rilis dari feed atom; None pada kegagalan apa pun.
fn fetch_release_notes(tag: &str) -> Option<String> {
    let resp = get_validated(&usque_logic::releases_atom_url()).ok()?;
    let body = read_capped(resp, MAX_ATOM_BYTES).ok()?;
    usque_logic::parse_atom_release_notes(&String::from_utf8_lossy(&body), tag)
}

fn update_dir() -> PathBuf {
    crate::paths::cache_dir().join("update")
}

/// Unduh asset ke file sementara dengan progress; verifikasi
/// ukuran dan SHA256 sebelum rename ke nama akhir. Kegagalan
/// menghapus file sementara dan tidak menyentuh file lama.
fn download_verified(
    tx: &WakeTx<OtaMsg>,
    asset: &usque_logic::ReleaseAsset,
    expected_sha256: &str,
    dest_dir: &Path,
) -> Result<PathBuf, String> {
    if asset.size > MAX_ASSET_BYTES {
        return Err(format!(
            "asset {} terlalu besar ({} byte); dibatalkan",
            asset.name, asset.size
        ));
    }
    std::fs::create_dir_all(dest_dir)
        .map_err(|e| format!("buat folder update {}: {e}", dest_dir.display()))?;
    let part = dest_dir.join(format!("{}.part", asset.name));
    let dest = dest_dir.join(&asset.name);
    let result = (|| -> Result<Vec<u8>, String> {
        let resp = get_validated(&asset.url)?;
        let cap = if asset.size > 0 {
            asset.size
        } else {
            MAX_ASSET_BYTES
        };
        let mut reader = resp.into_reader();
        let mut file =
            std::fs::File::create(&part).map_err(|e| format!("buat {}: {e}", part.display()))?;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 64 * 1024];
        let mut downloaded: u64 = 0;
        let mut last_report: u64 = 0;
        loop {
            let n = reader
                .read(&mut chunk)
                .map_err(|e| format!("unduh {} gagal: {e}", asset.name))?;
            if n == 0 {
                break;
            }
            downloaded += n as u64;
            if downloaded > cap {
                return Err(format!(
                    "unduhan {} melebihi ukuran yang diumumkan ({} byte); dibatalkan",
                    asset.name, cap
                ));
            }
            file.write_all(&chunk[..n])
                .map_err(|e| format!("tulis {}: {e}", part.display()))?;
            buf.extend_from_slice(&chunk[..n]);
            if downloaded - last_report >= 256 * 1024 {
                last_report = downloaded;
                tx.send(OtaMsg::Progress {
                    downloaded,
                    total: asset.size,
                });
            }
        }
        file.sync_all()
            .map_err(|e| format!("sync {}: {e}", part.display()))?;
        tx.send(OtaMsg::Progress {
            downloaded,
            total: asset.size,
        });
        if asset.size > 0 && downloaded != asset.size {
            return Err(format!(
                "ukuran unduhan {} tidak cocok: {downloaded} != {} byte",
                asset.name, asset.size
            ));
        }
        Ok(buf)
    })();
    let bytes = match result {
        Ok(b) => b,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    };
    let actual = usque_logic::sha256_hex(&bytes);
    if actual != expected_sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!(
            "verifikasi SHA256 {} GAGAL (diharapkan {expected_sha256}, dapat {actual}); \
             file lama tidak diubah",
            asset.name
        ));
    }
    tx.send(OtaMsg::Log(format!(
        "update: SHA256 {} terverifikasi",
        asset.name
    )));
    std::fs::rename(&part, &dest)
        .map_err(|e| format!("rename {} -> {}: {e}", part.display(), dest.display()))?;
    Ok(dest)
}

/// Jalankan install staging lewat pkexec (password sekali).
/// Mengembalikan baris stdout untuk log Debug.
fn run_pkexec_install(staging: &Path) -> Result<Vec<String>, String> {
    let script = staging.join("scripts/install-helper-dev.sh");
    let dist = staging.join("dist");
    let out = std::process::Command::new("pkexec")
        .arg("bash")
        .arg(&script)
        .arg("--yes")
        .arg(&dist)
        .output()
        .map_err(|e| format!("pkexec tidak bisa dijalankan: {e}"))?;
    let lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.to_string())
        .collect();
    if out.status.success() {
        Ok(lines)
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(format!(
            "install komponen gagal ({}): {}",
            out.status,
            err.trim()
        ))
    }
}

fn stage_and_install_components(
    tx: &WakeTx<OtaMsg>,
    script: &Path,
    artifact_dir: &Path,
    gui_exe: &Path,
    version: &str,
) -> Result<(), String> {
    tx.send(OtaMsg::Log(
        "update: memperbarui komponen terpasang (setujui prompt password admin bila muncul)".into(),
    ));
    let staging =
        crate::install_staging::stage_install_payload_from(script, artifact_dir, gui_exe, version)
            .map_err(|e| format!("staging komponen update gagal: {e}"))?;
    tx.send(OtaMsg::DebugLog(format!(
        "payload update di-stage ke {}",
        staging.display()
    )));
    let result = run_pkexec_install(&staging);
    crate::install_staging::cleanup_staging(&staging);
    let lines = result?;
    for line in lines {
        tx.send(OtaMsg::DebugLog(format!("install: {line}")));
    }
    tx.send(OtaMsg::Log("update: komponen terpasang diperbarui".into()));
    Ok(())
}

/// Ekstrak zip dengan python3 (sudah diasumsikan skrip uninstall)
/// + penjaga path traversal.
fn extract_zip(zip_path: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest)
        .map_err(|e| format!("buat folder ekstrak {}: {e}", dest.display()))?;
    const PY: &str = r#"
import os, sys, zipfile
src, dest = sys.argv[1], os.path.realpath(sys.argv[2])
with zipfile.ZipFile(src) as z:
    for info in z.infolist():
        target = os.path.realpath(os.path.join(dest, info.filename))
        if target != dest and not target.startswith(dest + os.sep):
            sys.exit(f"anggota zip di luar folder tujuan: {info.filename}")
    z.extractall(dest)
"#;
    let out = std::process::Command::new("python3")
        .arg("-c")
        .arg(PY)
        .arg(zip_path)
        .arg(dest)
        .output()
        .map_err(|e| format!("python3 tidak bisa dijalankan untuk ekstrak zip: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "ekstrak zip gagal: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Ekstrak AppImage terverifikasi (--appimage-extract) untuk
/// mengambil payload komponennya.
fn extract_appimage(appimage: &Path, dest: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest)
        .map_err(|e| format!("buat folder ekstrak {}: {e}", dest.display()))?;
    let mut perms = std::fs::metadata(appimage)
        .map_err(|e| format!("baca {}: {e}", appimage.display()))?
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(appimage, perms)
        .map_err(|e| format!("atur mode {}: {e}", appimage.display()))?;
    let out = std::process::Command::new(appimage)
        .arg("--appimage-extract")
        .current_dir(dest)
        .output()
        .map_err(|e| format!("ekstrak AppImage gagal dijalankan: {e}"))?;
    let root = dest.join("squashfs-root");
    if out.status.success() && root.join("usr/bin/usque-gui").exists() {
        Ok(root)
    } else {
        Err(format!(
            "ekstrak AppImage gagal ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Ganti file AppImage berjalan secara atomik: tulis `.new` di
/// folder yang sama, pertahankan mode executable, rename.
fn replace_appimage_atomically(new_file: &Path, target: &Path) -> Result<(), String> {
    let dir = target
        .parent()
        .ok_or_else(|| format!("folder AppImage tidak valid: {}", target.display()))?;
    let mode = std::fs::metadata(target)
        .map(|m| m.permissions().mode() & 0o777)
        .unwrap_or(0o755);
    let tmp = dir.join(format!(
        ".{}.new-{}",
        target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "usque-gui.AppImage".to_string()),
        std::process::id()
    ));
    let result = (|| -> Result<(), String> {
        std::fs::copy(new_file, &tmp)
            .map_err(|e| format!("salin AppImage baru ke {}: {e}", tmp.display()))?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode | 0o111))
            .map_err(|e| format!("atur mode {}: {e}", tmp.display()))?;
        if let Ok(f) = std::fs::File::open(&tmp) {
            let _ = f.sync_all();
        }
        std::fs::rename(&tmp, target).map_err(|e| {
            format!(
                "ganti AppImage {} -> {} gagal: {e} (file lama utuh)",
                tmp.display(),
                target.display()
            )
        })?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("buat {}: {e}", dest.display()))?;
    for entry in std::fs::read_dir(src).map_err(|e| format!("baca {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| format!("baca entri {}: {e}", src.display()))?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        let ty = entry
            .file_type()
            .map_err(|e| format!("tipe {}: {e}", from.display()))?;
        if ty.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if ty.is_file() {
            std::fs::copy(&from, &to)
                .map_err(|e| format!("salin {} -> {}: {e}", from.display(), to.display()))?;
        }
    }
    Ok(())
}

fn chmod_755(path: &Path) {
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755));
}

/// Fase 1 OTA: unduh asset + verifikasi SHA256. Aman selagi TUN
/// aktif (proses berjalan memegang inode lama); tidak mengganti
/// file apa pun dan tidak menyentuh komponen terpasang.
pub fn prepare_update(
    release: ReleaseInfo,
    plan: OtaPlan,
    ctx: Option<eframe::egui::Context>,
) -> Receiver<OtaMsg> {
    let (tx, rx) = channel::<OtaMsg>();
    let tx = WakeTx::new(tx, ctx);
    std::thread::spawn(move || {
        let result = prepare_update_inner(&tx, &release, &plan).map(|asset_path| OtaPrepared {
            release,
            plan,
            asset_path,
        });
        tx.send(OtaMsg::PreparedDone(result));
    });
    rx
}

fn prepare_update_inner(
    tx: &WakeTx<OtaMsg>,
    release: &ReleaseInfo,
    plan: &OtaPlan,
) -> Result<PathBuf, String> {
    let (asset, sha_asset) = usque_logic::pick_release_asset(release, plan.form)?;
    tx.send(OtaMsg::Log(if asset.size > 0 {
        format!(
            "update: mengunduh {} ({}) dari rilis {}",
            asset.name,
            usque_logic::format_bytes(asset.size),
            release.tag
        )
    } else {
        format!(
            "update: mengunduh {} dari rilis {}",
            asset.name, release.tag
        )
    }));
    // Checksum dulu: tanpa SHA256 yang terbaca tidak ada unduhan
    // besar yang sia-sia, dan tidak ada yang dijalankan.
    let sha_resp = get_validated(&sha_asset.url)?;
    let sha_body = read_capped(sha_resp, 64 * 1024)?;
    let expected =
        usque_logic::parse_sha256_file(&String::from_utf8_lossy(&sha_body), &asset.name)?;
    download_verified(tx, &asset, &expected, &update_dir())
}

/// Fase 2 OTA: install asset yang sudah terverifikasi (ekstrak,
/// komponen terpasang bila direncanakan, ganti paket). Pemanggil
/// memastikan TUN tidak aktif bila komponen diperbarui.
pub fn install_prepared(
    prepared: OtaPrepared,
    update_components: bool,
    ctx: Option<eframe::egui::Context>,
) -> Receiver<OtaMsg> {
    let (tx, rx) = channel::<OtaMsg>();
    let tx = WakeTx::new(tx, ctx);
    std::thread::spawn(move || {
        let mut plan = prepared.plan.clone();
        plan.update_components = update_components;
        let result = install_prepared_inner(&tx, &prepared.release, &plan, &prepared.asset_path);
        tx.send(OtaMsg::InstallDone(result));
    });
    rx
}

fn install_prepared_inner(
    tx: &WakeTx<OtaMsg>,
    release: &ReleaseInfo,
    plan: &OtaPlan,
    downloaded: &Path,
) -> Result<OtaInstalled, String> {
    let version = release.version.to_string();
    let dir = update_dir();
    let extract_dir = dir.join(format!("extract-{version}"));
    let _ = std::fs::remove_dir_all(&extract_dir);

    match plan.form {
        PackageForm::AppImage => {
            let target = plan
                .appimage_path
                .clone()
                .ok_or("path file AppImage berjalan tidak diketahui")?;
            let mut components_updated = false;
            if plan.update_components {
                // Komponen dulu, ganti AppImage sesudahnya: bila
                // password dibatalkan/install gagal, AppImage lama
                // masih utuh dan tidak ada keadaan setengah.
                let root = extract_appimage(downloaded, &extract_dir)?;
                stage_and_install_components(
                    tx,
                    &root.join("usr/share/usque-gui/scripts/install-helper-dev.sh"),
                    &root.join("usr/lib/usque-gui"),
                    &root.join("usr/bin/usque-gui"),
                    &version,
                )?;
                components_updated = true;
            }
            tx.send(OtaMsg::Log(format!(
                "update: mengganti file AppImage {}",
                target.display()
            )));
            replace_appimage_atomically(downloaded, &target)?;
            let _ = std::fs::remove_dir_all(&extract_dir);
            Ok(OtaInstalled {
                summary: if components_updated {
                    format!(
                        "Update v{version} terpasang: AppImage diganti dan komponen \
                         terpasang diperbarui. Restart GUI untuk memakai versi baru."
                    )
                } else {
                    format!(
                        "Update v{version} terpasang: AppImage diganti. Komponen \
                         terpasang belum diperbarui (TUN dibiarkan jalan); sesudah \
                         restart GUI akan menawarkan perbarui komponen. Restart GUI \
                         untuk memakai versi baru."
                    )
                },
                restart_target: target,
                components_updated,
            })
        }
        PackageForm::Installed | PackageForm::Zip => {
            extract_zip(downloaded, &extract_dir)?;
            // Root paket di dalam zip: folder yang memuat
            // scripts/install-helper-dev.sh + dist/.
            let pkg_root = find_package_root(&extract_dir).ok_or_else(|| {
                "isi zip update tidak memuat paket usque-gui yang dikenali; dibatalkan".to_string()
            })?;
            // Pilihan user dihormati persis: komponen hanya bila
            // direncanakan (tidak pernah di tengah TUN aktif,
            // termasuk form terpasang).
            if plan.update_components {
                stage_and_install_components(
                    tx,
                    &pkg_root.join("scripts/install-helper-dev.sh"),
                    &pkg_root.join("dist"),
                    &pkg_root.join("dist/usque-gui"),
                    &version,
                )?;
                let _ = std::fs::remove_dir_all(&extract_dir);
                let restart_target = if Path::new("/usr/local/bin/usque-gui").exists() {
                    PathBuf::from("/usr/local/bin/usque-gui")
                } else {
                    std::env::current_exe()
                        .map_err(|e| format!("path exe GUI tidak diketahui: {e}"))?
                };
                Ok(OtaInstalled {
                    summary: format!(
                        "Update v{version} terpasang: komponen sistem diperbarui. \
                         Restart GUI untuk memakai versi baru."
                    ),
                    restart_target,
                    components_updated: true,
                })
            } else {
                // Tanpa update komponen (zip portabel, atau GUI
                // saja selagi TUN jalan): paket baru ditaruh di
                // folder saudara/cache, paket lama tidak ditimpa
                // selagi berjalan; banner komponen tertinggal
                // menawarkan sisanya sesudah restart.
                let parent = plan
                    .package_root
                    .as_deref()
                    .and_then(|r| r.parent().map(|p| p.to_path_buf()))
                    .unwrap_or_else(|| dir.clone());
                let sibling = parent.join(format!("usque-gui-v{version}-linux-amd64"));
                if sibling.exists() {
                    std::fs::remove_dir_all(&sibling).map_err(|e| {
                        format!("hapus folder paket baru lama {}: {e}", sibling.display())
                    })?;
                }
                copy_dir_recursive(&pkg_root, &sibling)?;
                for rel in [
                    "dist/usque-gui",
                    "dist/usque-helper",
                    "dist/usque-core",
                    "scripts/install-helper-dev.sh",
                    "scripts/uninstall-helper-dev.sh",
                ] {
                    chmod_755(&sibling.join(rel));
                }
                let _ = std::fs::remove_dir_all(&extract_dir);
                Ok(OtaInstalled {
                    summary: format!(
                        "Update v{version} siap di {}. Restart akan membuka GUI \
                         versi baru dari folder itu; folder paket lama tidak diubah.",
                        sibling.display()
                    ),
                    restart_target: sibling.join("dist/usque-gui"),
                    components_updated: false,
                })
            }
        }
    }
}

fn find_package_root(dir: &Path) -> Option<PathBuf> {
    let is_pkg = |p: &Path| {
        p.join("scripts/install-helper-dev.sh").exists() && p.join("dist/usque-gui").exists()
    };
    if is_pkg(dir) {
        return Some(dir.to_path_buf());
    }
    for entry in std::fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        if path.is_dir() && is_pkg(&path) {
            return Some(path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_appimage_atomic_preserves_executable() {
        let base = std::env::temp_dir().join(format!("usque-ota-replace-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let target = base.join("usque-gui.AppImage");
        std::fs::write(&target, b"lama").unwrap();
        chmod_755(&target);
        let new = base.join("unduhan.AppImage");
        std::fs::write(&new, b"baru-lebih-panjang").unwrap();
        replace_appimage_atomically(&new, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"baru-lebih-panjang");
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode & 0o111, 0o111, "mode executable dipertahankan");
        // Tidak ada sisa .new.
        let leftovers: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".new-"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn find_package_root_one_level() {
        let base = std::env::temp_dir().join(format!("usque-ota-pkg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let pkg = base.join("usque-gui-v0.1.5-linux-amd64");
        std::fs::create_dir_all(pkg.join("scripts")).unwrap();
        std::fs::create_dir_all(pkg.join("dist")).unwrap();
        std::fs::write(pkg.join("scripts/install-helper-dev.sh"), b"x").unwrap();
        std::fs::write(pkg.join("dist/usque-gui"), b"x").unwrap();
        assert_eq!(find_package_root(&base), Some(pkg));
        let _ = std::fs::remove_dir_all(&base);
    }
}
