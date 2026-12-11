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
        out.push(dir.join("../scripts").join(script_name));
        out.push(dir.join("scripts").join(script_name));
    }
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
