//! Payload install/uninstall tertanam di binary GUI (F27, Bug 2
//! lapis kedua). GUI terpasang di sistem (atau binary lepas tanpa
//! folder paket) sebelumnya tidak menemukan skrip uninstall di
//! dekatnya dan berhenti di pesan "jalankan manual". Sekarang
//! skrip + file packaging disematkan saat kompilasi
//! (`include_str!`/`include_bytes!`) dan di-stage dari sematan bila
//! discovery di disk gagal, sehingga install/uninstall selalu bisa
//! jalan dari layout apa pun: AppImage, zip, terpasang, binary
//! lepas. Binary helper/core tetap dari paket/terpasang (tidak
//! disematkan: core Go belasan MB).
//!
//! Path relatif terhadap root repo: crates/usque-gui/src -> ../../../

/// Satu file tertanam: tujuan relatif root staging, isi, executable.
pub struct EmbeddedFile {
    pub dst_rel: &'static str,
    pub content: &'static [u8],
    pub executable: bool,
}

const fn text(dst_rel: &'static str, content: &'static str, executable: bool) -> EmbeddedFile {
    EmbeddedFile {
        dst_rel,
        content: content.as_bytes(),
        executable,
    }
}

/// Skrip + packaging yang dibutuhkan skrip install (daftar sama
/// dengan staging_plan_install di usque-logic) + ikon PNG.
pub const EMBEDDED_INSTALL_FILES: &[EmbeddedFile] = &[
    text(
        "scripts/install-helper-dev.sh",
        include_str!("../../../scripts/install-helper-dev.sh"),
        true,
    ),
    text(
        "scripts/uninstall-helper-dev.sh",
        include_str!("../../../scripts/uninstall-helper-dev.sh"),
        true,
    ),
    text(
        "packaging/systemd/usque-helper.service",
        include_str!("../../../packaging/systemd/usque-helper.service"),
        false,
    ),
    text(
        "packaging/polkit/id.bluehat.usque-gui.helper.policy",
        include_str!("../../../packaging/polkit/id.bluehat.usque-gui.helper.policy"),
        false,
    ),
    text(
        "packaging/polkit/49-usque-gui.rules.in",
        include_str!("../../../packaging/polkit/49-usque-gui.rules.in"),
        false,
    ),
    text(
        "packaging/desktop/usque-gui-zt.desktop.in",
        include_str!("../../../packaging/desktop/usque-gui-zt.desktop.in"),
        false,
    ),
    text(
        "packaging/desktop/usque-gui.desktop",
        include_str!("../../../packaging/desktop/usque-gui.desktop"),
        false,
    ),
    text(
        "packaging/icons/usque-gui.svg",
        include_str!("../../../packaging/icons/usque-gui.svg"),
        false,
    ),
    EmbeddedFile {
        dst_rel: "packaging/icons/usque-gui-256.png",
        content: include_bytes!("../../../packaging/icons/usque-gui-256.png"),
        executable: false,
    },
    EmbeddedFile {
        dst_rel: "packaging/icons/usque-gui-128.png",
        content: include_bytes!("../../../packaging/icons/usque-gui-128.png"),
        executable: false,
    },
    EmbeddedFile {
        dst_rel: "packaging/icons/usque-gui-64.png",
        content: include_bytes!("../../../packaging/icons/usque-gui-64.png"),
        executable: false,
    },
    EmbeddedFile {
        dst_rel: "packaging/icons/usque-gui-48.png",
        content: include_bytes!("../../../packaging/icons/usque-gui-48.png"),
        executable: false,
    },
    EmbeddedFile {
        dst_rel: "packaging/icons/usque-gui-32.png",
        content: include_bytes!("../../../packaging/icons/usque-gui-32.png"),
        executable: false,
    },
];

/// Skrip uninstall tertanam: uninstall tidak membaca packaging,
/// jadi satu file ini cukup dan selalu tersedia.
pub const EMBEDDED_UNINSTALL_SCRIPT: &str =
    include_str!("../../../scripts/uninstall-helper-dev.sh");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_payload_lengkap_dan_waras() {
        // Skrip tertanam adalah skrip sungguhan repo, bukan kosong.
        assert!(EMBEDDED_UNINSTALL_SCRIPT.contains("usque-helper"));
        assert!(EMBEDDED_UNINSTALL_SCRIPT.contains("/usr/share/usque-gui"));
        let names: Vec<&str> = EMBEDDED_INSTALL_FILES.iter().map(|f| f.dst_rel).collect();
        for wajib in [
            "scripts/install-helper-dev.sh",
            "scripts/uninstall-helper-dev.sh",
            "packaging/systemd/usque-helper.service",
            "packaging/polkit/id.bluehat.usque-gui.helper.policy",
            "packaging/polkit/49-usque-gui.rules.in",
            "packaging/desktop/usque-gui-zt.desktop.in",
            "packaging/desktop/usque-gui.desktop",
            "packaging/icons/usque-gui.svg",
            "packaging/icons/usque-gui-256.png",
        ] {
            assert!(names.contains(&wajib), "tertanan hilang: {wajib}");
        }
        for f in EMBEDDED_INSTALL_FILES {
            assert!(!f.content.is_empty(), "{} kosong", f.dst_rel);
            let expect_exec = f.dst_rel.starts_with("scripts/");
            assert_eq!(f.executable, expect_exec, "{}", f.dst_rel);
        }
        // PNG benar-benar PNG.
        let png = EMBEDDED_INSTALL_FILES
            .iter()
            .find(|f| f.dst_rel.ends_with("256.png"))
            .unwrap();
        assert_eq!(&png.content[..4], b"\x89PNG");
    }
}
