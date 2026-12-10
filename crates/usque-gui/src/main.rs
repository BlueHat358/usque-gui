mod app;
mod core_proc;
mod helper_client;
mod paths;
mod system_proxy;
mod trace_client;
mod tray;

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

Catatan: --stop/--status hanya untuk TUN helper. Mode Proxy tidak
punya daemon: proxy berhenti saat proses GUI ditutup. Menutup jendela
GUI (X) menyembunyikannya ke tray bila tray tersedia; TUN/proxy tetap
jalan. Menu tray Keluar memutus + membersihkan lalu keluar proses.";

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => {}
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

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Usque")
            .with_inner_size([880.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Usque",
        options,
        Box::new(|_cc| Ok(Box::new(app::UsqueApp::default()))),
    )
}
