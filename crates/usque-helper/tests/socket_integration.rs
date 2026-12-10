//! Integration test socket: daemon dry-run di socket temp, kirim
//! status/start_tun/stop_tun sebagai JSON per baris dan verifikasi response.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use usque_helper::{bind_socket, serve, Daemon, Response};

fn temp_dir() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "usque-helper-socktest-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn send(stream: &mut UnixStream, reader: &mut BufReader<UnixStream>, line: &str) -> Response {
    writeln!(stream, "{line}").unwrap();
    stream.flush().unwrap();
    let mut buf = String::new();
    reader.read_line(&mut buf).unwrap();
    serde_json::from_str(&buf)
        .unwrap_or_else(|e| panic!("response bukan JSON valid: {buf:?} ({e})"))
}

#[test]
fn socket_status_start_stop_dry_run() {
    let dir = temp_dir();
    let socket = dir.join("helper.sock");
    let journal = dir.join("journal.json");

    // Core + config valid untuk validasi start_tun.
    let core = dir.join("usque");
    std::fs::write(&core, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&core, std::fs::Permissions::from_mode(0o755)).unwrap();
    let config = dir.join("config.json");
    std::fs::write(&config, "{}").unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).unwrap();

    let daemon = Daemon::dry_run(journal.clone(), vec![]);
    let listener = bind_socket(&socket).unwrap();
    // Socket harus 0666 (otorisasi di peer-cred+polkit).
    let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o666);
    std::thread::spawn(move || serve(listener, daemon));

    let mut stream = UnixStream::connect(&socket).unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());

    let resp = send(&mut stream, &mut reader, r#"{"cmd":"status"}"#);
    assert!(resp.ok, "{resp:?}");
    assert_eq!(resp.state, "disconnected");

    let start = format!(
        r#"{{"cmd":"start_tun","core_path":"{}","config_path":"{}","transport":"http2","sni":"io.ruangguru.com","connect_port":443,"endpoint":"162.159.198.2","dns":["1.1.1.1","1.0.0.1"]}}"#,
        core.display(),
        config.display()
    );
    // start_tun asinkron: balasan segera starting, hasil akhir via status.
    let resp = send(&mut stream, &mut reader, &start);
    assert!(resp.ok, "{resp:?}");
    assert_eq!(resp.state, "starting");
    assert_eq!(resp.stage, "start");

    let mut connected = false;
    for _ in 0..200 {
        let resp = send(&mut stream, &mut reader, r#"{"cmd":"status"}"#);
        if resp.state == "connected" {
            assert!(resp.ok, "{resp:?}");
            connected = true;
            break;
        }
        assert_eq!(resp.state, "starting", "{resp:?}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(connected, "status tidak pernah connected");
    assert!(journal.exists());

    // Request rusak → error validasi, koneksi tetap hidup.
    let resp = send(&mut stream, &mut reader, r#"{"cmd":"tidak_ada"}"#);
    assert!(!resp.ok);
    assert_eq!(resp.stage, "validasi");

    let resp = send(&mut stream, &mut reader, r#"{"cmd":"stop_tun"}"#);
    assert!(resp.ok, "{resp:?}");
    assert_eq!(resp.state, "disconnected");
    assert!(!journal.exists());
}
