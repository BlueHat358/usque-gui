//! Spawn/monitor core sebagai subprocess. stdout dibaca baris demi baris di
//! thread terpisah; status hanya diambil dari event JSON (usque-logic).

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};

pub enum CoreMsg {
    Line(String),
    Exited,
}

pub struct CoreProc {
    child: Child,
}

impl CoreProc {
    pub fn spawn(
        binary: &PathBuf,
        config_path: &PathBuf,
        args: &[String],
    ) -> Result<(CoreProc, Receiver<CoreMsg>), String> {
        let mut child = Command::new(binary)
            .arg("-c")
            .arg(config_path)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("gagal menjalankan core {}: {e}", binary.display()))?;
        let (tx, rx) = mpsc::channel::<CoreMsg>();
        if let Some(stdout) = child.stdout.take() {
            let tx2 = tx.clone();
            std::thread::spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    match line {
                        Ok(l) => {
                            let _ = tx2.send(CoreMsg::Line(l));
                        }
                        Err(_) => break,
                    }
                }
                let _ = tx2.send(CoreMsg::Exited);
            });
        }
        if let Some(stderr) = child.stderr.take() {
            std::thread::spawn(move || {
                let reader = BufReader::new(stderr);
                for line in reader.lines() {
                    match line {
                        Ok(l) => {
                            let _ = tx.send(CoreMsg::Line(l));
                        }
                        Err(_) => break,
                    }
                }
            });
        }
        Ok((CoreProc { child }, rx))
    }

    pub fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

/// Jalankan core sekali jalan (register) dan tunggu hasilnya di thread.
/// Register core meminta persetujuan ToS lewat prompt stdin; pengguna
/// menekan tombol Register di GUI adalah persetujuan itu, jadi "y"
/// dikirim eksplisit (stdin null membuat register gagal di prompt).
pub fn run_once(
    binary: PathBuf,
    config_path: PathBuf,
    args: Vec<String>,
) -> Receiver<Result<String, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = Command::new(&binary)
            .arg("-c")
            .arg(&config_path)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("gagal menjalankan core: {e}"))
            .and_then(|mut child| {
                use std::io::Write;
                if let Some(stdin) = child.stdin.as_mut() {
                    let _ = stdin.write_all(b"y\n");
                }
                child
                    .wait_with_output()
                    .map_err(|e| format!("gagal menunggu core: {e}"))
            })
            .and_then(|out| {
                let text = format!(
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                if out.status.success() {
                    Ok(text)
                } else {
                    Err(text.trim().to_string())
                }
            });
        let _ = tx.send(result);
    });
    rx
}
