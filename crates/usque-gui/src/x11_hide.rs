//! Hide/show jendela X11 secara langsung lewat x11rb.
//!
//! Bukti lapangan (CachyOS KDE, XWayland): `ViewportCommand::Visible(false)`
//! pada root viewport tidak meng-unmap jendela di eframe 0.32 — perintah
//! tercatat di log GUI tetapi jendela tetap tampil dan bisa diklik X lagi.
//! Jalur ini meng-unmap/map window X11 milik proses sendiri secara
//! langsung, setara `QWidget::hide()` pada aplikasi Qt seperti Throne:
//! jendela hilang dari panel/taskbar, hanya ikon tray tersisa.
//!
//! Window dicari lewat `_NET_WM_PID` == pid proses ini dan judul
//! mengandung "Usque". XID di-cache pemanggil sesudah ketemu.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ConfigureWindowAux, ConnectionExt, InputFocus, StackMode, Window,
};
use x11rb::CURRENT_TIME;

fn intern(conn: &impl Connection, name: &[u8]) -> Result<u32, String> {
    conn.intern_atom(false, name)
        .map_err(|e| format!("intern_atom: {e}"))?
        .reply()
        .map(|r| r.atom)
        .map_err(|e| format!("intern_atom reply: {e}"))
}

fn window_pid(conn: &impl Connection, win: Window, pid_atom: u32) -> Option<u32> {
    let reply = conn
        .get_property(false, win, pid_atom, AtomEnum::CARDINAL, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    let value = reply.value32()?.next();
    value
}

fn window_title(conn: &impl Connection, win: Window, name_atom: u32, utf8_atom: u32) -> String {
    for ty in [utf8_atom, AtomEnum::STRING.into()] {
        if let Ok(cookie) = conn.get_property(false, win, name_atom, ty, 0, 256) {
            if let Ok(reply) = cookie.reply() {
                if !reply.value.is_empty() {
                    return String::from_utf8_lossy(&reply.value).into_owned();
                }
            }
        }
    }
    String::new()
}

#[allow(clippy::too_many_arguments)]
fn collect_windows(
    conn: &impl Connection,
    root: Window,
    pid_atom: u32,
    name_atom: u32,
    utf8_atom: u32,
    pid: u32,
    depth: usize,
    out: &mut Vec<Window>,
) {
    if depth == 0 {
        return;
    }
    let Ok(cookie) = conn.query_tree(root) else {
        return;
    };
    let Ok(tree) = cookie.reply() else {
        return;
    };
    for child in tree.children {
        if window_pid(conn, child, pid_atom) == Some(pid)
            && window_title(conn, child, name_atom, utf8_atom).contains("Usque")
        {
            out.push(child);
        }
        collect_windows(
            conn,
            child,
            pid_atom,
            name_atom,
            utf8_atom,
            pid,
            depth - 1,
            out,
        );
    }
}

/// Cari XID jendela utama proses ini. Err dengan pesan jujur bila
/// koneksi X11 gagal atau jendela tidak ketemu.
pub fn find_own_window() -> Result<Window, String> {
    let (conn, screen_num) = x11rb::connect(None).map_err(|e| format!("koneksi X11 gagal: {e}"))?;
    let root = conn
        .setup()
        .roots
        .get(screen_num)
        .ok_or("screen X11 tidak ada")?
        .root;
    let pid_atom = intern(&conn, b"_NET_WM_PID")?;
    let name_atom = intern(&conn, b"_NET_WM_NAME")?;
    let utf8_atom = intern(&conn, b"UTF8_STRING")?;
    let pid = std::process::id();
    let mut found = Vec::new();
    // KWin me-reparent jendela klien ke frame window: telusuri 3 lapis.
    collect_windows(
        &conn, root, pid_atom, name_atom, utf8_atom, pid, 3, &mut found,
    );
    found
        .first()
        .copied()
        .ok_or_else(|| "jendela X11 proses ini tidak ditemukan".to_string())
}

/// Unmap jendela (hilang dari panel). `cached` dipakai bila ada;
/// kembalikan XID yang dipakai agar pemanggil bisa meng-cache.
pub fn hide(cached: Option<Window>) -> Result<Window, String> {
    let (conn, _) = x11rb::connect(None).map_err(|e| format!("koneksi X11 gagal: {e}"))?;
    let win = match cached {
        Some(w) => w,
        None => find_own_window()?,
    };
    conn.unmap_window(win)
        .map_err(|e| format!("unmap_window: {e}"))?;
    conn.flush().map_err(|e| format!("flush X11: {e}"))?;
    Ok(win)
}

/// Map lagi jendela + angkat + fokus.
pub fn show(cached: Option<Window>) -> Result<Window, String> {
    let (conn, _) = x11rb::connect(None).map_err(|e| format!("koneksi X11 gagal: {e}"))?;
    let win = match cached {
        Some(w) => w,
        None => find_own_window()?,
    };
    conn.map_window(win)
        .map_err(|e| format!("map_window: {e}"))?;
    conn.configure_window(win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE))
        .map_err(|e| format!("configure_window: {e}"))?;
    conn.set_input_focus(InputFocus::PARENT, win, CURRENT_TIME)
        .map_err(|e| format!("set_input_focus: {e}"))?;
    conn.flush().map_err(|e| format!("flush X11: {e}"))?;
    Ok(win)
}
