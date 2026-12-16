//! Staging payload install/uninstall ke direktori reguler di luar
//! mount AppImage. Mount FUSE AppImage privat untuk user pemasang,
//! sehingga proses root pkexec tidak bisa membaca skrip/binary di
//! /tmp/.mount* (exit 126 Permission denied). GUI menyalin payload
//! ke cache user (mode terbaca root) sebelum pkexec, untuk semua
//! layout paket agar jalurnya seragam.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn staging_base() -> PathBuf {
    let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    usque_logic::staging_root(cache.as_deref(), &home)
}

fn set_mode(path: &Path, mode: u32) -> Result<(), String> {
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("atur mode {}: {e}", path.display()))
}

fn create_dir_0755(dir: &Path) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("buat direktori {}: {e}", dir.display()))?;
    set_mode(dir, 0o755)
}

/// Salin satu file atomik (tmp di folder tujuan + rename), mode
/// eksplisit, verifikasi ukuran hasil sama dengan sumber.
fn stage_one(root: &Path, file: &usque_logic::StagingFile) -> Result<(), String> {
    let dst = root.join(&file.dst_rel);
    let parent = dst
        .parent()
        .ok_or_else(|| format!("tujuan staging tidak valid: {}", dst.display()))?;
    create_dir_0755(parent)?;
    let src_size = fs::metadata(&file.src)
        .map_err(|e| format!("baca sumber {}: {e}", file.src.display()))?
        .len();
    let tmp = parent.join(format!(
        ".tmp-{}",
        dst.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string())
    ));
    let copied = fs::copy(&file.src, &tmp)
        .map_err(|e| format!("salin {} -> {}: {e}", file.src.display(), tmp.display()))?;
    if copied != src_size {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "ukuran staging tidak cocok untuk {}: sumber {src_size} byte, tersalin {copied} byte",
            file.src.display()
        ));
    }
    set_mode(&tmp, if file.executable { 0o755 } else { 0o644 })?;
    fs::rename(&tmp, &dst)
        .map_err(|e| format!("rename staging {} -> {}: {e}", tmp.display(), dst.display()))?;
    let dst_size = fs::metadata(&dst)
        .map_err(|e| format!("verifikasi staging {}: {e}", dst.display()))?
        .len();
    if dst_size != src_size {
        return Err(format!(
            "verifikasi staging {} gagal: {dst_size} != {src_size} byte",
            dst.display()
        ));
    }
    Ok(())
}

fn stage_plan(plan: &[usque_logic::StagingFile]) -> Result<PathBuf, String> {
    let root = staging_base();
    cleanup_staging(&root);
    create_dir_0755(&root)?;
    for file in plan {
        stage_one(&root, file)?;
    }
    Ok(root)
}

/// Hapus staging (sesudah pkexec selesai, sukses maupun gagal).
pub fn cleanup_staging(root: &Path) {
    let _ = fs::remove_dir_all(root);
}

/// Root paket terkanonikalisasi dari skrip hasil discovery.
fn canonical_package_root(script: &Path) -> Result<PathBuf, String> {
    let canon = fs::canonicalize(script)
        .map_err(|e| format!("kanonikalisasi skrip {}: {e}", script.display()))?;
    usque_logic::package_root_from_script(&canon)
        .ok_or_else(|| format!("root paket tidak bisa diturunkan dari {}", canon.display()))
}

/// Tulis file tertanam (bytes) ke staging atomik + mode eksplisit.
fn stage_bytes(root: &Path, dst_rel: &str, content: &[u8], executable: bool) -> Result<(), String> {
    let dst = root.join(dst_rel);
    let parent = dst
        .parent()
        .ok_or_else(|| format!("tujuan staging tidak valid: {}", dst.display()))?;
    create_dir_0755(parent)?;
    let tmp = parent.join(format!(
        ".tmp-{}",
        dst.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string())
    ));
    fs::write(&tmp, content).map_err(|e| format!("tulis staging {}: {e}", tmp.display()))?;
    set_mode(&tmp, if executable { 0o755 } else { 0o644 })?;
    fs::rename(&tmp, &dst)
        .map_err(|e| format!("rename staging {} -> {}: {e}", tmp.display(), dst.display()))?;
    Ok(())
}

/// File VERSION di root staging: skrip install membacanya dan
/// mencatatnya ke /usr/lib/usque-gui/VERSION (Bug 1: versi
/// komponen terpasang harus tercatat).
fn stage_version_file(root: &Path, version: &str) -> Result<(), String> {
    stage_bytes(root, "VERSION", format!("{version}\n").as_bytes(), false)
}

fn stage_plan_versioned(
    plan: &[usque_logic::StagingFile],
    version: &str,
) -> Result<PathBuf, String> {
    let root = stage_plan(plan)?;
    if let Err(e) = stage_version_file(&root, version) {
        cleanup_staging(&root);
        return Err(e);
    }
    Ok(root)
}

/// Stage payload install lengkap dari paket di disk; kembalikan
/// root staging. Skrip siap jalan:
/// <root>/scripts/install-helper-dev.sh dengan artifact
/// <root>/dist. `gui_exe` eksplisit agar OTA bisa memasang GUI
/// dari paket baru, bukan GUI yang sedang berjalan.
pub fn stage_install_payload_from(
    script: &Path,
    artifact_dir: &Path,
    gui_exe: &Path,
    version: &str,
) -> Result<PathBuf, String> {
    let root_pkg = canonical_package_root(script)?;
    let artifact = fs::canonicalize(artifact_dir).map_err(|e| {
        format!(
            "payload install tidak lengkap, folder artifact tidak ditemukan: {} ({e})",
            artifact_dir.display()
        )
    })?;
    let exists = |p: &Path| p.exists();
    let plan = usque_logic::staging_plan_install(&root_pkg, &artifact, gui_exe, &exists)?;
    stage_plan_versioned(&plan, version)
}

/// Stage payload install dari paket di disk dengan GUI berjalan
/// sebagai binary GUI yang dipasang (dipertahankan untuk tes;
/// jalur produksi memakai stage_install_payload_auto dua lapis).
#[cfg(test)]
pub fn stage_install_payload(script: &Path, artifact_dir: &Path) -> Result<PathBuf, String> {
    let gui_exe =
        std::env::current_exe().map_err(|e| format!("path exe GUI tidak diketahui: {e}"))?;
    stage_install_payload_from(script, artifact_dir, &gui_exe, env!("CARGO_PKG_VERSION"))
}

/// Stage payload install dari sematan binary (Bug 2 lapis kedua):
/// skrip + packaging tertanam, binary helper/core dari
/// `artifact_dir`, GUI dari `gui_exe`. Dipakai bila discovery
/// skrip di disk gagal (GUI terpasang/binary lepas) — artifact
/// tetap wajib ada karena helper/core tidak disematkan.
pub fn stage_install_payload_embedded(
    artifact_dir: &Path,
    gui_exe: &Path,
    version: &str,
) -> Result<PathBuf, String> {
    let artifact = fs::canonicalize(artifact_dir).map_err(|e| {
        format!(
            "payload install tidak lengkap, folder artifact tidak ditemukan: {} ({e})",
            artifact_dir.display()
        )
    })?;
    let helper = artifact.join("usque-helper");
    let core = ["usque-core", "usque-core-dev", "usque"]
        .iter()
        .map(|n| artifact.join(n))
        .find(|p| p.exists());
    let mut missing: Vec<String> = Vec::new();
    if !helper.exists() {
        missing.push(helper.display().to_string());
    }
    if core.is_none() {
        missing.push(format!("{}/usque-core", artifact.display()));
    }
    if !gui_exe.exists() {
        missing.push(gui_exe.display().to_string());
    }
    if !missing.is_empty() {
        return Err(format!(
            "payload install tidak lengkap, file hilang: {}",
            missing.join(", ")
        ));
    }
    let core = core.expect("core ada sesudah cek missing");
    let root = staging_base();
    cleanup_staging(&root);
    let result = (|| -> Result<(), String> {
        create_dir_0755(&root)?;
        for f in crate::embedded_payload::EMBEDDED_INSTALL_FILES {
            stage_bytes(&root, f.dst_rel, f.content, f.executable)?;
        }
        for (src, dst_rel) in [
            (gui_exe.to_path_buf(), "dist/usque-gui"),
            (helper, "dist/usque-helper"),
            (core, "dist/usque-core"),
        ] {
            stage_one(
                &root,
                &usque_logic::StagingFile {
                    src,
                    dst_rel: PathBuf::from(dst_rel),
                    executable: true,
                },
            )?;
        }
        stage_version_file(&root, version)
    })();
    match result {
        Ok(()) => Ok(root),
        Err(e) => {
            cleanup_staging(&root);
            Err(e)
        }
    }
}

/// Stage payload install dua lapis: paket di disk lebih dulu,
/// sematan binary bila skrip tidak ditemukan. Kembalikan root
/// staging + label sumber untuk log.
pub fn stage_install_payload_auto(
    script: Option<&Path>,
    artifact_dir: Option<&Path>,
    gui_exe: &Path,
    version: &str,
) -> Result<(PathBuf, &'static str), String> {
    let artifact = artifact_dir.ok_or_else(|| {
        "binary helper/core tidak ditemukan di dekat GUI ini; install TUN butuh paket          AppImage/zip resmi (helper dan core tidak disematkan di GUI)"
            .to_string()
    })?;
    if let Some(script) = script {
        match stage_install_payload_from(script, artifact, gui_exe, version) {
            Ok(root) => return Ok((root, "paket di disk")),
            Err(e) => {
                // Paket di disk tidak lengkap (mis. share lama tanpa
                // packaging): sematan adalah lapis kedua, bukan
                // jalan buntu.
                let root = stage_install_payload_embedded(artifact, gui_exe, version)
                    .map_err(|e2| format!("{e}; sematan juga gagal: {e2}"))?;
                return Ok((root, "sematan binary (paket di disk tidak lengkap)"));
            }
        }
    }
    let root = stage_install_payload_embedded(artifact, gui_exe, version)?;
    Ok((root, "sematan binary"))
}

/// Stage payload uninstall (skrip uninstall saja) dari disk.
pub fn stage_uninstall_payload(script: &Path) -> Result<PathBuf, String> {
    let root_pkg = canonical_package_root(script)?;
    let exists = |p: &Path| p.exists();
    let plan = usque_logic::staging_plan_uninstall(&root_pkg, &exists)?;
    stage_plan(&plan)
}

/// Stage payload uninstall dua lapis: skrip di disk lebih dulu,
/// sematan binary selalu tersedia sebagai lapis kedua, sehingga
/// uninstall dari layout apa pun tidak lagi berhenti di pesan
/// "jalankan manual" (Bug 2).
pub fn stage_uninstall_payload_auto(
    script: Option<&Path>,
) -> Result<(PathBuf, &'static str), String> {
    if let Some(script) = script {
        if let Ok(root) = stage_uninstall_payload(script) {
            return Ok((root, "paket di disk"));
        }
    }
    let root = staging_base();
    cleanup_staging(&root);
    let result = (|| -> Result<(), String> {
        create_dir_0755(&root)?;
        stage_bytes(
            &root,
            "scripts/uninstall-helper-dev.sh",
            crate::embedded_payload::EMBEDDED_UNINSTALL_SCRIPT.as_bytes(),
            true,
        )
    })();
    match result {
        Ok(()) => Ok((root, "sematan binary")),
        Err(e) => {
            cleanup_staging(&root);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_file(path: &Path, content: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// Simulasi layout AppImage: mount palsu berisi usr/share/usque-gui
    /// (scripts+packaging) dan usr/lib/usque-gui (artifact), lalu
    /// staging ke cache palsu; buktikan file terbaca user lain
    /// (mode dir 0755, skrip/binary 0755, packaging 0644) dan
    /// ukuran cocok.
    #[test]
    fn staging_appimage_simulation_modes_and_sizes() {
        let base = std::env::temp_dir().join(format!("usque-staging-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let mount = base.join("mount/usr/share/usque-gui");
        let artifact = base.join("mount/usr/lib/usque-gui");
        let gui = base.join("mount/usr/bin/usque-gui");
        write_file(
            &mount.join("scripts/install-helper-dev.sh"),
            b"#!/bin/bash\necho install\n",
        );
        write_file(
            &mount.join("scripts/uninstall-helper-dev.sh"),
            b"#!/bin/bash\necho uninstall\n",
        );
        for rel in [
            "packaging/systemd/usque-helper.service",
            "packaging/polkit/id.bluehat.usque-gui.helper.policy",
            "packaging/polkit/49-usque-gui.rules.in",
            "packaging/desktop/usque-gui-zt.desktop.in",
            "packaging/desktop/usque-gui.desktop",
            "packaging/icons/usque-gui.svg",
            "packaging/icons/usque-gui-256.png",
        ] {
            write_file(&mount.join(rel), b"isi packaging");
        }
        write_file(&artifact.join("usque-helper"), b"helper-binary");
        write_file(&artifact.join("usque-core"), b"core-binary");
        write_file(&gui, b"gui-binary");

        let exists = |p: &Path| p.exists();
        let plan = usque_logic::staging_plan_install(&mount, &artifact, &gui, &exists)
            .expect("plan AppImage lengkap");
        let root = base.join("cache/usque-gui/install-staging");
        // stage_plan memakai staging_base() dari env; uji stage_one
        // langsung terhadap root simulasi agar tidak menyentuh cache
        // user sungguhan.
        create_dir_0755(&root).unwrap();
        for f in &plan {
            stage_one(&root, f).expect("stage_one sukses");
        }
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root), 0o755);
        assert_eq!(mode(&root.join("scripts/install-helper-dev.sh")), 0o755);
        assert_eq!(mode(&root.join("dist/usque-gui")), 0o755);
        assert_eq!(mode(&root.join("dist/usque-core")), 0o755);
        assert_eq!(
            mode(&root.join("packaging/systemd/usque-helper.service")),
            0o644
        );
        assert_eq!(
            fs::read(root.join("scripts/install-helper-dev.sh")).unwrap(),
            b"#!/bin/bash\necho install\n"
        );
        assert_eq!(
            fs::metadata(root.join("dist/usque-helper")).unwrap().len(),
            13
        );
        // Layout staging meniru repo: REPO_ROOT skrip (scripts/..)
        // menemukan packaging.
        assert!(root.join("packaging/polkit/49-usque-gui.rules.in").exists());
        cleanup_staging(&root);
        assert!(!root.exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn staging_embedded_uninstall_and_install() {
        // Bug 2: tanpa skrip di disk, sematan tetap menghasilkan
        // staging uninstall + install yang lengkap.
        let base =
            std::env::temp_dir().join(format!("usque-staging-embedded-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let artifact = base.join("lib");
        write_file(&artifact.join("usque-helper"), b"helper-binary");
        write_file(&artifact.join("usque-core"), b"core-binary");
        let gui = base.join("usque-gui");
        write_file(&gui, b"gui-binary");

        // Uji stage_bytes langsung ke root simulasi (stage_*_auto
        // memakai cache user sungguhan).
        let root = base.join("staging");
        create_dir_0755(&root).unwrap();
        for f in crate::embedded_payload::EMBEDDED_INSTALL_FILES {
            stage_bytes(&root, f.dst_rel, f.content, f.executable).unwrap();
        }
        stage_version_file(&root, "0.1.5").unwrap();
        assert_eq!(fs::read_to_string(root.join("VERSION")).unwrap(), "0.1.5\n");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&root.join("scripts/uninstall-helper-dev.sh")), 0o755);
        assert_eq!(
            mode(&root.join("packaging/polkit/49-usque-gui.rules.in")),
            0o644
        );
        assert!(
            fs::read_to_string(root.join("scripts/install-helper-dev.sh"))
                .unwrap()
                .contains("usque-helper")
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn staging_missing_source_errors_before_copy() {
        let base =
            std::env::temp_dir().join(format!("usque-staging-missing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("scripts")).unwrap();
        let script = base.join("scripts/install-helper-dev.sh");
        fs::write(&script, b"#!/bin/bash\n").unwrap();
        let err = stage_install_payload(&script, &base.join("dist"))
            .expect_err("artifact hilang harus Err sebelum pkexec");
        assert!(err.contains("tidak lengkap"), "{err}");
        let _ = fs::remove_dir_all(&base);
    }
}
