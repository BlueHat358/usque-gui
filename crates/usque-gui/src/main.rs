mod app;
mod core_proc;
mod embedded_payload;
mod helper_client;
mod install_staging;
mod ota;
mod paths;
mod single_instance;
mod system_proxy;
mod trace_client;
mod tray;
mod x11_hide;
mod zt_handler;

const HELP: &str = "\
Usque — GUI WARP via MASQUE

Pemakaian:
  usque-gui            buka GUI (tray StatusNotifier bila tersedia)
  usque-gui --status   cetak status TUN dari helper lalu keluar
                       (kode 0 = helper menjawab, 1 = tidak terjangkau)
  usque-gui --stop     hentikan TUN lewat helper lalu keluar
                       (kode 0 = cleanup bersih, 2 = cleanup gagal,
                        1 = helper tidak terjangkau/gagal lain)
  usque-gui --help     bantuan ini
  usque-gui --zt-callback <url>
                       handler callback enrollment Zero Trust
                       (dipanggil browser lewat scheme
                       com.cloudflare.warp://; bukan untuk manual)

Instance tunggal: membuka usque-gui lagi saat GUI sudah berjalan
menampilkan jendela instance yang ada lalu keluar (tidak membuat
GUI/tray kedua).

Catatan: --stop/--status hanya untuk TUN helper. Mode Proxy tidak
punya daemon: proxy berhenti saat proses GUI ditutup. Menutup jendela
GUI (X) menyembunyikannya ke tray bila tray tersedia; TUN/proxy tetap
jalan. Menu tray Stop & Keluar memutus + membersihkan lalu keluar proses.

Di sesi Wayland dengan XWayland, GUI berjalan lewat backend X11 agar
X benar-benar menghilangkan jendela dari panel (Visible(false) no-op
di Wayland native). Pasang USQUE_NATIVE_WAYLAND=1 untuk memaksa
Wayland native (X menjadi minimize ke tray).";

fn env_present(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

fn native_wayland_override() -> bool {
    matches!(
        std::env::var("USQUE_NATIVE_WAYLAND")
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes"
    )
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut zt_initial: Option<(String, String)> = None;
    match args.first().map(String::as_str) {
        None => {}
        Some("--zt-callback") => {
            // Handler scheme callback Zero Trust: serahkan token ke
            // GUI yang menunggu, atau menjadi GUI dengan token terisi.
            match args.get(1) {
                Some(url) => match zt_handler::handle_callback(url) {
                    zt_handler::CallbackOutcome::Handled => std::process::exit(0),
                    zt_handler::CallbackOutcome::StartGui { host, token } => {
                        zt_initial = Some((host, token));
                    }
                },
                None => std::process::exit(0),
            }
        }
        Some("--status") => {
            let (text, code) = helper_client::cli_status(&helper_client::HelperClient::from_env());
            println!("{text}");
            std::process::exit(code);
        }
        Some("--stop") => {
            let (text, code) = helper_client::cli_stop(&helper_client::HelperClient::from_env());
            println!("{text}");
            std::process::exit(code);
        }
        Some("--help" | "-h") => {
            println!("{HELP}");
            return Ok(());
        }
        Some(other) => {
            eprintln!("argumen tidak dikenal: {other}\n\n{HELP}");
            std::process::exit(2);
        }
    }

    // Pilih backend jendela SEBELUM run_native: sesi Wayland yang
    // punya XWayland memakai backend X11 agar hide-to-tray benar-
    // benar meng-unmap jendela (Visible(false) no-op di Wayland).
    let decision = usque_logic::tray::choose_backend(
        env_present("WAYLAND_DISPLAY"),
        env_present("DISPLAY"),
        native_wayland_override(),
    );
    if decision.force_x11_env {
        // winit 0.30 tidak lagi membaca WINIT_UNIX_BACKEND (dihapus
        // sejak 0.29): backend dipilih dari WAYLAND_DISPLAY/DISPLAY,
        // Wayland menang bila WAYLAND_DISPLAY terisi. Memaksa X11 =
        // menghapus WAYLAND_DISPLAY + WAYLAND_SOCKET dari env proses
        // ini sebelum event loop dibuat (DISPLAY XWayland tetap ada).
        std::env::remove_var("WAYLAND_DISPLAY");
        std::env::remove_var("WAYLAND_SOCKET");
    }

    // Single-instance (F27 Bug 3): instance kedua menampilkan
    // jendela instance pertama lalu keluar. Token ZT yang membuka
    // GUI diteruskan ke instance berjalan, bukan GUI kedua.
    // Restart sesudah OTA menunggu kunci instance lama lepas.
    let restart_wait = matches!(
        std::env::var("USQUE_INSTANCE_RESTART").ok().as_deref(),
        Some("1") | Some("true") | Some("yes")
    );
    let pending = match &zt_initial {
        Some((host, token)) => single_instance::InstanceCmd::ZtToken {
            host: host.clone(),
            token: token.clone(),
        },
        None => single_instance::InstanceCmd::Show,
    };
    let (instance_guard, instance_rx) = match single_instance::acquire(pending, restart_wait) {
        Ok(single_instance::InstanceOutcome::Primary { guard, rx }) => (Some(guard), Some(rx)),
        Ok(single_instance::InstanceOutcome::Secondary) => {
            eprintln!("Usque GUI sudah berjalan; jendelanya ditampilkan, instance ini keluar.");
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Usque")
            .with_inner_size([960.0, 680.0])
            .with_min_inner_size([720.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Usque",
        options,
        Box::new(move |_cc| {
            Ok(Box::new(app::UsqueApp::with_backend_zt(
                decision,
                zt_initial,
                instance_guard,
                instance_rx,
            )))
        }),
    )
}
