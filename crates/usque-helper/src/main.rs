//! Binary helper scaffold M2. Di M1 binary ini hanya melaporkan status;
//! pemasangan route sungguhan masuk M2 setelah tes VM (PRD §12/§13).

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--version") {
        println!("usque-helper {} (scaffold M2)", env!("CARGO_PKG_VERSION"));
        return;
    }
    println!("usque-helper: scaffold M2 — route/DNS sungguhan belum diaktifkan di M1.");
    println!("Perintah yang dikenal: snapshot, apply, cleanup, status (enum tertutup).");
}
