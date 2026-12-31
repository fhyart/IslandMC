//! Опрос сервера Minecraft: сколько игроков, какая версия, что написано в описании.
use crate::net::Res;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};
use windows::core::HSTRING;
use windows::Win32::NetworkManagement::Dns::*;

/// Адрес и порт. Без порта сначала спрашиваем запись SRV, как сама игра.
pub fn split(a: &str) -> Res<(String, Option<u16>)> {
    let a = a.trim();
    let (h, p) = match a.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, Some(p.parse::<u16>().ok().filter(|p| *p > 0).ok_or("Неправильный порт сервера")?)),
        _ => (a, None),
    };
    if h.is_empty() || !h.chars().all(|c| c.is_alphanumeric() || ".-_".contains(c)) {
        return Err("Неправильный адрес сервера".into());
    }
    Ok((h.to_string(), p))
}
fn srv(h: &str) -> Option<(String, u16)> {
    unsafe {
        let mut r = std::ptr::null_mut();
        let e = DnsQuery_W(&HSTRING::from(format!("_minecraft._tcp.{h}")), DNS_TYPE_SRV, DNS_QUERY_STANDARD, None, &mut r, None);
        if e.0 != 0 || r.is_null() {
            return None;
        }
        // функция с буквой W отдаёт записи с широкими строками, хотя тип назван иначе
        let (mut q, mut out) = (r as *const DNS_RECORDW, None);
        while !q.is_null() {
            if (*q).wType == DNS_TYPE_SRV.0 {
                let s = &(*q).Data.SRV;
                out = s.pNameTarget.to_string().ok().map(|n| (n, s.wPort));
                break;
            }
            q = (*q).pNext;
        }
        DnsFree(Some(r as _), DnsFreeRecordList);
        out
    }
}
fn var(mut n: u32, o: &mut Vec<u8>) {
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        o.push(if n == 0 { b } else { b | 0x80 });
        if n == 0 { return }
    }
}
fn read_var(s: &mut impl Read) -> Res<u32> {
    let mut v = 0u32;
    for k in 0..5 {
        let mut b = [0];
        s.read_exact(&mut b).map_err(|_| "Сервер не ответил")?;
        v |= ((b[0] & 0x7f) as u32) << (7 * k);
        if b[0] & 0x80 == 0 { return Ok(v) }
    }
    Err("Сервер ответил непонятно".into())
}
/// Описание приходит строкой или деревом. Цвета убираем.
fn plain(v: &Value) -> String {
    let raw = match v {
        Value::String(s) => s.clone(),
        Value::Array(l) => l.iter().map(plain).collect(),
        Value::Object(_) => format!("{}{}", v["text"].as_str().or(v["translate"].as_str()).unwrap_or(""), v["extra"].as_array().into_iter().flatten().map(plain).collect::<String>()),
        _ => String::new(),
    };
    let (mut o, mut skip) = (String::new(), false);
    for c in raw.chars() {
        if skip { skip = false } else if c == '§' { skip = true } else { o.push(c) }
    }
    o
}
/// Номер версии игры из строки вроде «Purpur 26.2» или «Velocity 1.7.2-26.2»: у прокси нужен последний.
fn game_ver(s: &str) -> String {
    s.split(|c: char| !(c.is_ascii_digit() || c == '.')).map(|x| x.trim_matches('.')).filter(|x| x.contains('.') && x.split('.').count() <= 3).next_back().unwrap_or("").to_string()
}
pub fn ping(addr: &str) -> Res<Value> {
    let (h, p) = split(addr)?;
    let (to, port) = match p { Some(p) => (h.clone(), p), None => srv(&h).unwrap_or((h.clone(), 25565)) };
    let wait = Duration::from_secs(5);
    let l: Vec<_> = (to.as_str(), port).to_socket_addrs().map_err(|_| "Такого адреса нет в сети")?.collect();
    let t = Instant::now();
    let mut s = l.iter().find_map(|a| TcpStream::connect_timeout(a, wait).ok()).ok_or("Сервер не отвечает")?;
    let ms = t.elapsed().as_millis() as u64;
    let _ = (s.set_read_timeout(Some(wait)), s.set_write_timeout(Some(wait)));
    let mut b = vec![0];
    var(47, &mut b);
    var(h.len() as u32, &mut b);
    b.extend(h.as_bytes());
    b.extend(port.to_be_bytes());
    b.push(1);
    let mut o = vec![];
    var(b.len() as u32, &mut o);
    o.extend(b);
    o.extend([1, 0]);
    s.write_all(&o).map_err(|_| "Сервер не ответил")?;
    read_var(&mut s)?;
    read_var(&mut s)?;
    let n = read_var(&mut s)?;
    if n > 2 << 20 {
        return Err("Сервер ответил непонятно".into());
    }
    let mut j = vec![0; n as usize];
    s.read_exact(&mut j).map_err(|_| "Сервер не ответил")?;
    let v: Value = serde_json::from_slice(&j).map_err(|_| "Сервер ответил непонятно")?;
    let name = v["version"]["name"].as_str().unwrap_or("");
    let motd = plain(&v["description"]).split_whitespace().collect::<Vec<_>>().join(" ");
    let icon = v["favicon"].as_str().filter(|f| f.starts_with("data:image/png;base64,") && f.len() < 200_000);
    Ok(json!({"online": v["players"]["online"].as_u64().unwrap_or(0), "max": v["players"]["max"].as_u64().unwrap_or(0), "soft": name, "ver": game_ver(name), "motd": motd.chars().take(160).collect::<String>(), "icon": icon, "ms": ms}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_things() {
        assert_eq!(split(" mc.example.net:25570 ").unwrap(), ("mc.example.net".into(), Some(25570)));
        assert!(split("a b").is_err() && split("x:0").is_err() && split("x:99999").is_err() && split("").is_err());
        assert_eq!((game_ver("Purpur 26.2"), game_ver("Velocity 1.7.2-26.2"), game_ver("Paper 1.21.11"), game_ver("test")), ("26.2".into(), "26.2".into(), "1.21.11".into(), "".into()));
        assert_eq!(plain(&json!({"text": "§aПри", "extra": ["вет", {"text": "§l!"}]})), "Привет!");
    }
    #[test]
    fn asks_a_server() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = [0; 256];
            let _ = s.read(&mut b);
            let j = json!({"version": {"name": "Paper 26.2"}, "players": {"online": 7, "max": 50}, "description": "Зима".repeat(60)}).to_string();
            let (mut body, mut o) = (vec![0], vec![]);
            var(j.len() as u32, &mut body);
            body.extend(j.as_bytes());
            var(body.len() as u32, &mut o);
            o.extend(body);
            s.write_all(&o).unwrap();
        });
        let v = ping(&format!("127.0.0.1:{port}")).unwrap();
        assert!(v["online"] == 7 && v["max"] == 50 && v["ver"] == "26.2" && v["motd"].as_str().unwrap().chars().count() == 160, "{v}");
    }
}
