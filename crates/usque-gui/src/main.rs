mod app;
mod core_proc;
mod helper_client;
mod paths;
mod system_proxy;
mod trace_client;

fn main() -> eframe::Result<()> {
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
