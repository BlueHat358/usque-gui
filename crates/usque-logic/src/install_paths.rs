//! Discovery path install/uninstall murni untuk tiga layout paket:
//! zip (dist + scripts di root paket), AppImage
//! (usr/bin + usr/lib/usque-gui + usr/share/usque-gui), dan instalasi
//! sistem (/usr/bin + /usr/lib/usque-gui + /usr/share/usque-gui).
//! Tanpa akses filesystem: pemanggil menyuplai predikat keberadaan.

use std::path::{Path, PathBuf};

/// Kandidat lokasi skrip install/uninstall relatif folder exe,
/// terurut dari yang paling spesifik. `../share/usque-gui/scripts`
/// melayani AppImage (usr/bin -> usr/share/usque-gui/scripts) dan
/// instalasi sistem (/usr/bin -> /usr/share/usque-gui/scripts);
/// `../scripts` melayani zip (dist -> scripts di root paket).
pub fn script_candidates(exe_dir: Option<&Path>, cwd: &Path, script_name: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = exe_dir {
        out.push(dir.join("../share/usque-gui/scripts").join(script_name));
        // GUI terpasang di /usr/lib/usque-gui: share ada di
        // /usr/share/usque-gui (dua tingkat ke atas). Tanpa ini
        // uninstall dari GUI terpasang tidak menemukan skrip
        // (laporan lapangan 16 Desember 2026).
        out.push(dir.join("../../share/usque-gui/scripts").join(script_name));
        out.push(dir.join("../scripts").join(script_name));
        out.push(dir.join("scripts").join(script_name));
    }
    // Salinan skrip yang dipasang install ke share sistem.
    out.push(PathBuf::from("/usr/share/usque-gui/scripts").join(script_name));
    out.push(PathBuf::from("/usr/local/share/usque-gui/scripts").join(script_name));
    out.push(cwd.join("scripts").join(script_name));
    out
}

/// Kandidat folder artifact (berisi usque-helper + core) relatif
/// folder exe: folder exe sendiri (zip dist), `../lib/usque-gui`
/// (AppImage usr/bin -> usr/lib/usque-gui; sistem /usr/bin ->
/// /usr/lib/usque-gui), `../dist` (exe di root paket zip), lalu
/// `./dist` dari cwd.
pub fn artifact_candidates(exe_dir: Option<&Path>, cwd: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(dir) = exe_dir {
        out.push(dir.to_path_buf());
        out.push(dir.join("../lib/usque-gui"));
        out.push(dir.join("../dist"));
    }
    out.push(PathBuf::from("/usr/lib/usque-gui"));
    out.push(cwd.join("dist"));
    out
}

/// Apakah folder memuat helper + salah satu nama core yang diterima
/// skrip install.
pub fn has_helper_binaries(dir: &Path, exists: &impl Fn(&Path) -> bool) -> bool {
    exists(&dir.join("usque-helper"))
        && (exists(&dir.join("usque-core"))
            || exists(&dir.join("usque-core-dev"))
            || exists(&dir.join("usque")))
}

/// Pilih kandidat pertama yang ada menurut predikat pemanggil.
pub fn pick_existing(candidates: Vec<PathBuf>, exists: &impl Fn(&Path) -> bool) -> Option<PathBuf> {
    candidates.into_iter().find(|p| exists(p))
}

/// Pilih folder artifact pertama yang memuat helper + core.
pub fn pick_artifact_dir(
    candidates: Vec<PathBuf>,
    exists: &impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    candidates
        .into_iter()
        .find(|p| has_helper_binaries(p, exists))
}

/// Apakah path berada di bawah mount FUSE AppImage
/// (/tmp/.mount*): mount itu privat untuk user pemasang sehingga
/// proses root (helper) tidak bisa membacanya, dan path-nya
/// berubah tiap run. Path seperti itu tidak boleh dikirim ke
/// helper sebagai core_path.
pub fn is_appimage_mount_path(path: &Path) -> bool {
    let mut comps = path.components();
    let first = comps.next();
    let second = comps.next();
    matches!(
        (first, second),
        (
            Some(std::path::Component::RootDir),
            Some(std::path::Component::Normal(c))
        ) if c == "tmp"
    ) && matches!(
        comps.next(),
        Some(std::path::Component::Normal(name)) if name.to_string_lossy().starts_with(".mount")
    )
}

/// Kandidat core terpasang (root-owned hasil install skrip/AUR)
/// untuk di-spawn helper root, terurut prioritas.
pub fn installed_core_candidates() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/local/bin/usque-core"),
        PathBuf::from("/usr/lib/usque-gui/usque-core"),
    ]
}

/// Pilih core_path yang dikirim GUI ke helper TUN: core terpasang
/// lebih dulu (helper root hanya boleh men-spawn core root-owned
/// yang terbaca root), discovery GUI hanya cadangan dan tidak
/// pernah path mount AppImage. Mengembalikan None bila tidak ada
/// kandidat yang layak (pemanggil memakai discovery apa adanya
/// agar helper memberi error jujur).
pub fn resolve_helper_core_path(
    discovered: &Path,
    exists: &impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    for cand in installed_core_candidates() {
        if exists(&cand) {
            return Some(cand);
        }
    }
    if !is_appimage_mount_path(discovered) && exists(discovered) {
        return Some(discovered.to_path_buf());
    }
    None
}

/// Apakah Beranda perlu menawarkan pasang ulang helper: mode TUN,
/// tidak ada sesi aktif, helper terpasang (socket ada), tetapi
/// core terpasang hilang (dihapus manual) atau helper sendiri
/// melaporkan core hilang di statusnya. Mode Proxy tidak
/// terpengaruh (core bawaan paket dipakai GUI langsung).
pub fn needs_helper_reinstall(
    mode_tun: bool,
    session_active: bool,
    helper_available: bool,
    installed_core_exists: bool,
    helper_reports_core_missing: bool,
) -> bool {
    mode_tun
        && !session_active
        && helper_available
        && (!installed_core_exists || helper_reports_core_missing)
}

/// Path exe untuk Exec handler callback Zero Trust. Di dalam
/// AppImage, `current_exe` menunjuk path mount sementara
/// (/tmp/.mount*) yang hilang sesudah AppImage ditutup; env
/// APPIMAGE (diisi runtime AppImage) menunjuk file .AppImage itu
/// sendiri dan harus dipakai. Di luar AppImage pakai current_exe.
pub fn handler_exec_path(appimage_env: Option<&str>, current_exe: &Path) -> PathBuf {
    if let Some(appimage) = appimage_env {
        let appimage = appimage.trim();
        if !appimage.is_empty() {
            let path = PathBuf::from(appimage);
            if path.is_absolute() {
                return path;
            }
        }
    }
    current_exe.to_path_buf()
}

/// Root staging payload install: direktori reguler di luar mount
/// AppImage agar proses root pkexec bisa membacanya. Mount FUSE
/// AppImage privat untuk user pemasang (tanpa allow_other), jadi
/// bash root gagal membuka skrip di /tmp/.mount* (exit 126
/// Permission denied, bukti lapangan 0.1.1).
pub fn staging_root(cache_home: Option<&Path>, home: &Path) -> PathBuf {
    let base = match cache_home {
        Some(c) if c.is_absolute() => c.to_path_buf(),
        _ => home.join(".cache"),
    };
    base.join("usque-gui").join("install-staging")
}

/// Satu file payload staging: sumber absolut, tujuan relatif root
/// staging, dan apakah file harus executable (skrip + binary).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingFile {
    pub src: PathBuf,
    pub dst_rel: PathBuf,
    pub executable: bool,
}

/// File packaging wajib skrip install (relatif root paket).
const STAGING_PACKAGING_REQUIRED: &[&str] = &[
    "packaging/systemd/usque-helper.service",
    "packaging/polkit/id.bluehat.usque-gui.helper.policy",
    "packaging/polkit/49-usque-gui.rules.in",
    "packaging/desktop/usque-gui-zt.desktop.in",
    "packaging/desktop/usque-gui.desktop",
    "packaging/icons/usque-gui.svg",
];

/// Ikon PNG opsional (skrip install memasangnya bila ada).
const STAGING_ICON_PNGS: &[&str] = &[
    "packaging/icons/usque-gui-256.png",
    "packaging/icons/usque-gui-128.png",
    "packaging/icons/usque-gui-64.png",
    "packaging/icons/usque-gui-48.png",
    "packaging/icons/usque-gui-32.png",
];

/// Rencana staging install: meniru layout repo (scripts/ dan
/// packaging/ sejajar, dist/ sejajar) agar REPO_ROOT skrip
/// (dirname/..) menemukan packaging. Sumber hilang = Err jelas
/// sebelum pkexec dijalankan.
pub fn staging_plan_install(
    package_root: &Path,
    artifact_dir: &Path,
    gui_exe: &Path,
    exists: &impl Fn(&Path) -> bool,
) -> Result<Vec<StagingFile>, String> {
    let mut missing: Vec<String> = Vec::new();
    let mut plan: Vec<StagingFile> = Vec::new();
    fn require(
        plan: &mut Vec<StagingFile>,
        missing: &mut Vec<String>,
        src: PathBuf,
        dst_rel: &str,
        executable: bool,
        exists: &impl Fn(&Path) -> bool,
    ) {
        if exists(&src) {
            plan.push(StagingFile {
                src,
                dst_rel: PathBuf::from(dst_rel),
                executable,
            });
        } else {
            missing.push(src.display().to_string());
        }
    }
    for name in ["install-helper-dev.sh", "uninstall-helper-dev.sh"] {
        require(
            &mut plan,
            &mut missing,
            package_root.join("scripts").join(name),
            &format!("scripts/{name}"),
            true,
            exists,
        );
    }
    for rel in STAGING_PACKAGING_REQUIRED {
        require(
            &mut plan,
            &mut missing,
            package_root.join(rel),
            rel,
            false,
            exists,
        );
    }
    for rel in STAGING_ICON_PNGS {
        let src = package_root.join(rel);
        if exists(&src) {
            plan.push(StagingFile {
                src,
                dst_rel: PathBuf::from(rel),
                executable: false,
            });
        }
    }
    require(
        &mut plan,
        &mut missing,
        gui_exe.to_path_buf(),
        "dist/usque-gui",
        true,
        exists,
    );
    require(
        &mut plan,
        &mut missing,
        artifact_dir.join("usque-helper"),
        "dist/usque-helper",
        true,
        exists,
    );
    let core_src = ["usque-core", "usque-core-dev", "usque"]
        .iter()
        .map(|n| artifact_dir.join(n))
        .find(|p| exists(p));
    match core_src {
        Some(src) => plan.push(StagingFile {
            src,
            dst_rel: PathBuf::from("dist/usque-core"),
            executable: true,
        }),
        None => missing.push(format!(
            "{}/usque-core (atau usque-core-dev/usque)",
            artifact_dir.display()
        )),
    }
    if missing.is_empty() {
        Ok(plan)
    } else {
        Err(format!(
            "payload install tidak lengkap, file hilang: {}",
            missing.join(", ")
        ))
    }
}

/// Rencana staging uninstall: skrip uninstall saja (skrip tidak
/// membaca packaging/artifact; artifact yang hilang tidak boleh
/// memblokir uninstall).
pub fn staging_plan_uninstall(
    package_root: &Path,
    exists: &impl Fn(&Path) -> bool,
) -> Result<Vec<StagingFile>, String> {
    let src = package_root.join("scripts/uninstall-helper-dev.sh");
    if exists(&src) {
        Ok(vec![StagingFile {
            src,
            dst_rel: PathBuf::from("scripts/uninstall-helper-dev.sh"),
            executable: true,
        }])
    } else {
        Err(format!(
            "payload uninstall tidak lengkap, file hilang: {}",
            src.display()
        ))
    }
}

/// Root paket dari path skrip yang ditemukan discovery:
/// <root>/scripts/<nama>. Path kandidat boleh memuat `..`
/// (mis. usr/bin/../share/usque-gui/scripts); pemanggil
/// mengkanonikalisasi dulu bila perlu.
pub fn package_root_from_script(script: &Path) -> Option<PathBuf> {
    script.parent()?.parent().map(|p| p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn exists_in(set: HashSet<PathBuf>) -> impl Fn(&Path) -> bool {
        move |p: &Path| set.contains(p)
    }

    #[test]
    fn zip_layout_script_and_dist() {
        // zip: exe di <paket>/dist, skrip di <paket>/scripts.
        let exe_dir = Path::new("/home/u/pkg/dist");
        let cwd = Path::new("/home/u/pkg");
        let files: HashSet<PathBuf> = [
            PathBuf::from("/home/u/pkg/dist/../scripts/install-helper-dev.sh"),
            PathBuf::from("/home/u/pkg/dist/usque-helper"),
            PathBuf::from("/home/u/pkg/dist/usque-core"),
        ]
        .into_iter()
        .collect();
        let exists = exists_in(files);
        let script = pick_existing(
            script_candidates(Some(exe_dir), cwd, "install-helper-dev.sh"),
            &exists,
        );
        assert_eq!(
            script,
            Some(PathBuf::from(
                "/home/u/pkg/dist/../scripts/install-helper-dev.sh"
            ))
        );
        let dist = pick_artifact_dir(artifact_candidates(Some(exe_dir), cwd), &exists);
        assert_eq!(dist, Some(PathBuf::from("/home/u/pkg/dist")));
    }

    #[test]
    fn appimage_layout_script_and_artifact() {
        // AppImage: exe di usr/bin, artifact usr/lib/usque-gui,
        // skrip usr/share/usque-gui/scripts.
        let exe_dir = Path::new("/tmp/.mountX/usr/bin");
        let cwd = Path::new("/home/u");
        let files: HashSet<PathBuf> = [
            PathBuf::from("/tmp/.mountX/usr/bin/../share/usque-gui/scripts/install-helper-dev.sh"),
            PathBuf::from(
                "/tmp/.mountX/usr/bin/../share/usque-gui/scripts/uninstall-helper-dev.sh",
            ),
            PathBuf::from("/tmp/.mountX/usr/bin/../lib/usque-gui/usque-helper"),
            PathBuf::from("/tmp/.mountX/usr/bin/../lib/usque-gui/usque-core"),
        ]
        .into_iter()
        .collect();
        let exists = exists_in(files);
        let script = pick_existing(
            script_candidates(Some(exe_dir), cwd, "install-helper-dev.sh"),
            &exists,
        );
        assert_eq!(
            script,
            Some(PathBuf::from(
                "/tmp/.mountX/usr/bin/../share/usque-gui/scripts/install-helper-dev.sh"
            ))
        );
        let uninstall = pick_existing(
            script_candidates(Some(exe_dir), cwd, "uninstall-helper-dev.sh"),
            &exists,
        );
        assert!(uninstall.is_some());
        let dist = pick_artifact_dir(artifact_candidates(Some(exe_dir), cwd), &exists);
        assert_eq!(
            dist,
            Some(PathBuf::from("/tmp/.mountX/usr/bin/../lib/usque-gui"))
        );
    }

    #[test]
    fn helper_core_prefers_installed_over_appimage_mount() {
        // Laporan lapangan v0.1.2: GUI AppImage mengirim core_path
        // mount; helper root tidak bisa membacanya. Core terpasang
        // harus menang.
        let discovered = Path::new("/tmp/.mount_usque-iJCNCF/usr/lib/usque-gui/usque-core");
        let files: HashSet<PathBuf> = [
            PathBuf::from("/usr/lib/usque-gui/usque-core"),
            discovered.to_path_buf(),
        ]
        .into_iter()
        .collect();
        let exists = exists_in(files);
        assert_eq!(
            resolve_helper_core_path(discovered, &exists),
            Some(PathBuf::from("/usr/lib/usque-gui/usque-core"))
        );
        assert!(is_appimage_mount_path(discovered));
        assert!(!is_appimage_mount_path(Path::new(
            "/usr/lib/usque-gui/usque-core"
        )));
    }

    #[test]
    fn reinstall_offered_only_for_tun_with_missing_core() {
        // Core terpasang dihapus manual: socket helper ada, core
        // tidak -> tawarkan pasang ulang.
        assert!(needs_helper_reinstall(true, false, true, false, false));
        // Helper melaporkan sendiri core hilang.
        assert!(needs_helper_reinstall(true, false, true, true, true));
        // Core ada dan helper diam: tidak perlu.
        assert!(!needs_helper_reinstall(true, false, true, true, false));
        // Mode Proxy tidak terpengaruh.
        assert!(!needs_helper_reinstall(false, false, true, false, true));
        // Sesi aktif / helper belum terpasang: bukan jalur ini.
        assert!(!needs_helper_reinstall(true, true, true, false, true));
        assert!(!needs_helper_reinstall(true, false, false, false, true));
    }

    #[test]
    fn helper_core_falls_back_to_discovery_outside_mount() {
        let discovered = Path::new("/home/u/pkg/dist/usque-core");
        let files: HashSet<PathBuf> = [discovered.to_path_buf()].into_iter().collect();
        let exists = exists_in(files);
        assert_eq!(
            resolve_helper_core_path(discovered, &exists),
            Some(discovered.to_path_buf())
        );
        // Mount tanpa core terpasang: tidak ada kandidat layak.
        let mount = Path::new("/tmp/.mountX/usr/lib/usque-gui/usque-core");
        let files2: HashSet<PathBuf> = [mount.to_path_buf()].into_iter().collect();
        let exists2 = exists_in(files2);
        assert_eq!(resolve_helper_core_path(mount, &exists2), None);
    }

    #[test]
    fn system_layout_script_and_artifact() {
        // Sistem: exe /usr/bin, artifact /usr/lib/usque-gui,
        // skrip /usr/share/usque-gui/scripts.
        let exe_dir = Path::new("/usr/bin");
        let cwd = Path::new("/home/u");
        let files: HashSet<PathBuf> = [
            PathBuf::from("/usr/bin/../share/usque-gui/scripts/install-helper-dev.sh"),
            PathBuf::from("/usr/bin/../lib/usque-gui/usque-helper"),
            PathBuf::from("/usr/bin/../lib/usque-gui/usque-core"),
        ]
        .into_iter()
        .collect();
        let exists = exists_in(files);
        assert!(pick_existing(
            script_candidates(Some(exe_dir), cwd, "install-helper-dev.sh"),
            &exists
        )
        .is_some());
        assert_eq!(
            pick_artifact_dir(artifact_candidates(Some(exe_dir), cwd), &exists),
            Some(PathBuf::from("/usr/bin/../lib/usque-gui"))
        );
    }

    #[test]
    fn installed_gui_layout_finds_share_scripts() {
        // Laporan lapangan 16 Desember 2026: GUI terpasang di
        // /usr/lib/usque-gui, skrip di /usr/share/usque-gui/scripts.
        // Discovery lama hanya mencoba ../share (= /usr/lib/share)
        // sehingga uninstall gagal "skrip tidak ditemukan".
        let exe_dir = Path::new("/usr/lib/usque-gui");
        let cwd = Path::new("/home/u");
        let files: HashSet<PathBuf> = [
            PathBuf::from("/usr/share/usque-gui/scripts/uninstall-helper-dev.sh"),
            PathBuf::from("/usr/lib/usque-gui/usque-helper"),
            PathBuf::from("/usr/lib/usque-gui/usque-core"),
        ]
        .into_iter()
        .collect();
        let exists = exists_in(files);
        assert!(pick_existing(
            script_candidates(Some(exe_dir), cwd, "uninstall-helper-dev.sh"),
            &exists
        )
        .is_some());
        // Artifact = folder exe sendiri (helper+core sibling).
        assert_eq!(
            pick_artifact_dir(artifact_candidates(Some(exe_dir), cwd), &exists),
            Some(PathBuf::from("/usr/lib/usque-gui"))
        );
    }

    #[test]
    fn no_package_no_paths() {
        let exists = exists_in(HashSet::new());
        assert!(pick_existing(
            script_candidates(
                Some(Path::new("/x")),
                Path::new("/y"),
                "install-helper-dev.sh"
            ),
            &exists
        )
        .is_none());
        assert!(pick_artifact_dir(
            artifact_candidates(Some(Path::new("/x")), Path::new("/y")),
            &exists
        )
        .is_none());
        // helper tanpa core tidak cukup.
        let partial: HashSet<PathBuf> = [PathBuf::from("/x/usque-helper")].into_iter().collect();
        let exists = exists_in(partial);
        assert!(pick_artifact_dir(
            artifact_candidates(Some(Path::new("/x")), Path::new("/y")),
            &exists
        )
        .is_none());
    }

    #[test]
    fn staging_plan_appimage_layout() {
        // Layout AppImage: root paket usr/share/usque-gui, artifact
        // usr/lib/usque-gui, GUI usr/bin/usque-gui.
        let root = Path::new("/tmp/.mountX/usr/share/usque-gui");
        let artifact = Path::new("/tmp/.mountX/usr/lib/usque-gui");
        let gui = Path::new("/tmp/.mountX/usr/bin/usque-gui");
        let mut files: HashSet<PathBuf> = [
            root.join("scripts/install-helper-dev.sh"),
            root.join("scripts/uninstall-helper-dev.sh"),
            artifact.join("usque-helper"),
            artifact.join("usque-core"),
            gui.to_path_buf(),
        ]
        .into_iter()
        .collect();
        for rel in STAGING_PACKAGING_REQUIRED {
            files.insert(root.join(rel));
        }
        files.insert(root.join("packaging/icons/usque-gui-256.png"));
        let exists = exists_in(files);
        let plan = staging_plan_install(root, artifact, gui, &exists).expect("plan lengkap");
        let dsts: Vec<String> = plan
            .iter()
            .map(|f| f.dst_rel.display().to_string())
            .collect();
        assert!(dsts.contains(&"scripts/install-helper-dev.sh".to_string()));
        assert!(dsts.contains(&"packaging/systemd/usque-helper.service".to_string()));
        assert!(dsts.contains(&"dist/usque-gui".to_string()));
        assert!(dsts.contains(&"dist/usque-helper".to_string()));
        assert!(dsts.contains(&"dist/usque-core".to_string()));
        // PNG opsional yang ada ikut; yang tidak ada dilewati.
        assert!(dsts.contains(&"packaging/icons/usque-gui-256.png".to_string()));
        assert!(!dsts.contains(&"packaging/icons/usque-gui-32.png".to_string()));
        // Skrip + binary executable, packaging tidak.
        for f in &plan {
            let rel = f.dst_rel.display().to_string();
            let expect_exec = rel.starts_with("scripts/") || rel.starts_with("dist/");
            assert_eq!(f.executable, expect_exec, "{rel}");
        }
        // GUI diambil dari exe berjalan, bukan dari artifact dir.
        let gui_file = plan
            .iter()
            .find(|f| f.dst_rel == Path::new("dist/usque-gui"))
            .expect("gui di plan");
        assert_eq!(gui_file.src, gui);
    }

    #[test]
    fn staging_plan_missing_source_is_clear_error() {
        let root = Path::new("/tmp/.mountX/usr/share/usque-gui");
        let exists = exists_in(HashSet::new());
        let err = staging_plan_install(
            root,
            Path::new("/tmp/.mountX/usr/lib/usque-gui"),
            Path::new("/tmp/.mountX/usr/bin/usque-gui"),
            &exists,
        )
        .expect_err("sumber hilang harus Err");
        assert!(err.contains("install-helper-dev.sh"), "{err}");
        assert!(err.contains("usque-helper"), "{err}");
        let err = staging_plan_uninstall(root, &exists).expect_err("uninstall hilang Err");
        assert!(err.contains("uninstall-helper-dev.sh"), "{err}");
    }

    #[test]
    fn staging_root_and_package_root() {
        assert_eq!(
            staging_root(Some(Path::new("/home/u/.cache")), Path::new("/home/u")),
            PathBuf::from("/home/u/.cache/usque-gui/install-staging")
        );
        assert_eq!(
            staging_root(None, Path::new("/home/u")),
            PathBuf::from("/home/u/.cache/usque-gui/install-staging")
        );
        assert_eq!(
            staging_root(Some(Path::new("relatif")), Path::new("/home/u")),
            PathBuf::from("/home/u/.cache/usque-gui/install-staging")
        );
        assert_eq!(
            package_root_from_script(Path::new(
                "/tmp/.mountX/usr/share/usque-gui/scripts/install-helper-dev.sh"
            )),
            Some(PathBuf::from("/tmp/.mountX/usr/share/usque-gui"))
        );
    }

    #[test]
    fn handler_exec_prefers_appimage_file() {
        let exe = Path::new("/tmp/.mountX/usr/bin/usque-gui");
        assert_eq!(
            handler_exec_path(Some("/home/u/Usque.AppImage"), exe),
            PathBuf::from("/home/u/Usque.AppImage")
        );
        assert_eq!(
            handler_exec_path(None, exe),
            PathBuf::from("/tmp/.mountX/usr/bin/usque-gui")
        );
        assert_eq!(
            handler_exec_path(Some("  "), exe),
            PathBuf::from("/tmp/.mountX/usr/bin/usque-gui")
        );
        assert_eq!(
            handler_exec_path(Some("relatif.AppImage"), exe),
            PathBuf::from("/tmp/.mountX/usr/bin/usque-gui")
        );
    }
}
