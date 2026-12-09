//! Daemon helper M2 (PRD §6.3): dijalankan systemd sebagai root,
//! diotorisasi polkit. Mendengarkan Unix socket JSON-per-baris dan
//! memasang route/DNS TUN lewat engine di lib.
//!
//! Argumen:
//! - `--socket <path>` (default /run/usque-gui/helper.sock, env USQUE_HELPER_SOCKET)
//! - `--journal <path>` (default /var/lib/usque-gui/journal.json, env USQUE_HELPER_JOURNAL)
//! - `--allow-uid <uid>` (boleh diulang / dipisah koma)
//! - `--dry-run` — runner/spawner/polkit mock yang hanya mencatat perintah;
//!   untuk smoke test CI, tidak mengubah sistem apa pun.
//!
//! Socket di-chmod 0666: otorisasi dilakukan peer-cred (SO_PEERCRED) +
//! polkit per request, bukan izin file socket (lihat lib::bind_socket).

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use usque_helper::{
    bind_socket, serve, AccessControl, Daemon, Engine, EngineConfig, SystemCoreSpawner,
    SystemPolkit, SystemRunner,
};

struct Args {
    socket: PathBuf,
    journal: PathBuf,
    allow_uids: Vec<u32>,
    dry_run: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut socket = std::env::var("USQUE_HELPER_SOCKET")
        .unwrap_or_else(|_| "/run/usque-gui/helper.sock".to_string());
    let mut journal = std::env::var("USQUE_HELPER_JOURNAL")
        .unwrap_or_else(|_| "/var/lib/usque-gui/journal.json".to_string());
    let mut allow_uids: Vec<u32> = Vec::new();
    let mut dry_run = false;

    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--socket" => {
                i += 1;
                socket = argv.get(i).cloned().ok_or("--socket butuh nilai")?;
            }
            "--journal" => {
                i += 1;
                journal = argv.get(i).cloned().ok_or("--journal butuh nilai")?;
            }
            "--allow-uid" => {
                i += 1;
                let v = argv.get(i).cloned().ok_or("--allow-uid butuh nilai")?;
                for part in v.split(',') {
                    let uid: u32 = part
                        .trim()
                        .parse()
                        .map_err(|_| format!("--allow-uid tidak valid: {part:?}"))?;
                    allow_uids.push(uid);
                }
            }
            "--dry-run" => dry_run = true,
            "--version" => {
                println!("usque-helper {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            "--help" | "-h" => {
                println!(
                    "usque-helper — daemon TUN Usque GUI\n\
                     --socket <path>   socket Unix (default /run/usque-gui/helper.sock, env USQUE_HELPER_SOCKET)\n\
                     --journal <path>  journal pemulihan (default /var/lib/usque-gui/journal.json, env USQUE_HELPER_JOURNAL)\n\
                     --allow-uid <uid> UID yang diizinkan (boleh diulang/koma)\n\
                     --dry-run         mock runner/spawner/polkit untuk smoke test CI"
                );
                std::process::exit(0);
            }
            other => return Err(format!("argumen tidak dikenal: {other}")),
        }
        i += 1;
    }
    Ok(Args {
        socket: PathBuf::from(socket),
        journal: PathBuf::from(journal),
        allow_uids,
        dry_run,
    })
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("usque-helper: {e}");
            std::process::exit(2);
        }
    };

    let mut daemon = if args.dry_run {
        eprintln!("[usque-helper] mode dry-run: perintah sistem hanya dicatat");
        Daemon::dry_run(args.journal.clone(), args.allow_uids.clone())
    } else {
        let engine = Engine::new(
            Box::new(SystemRunner),
            Box::new(SystemCoreSpawner),
            args.journal.clone(),
            EngineConfig::default(),
        );
        Daemon::new(
            engine,
            AccessControl::new(args.allow_uids.clone()),
            Box::new(SystemPolkit),
        )
    };

    // Recovery dari journal SEBELUM menerima koneksi apa pun.
    let recovery = daemon.engine.recover();
    eprintln!("[usque-helper] {recovery}");

    let listener = match bind_socket(&args.socket) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("usque-helper: {e}");
            std::process::exit(1);
        }
    };
    eprintln!(
        "[usque-helper] mendengarkan di {} (journal {})",
        args.socket.display(),
        args.journal.display()
    );
    serve(listener, Arc::new(Mutex::new(daemon)));
}
