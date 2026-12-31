//! Статус в Discord через его местный канал. Наружу лаунчер ничего не отправляет: дальше это дело самого Discord.
use crate::net::Res;
use crate::store::{settings, Inst};
use serde_json::{json, Value};
use std::fs::File;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::time::Duration;

/// Номер приложения IslandMC в Discord. Пока его нет, нужен свой в настройках.
pub const APP: &str = "";

pub fn app() -> String {
    let s = settings();
    let own = s["DiscordId"].as_str().unwrap_or("").trim();
    if own.is_empty() { APP.into() } else { own.into() }
}
fn put(f: &mut File, op: u32, v: &Value) -> std::io::Result<()> {
    let b = v.to_string();
    let mut o = op.to_le_bytes().to_vec();
    o.extend((b.len() as u32).to_le_bytes());
    o.extend(b.as_bytes());
    f.write_all(&o)
}
fn take(f: &mut File) -> std::io::Result<(u32, Value)> {
    let mut h = [0; 8];
    f.read_exact(&mut h)?;
    let n = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
    if n > 1 << 20 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut b = vec![0; n];
    f.read_exact(&mut b)?;
    Ok((u32::from_le_bytes([h[0], h[1], h[2], h[3]]), serde_json::from_slice(&b).unwrap_or_default()))
}
fn open(id: &str, pipe: &str) -> Res<File> {
    let mut why = "Discord не запущен";
    for k in 0..10 {
        let Ok(mut f) = File::options().read(true).write(true).open(format!(r"\\.\pipe\{pipe}-{k}")) else { continue };
        if put(&mut f, 0, &json!({"v": 1, "client_id": id})).is_ok() {
            match take(&mut f) {
                Ok((1, v)) if v["evt"] == "READY" => return Ok(f),
                _ => why = "Discord не узнал номер приложения",
            }
        }
    }
    Err(why.into())
}
fn activity(f: &mut File, pid: u32, a: Value) -> Res<()> {
    let bad = |_| "Discord закрыл связь".to_string();
    put(f, 1, &json!({"cmd": "SET_ACTIVITY", "nonce": crate::store::new_id(), "args": {"pid": pid, "activity": a}})).map_err(bad)?;
    let (_, v) = take(f).map_err(bad)?;
    if v["evt"] == "ERROR" { Err("Discord не принял статус".into()) } else { Ok(()) }
}

/// Пока значение живо, статус держится.
pub struct Show(Arc<AtomicBool>);
impl Drop for Show {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}
fn say(i: &Inst, start: i64) -> Value {
    let l = match i.str("loader") { "" => String::new(), "fabric" => ", Fabric".into(), "quilt" => ", Quilt".into(), "forge" => ", Forge".into(), "neoforge" => ", NeoForge".into(), x => format!(", {x}") };
    let name: String = i.str("name").chars().take(100).collect();
    let mut a = json!({"state": format!("Minecraft {}{l}", i.str("ver")), "timestamps": {"start": start}});
    // Discord не берёт строки короче двух знаков
    if settings()["DiscordName"] != false && name.chars().count() > 1 {
        a["details"] = json!(name);
    }
    a
}
pub fn show(i: &Inst, pid: u32, start: i64) -> Option<Show> {
    let id = app();
    if settings()["DiscordOn"] == false || !good(&id) {
        return None;
    }
    let (stop, a) = (Arc::new(AtomicBool::new(false)), say(i, start));
    let s2 = stop.clone();
    std::thread::spawn(move || while !s2.load(Relaxed) {
        // Discord могли открыть уже после игры, поэтому пробуем снова
        if let Ok(mut f) = open(&id, "discord-ipc") {
            while activity(&mut f, pid, a.clone()).is_ok() {
                for _ in 0..60 {
                    if s2.load(Relaxed) {
                        let _ = activity(&mut f, pid, Value::Null);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        }
        for _ in 0..40 {
            if s2.load(Relaxed) { return }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    Some(Show(stop))
}
fn good(id: &str) -> bool {
    (17..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}
/// Проверка из настроек: статус повисит двадцать секунд.
pub fn test() -> Res<()> {
    let id = app();
    if !good(&id) {
        return Err("Номер приложения Discord состоит из 17–20 цифр".into());
    }
    let mut f = open(&id, "discord-ipc")?;
    let pid = std::process::id();
    activity(&mut f, pid, json!({"details": "IslandMC", "state": "Проверка связи"}))?;
    std::thread::spawn(move || { std::thread::sleep(Duration::from_secs(20)); let _ = activity(&mut f, pid, Value::Null); });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::io::FromRawHandle;
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
    use windows::Win32::System::Pipes::*;
    #[test]
    fn talks() {
        let name = format!("sun-discord-{}", std::process::id());
        let h = unsafe { CreateNamedPipeW(&HSTRING::from(format!(r"\\.\pipe\{name}-3")), PIPE_ACCESS_DUPLEX, PIPE_TYPE_BYTE | PIPE_WAIT, 1, 4096, 4096, 0, None) };
        assert!(!h.is_invalid());
        let h = h.0 as usize;
        let t = std::thread::spawn(move || {
            let h = windows::Win32::Foundation::HANDLE(h as _);
            unsafe { let _ = ConnectNamedPipe(h, None); }
            let mut f = unsafe { File::from_raw_handle(h.0) };
            let (op, hello) = take(&mut f).unwrap();
            put(&mut f, 1, &json!({"evt": "READY"})).unwrap();
            let (_, a) = take(&mut f).unwrap();
            put(&mut f, 1, &json!({"cmd": "SET_ACTIVITY", "evt": null})).unwrap();
            let _ = f.read(&mut [0; 1]); // ждём, пока собеседник уйдёт
            (op, hello, a)
        });
        let mut f = open("12345678901234567", &name).unwrap();
        let i = Inst { dir: Default::default(), meta: json!({"name": "Зимовка", "ver": "26.2", "loader": "fabric"}) };
        activity(&mut f, 7, say(&i, 5)).unwrap();
        drop(f);
        let (op, hello, a) = t.join().unwrap();
        assert!(op == 0 && hello["client_id"] == "12345678901234567" && a["args"]["pid"] == 7);
        assert_eq!((&a["args"]["activity"]["details"], &a["args"]["activity"]["state"]), (&json!("Зимовка"), &json!("Minecraft 26.2, Fabric")));
        assert!(good("12345678901234567") && !good("12") && !good("1234567890123456x"));
    }
}
