//! Сеть на WinHTTP: запросы и пакетная докачка файлов с проверкой контрольных сумм.
use serde_json::Value;
use sha1::Digest;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::GetLastError;
use windows::Win32::Networking::WinHttp::*;

pub type Res<T> = Result<T, String>;
pub const STOP: &str = "Отменено";

struct H(*mut core::ffi::c_void);
impl Drop for H {
    fn drop(&mut self) {
        unsafe { let _ = WinHttpCloseHandle(self.0); }
    }
}

fn why() -> String {
    match unsafe { GetLastError().0 } {
        12007 => "Сервер не найден, проверьте интернет".into(),
        12002 => "Сервер слишком долго не отвечает".into(),
        12029 => "Не удалось подключиться к серверу".into(),
        12030 | 12152 => "Сервер оборвал соединение".into(),
        12175 => "Не удалось установить защищённое соединение".into(),
        e => format!("Ошибка сети {e}"),
    }
}

fn session() -> Res<*mut core::ffi::c_void> {
    static S: OnceLock<usize> = OnceLock::new();
    let s = *S.get_or_init(|| unsafe {
        let set = crate::store::settings();
        let name = HSTRING::from(concat!("IslandMC/", env!("CARGO_PKG_VERSION")));
        let h = match set["ProxyType"].as_str() {
            Some("HTTP") => {
                let p = HSTRING::from(format!("{}:{}", set["ProxyAddr"].as_str().unwrap_or(""), set["ProxyPort"]));
                WinHttpOpen(&name, WINHTTP_ACCESS_TYPE_NAMED_PROXY, &p, PCWSTR::null(), 0)
            }
            Some("None") => WinHttpOpen(&name, WINHTTP_ACCESS_TYPE_NO_PROXY, PCWSTR::null(), PCWSTR::null(), 0),
            _ => WinHttpOpen(&name, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0),
        };
        if !h.is_null() {
            let _ = WinHttpSetTimeouts(h, 10_000, 15_000, 30_000, 30_000);
        }
        h as usize
    });
    if s == 0 { Err("Windows не дала открыть сеть".into()) } else { Ok(s as _) }
}

/// Запрос с чтением по мере прихода. `on` возвращает false, чтобы прервать.
pub fn request(method: &str, url: &str, headers: &[(&str, &str)], body: &[u8], on: &mut dyn FnMut(u32, &[u8]) -> Res<()>) -> Res<u32> {
    request_for(method, url, headers, body, 30_000, on)
}
/// Без шифрования пускаем только на свой же компьютер: так работают местные ИИ.
pub fn is_local(url: &str) -> bool {
    url.strip_prefix("http://").map(|r| r.split('/').next().unwrap_or("")).is_some_and(|h| matches!(h.split(':').next(), Some("localhost" | "127.0.0.1")))
}
/// То же, но с своим сроком ожидания ответа в миллисекундах.
pub fn request_for(method: &str, url: &str, headers: &[(&str, &str)], body: &[u8], wait: i32, on: &mut dyn FnMut(u32, &[u8]) -> Res<()>) -> Res<u32> {
    let local = is_local(url);
    let rest = url.strip_prefix(if local { "http://" } else { "https://" }).ok_or_else(|| format!("Адрес без https: {url}"))?;
    let (host, path) = rest.find('/').map_or((rest, "/"), |i| rest.split_at(i));
    let (host, port) = match host.split_once(':') { Some((h, p)) => (h, p.parse::<u16>().map_err(|_| format!("Неправильный адрес: {url}"))?), None => (host, if local { 80 } else { 443 }) };
    if host.is_empty() || host.contains(['@', ':', '\\']) {
        return Err(format!("Неправильный адрес: {url}"));
    }
    let path = path.replace(' ', "%20");
    unsafe {
        let ok = |h: *mut core::ffi::c_void| if h.is_null() { Err(why()) } else { Ok(H(h)) };
        let c = ok(WinHttpConnect(session()?, &HSTRING::from(host), port, 0))?;
        let r = ok(WinHttpOpenRequest(c.0, &HSTRING::from(method), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), if local { WINHTTP_OPEN_REQUEST_FLAGS(0) } else { WINHTTP_FLAG_SECURE }))?;
        WinHttpSetTimeouts(r.0, 10_000, 15_000, wait, wait).map_err(|_| why())?;
        let off = WINHTTP_DISABLE_COOKIES.to_ne_bytes();
        WinHttpSetOption(Some(r.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&off)).map_err(|_| why())?;
        let h: Vec<u16> = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect::<String>().encode_utf16().collect();
        if !h.is_empty() {
            WinHttpAddRequestHeaders(r.0, &h, WINHTTP_ADDREQ_FLAG_ADD).map_err(|_| why())?;
        }
        let b = if body.is_empty() { None } else { Some(body.as_ptr() as *const _) };
        WinHttpSendRequest(r.0, None, b, body.len() as u32, body.len() as u32, 0).map_err(|_| why())?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut()).map_err(|_| why())?;
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut code as *mut _ as _), &mut n, std::ptr::null_mut()).map_err(|_| why())?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut got = 0u32;
            WinHttpReadData(r.0, buf.as_mut_ptr() as _, buf.len() as u32, &mut got).map_err(|_| why())?;
            if got == 0 {
                return Ok(code);
            }
            on(code, &buf[..got as usize])?;
        }
    }
}

pub fn send(method: &str, url: &str, headers: &[(&str, &str)], body: &[u8]) -> Res<(u32, Vec<u8>)> {
    let mut v = vec![];
    let code = request(method, url, headers, body, &mut |_, d| {
        if v.len() > 256 << 20 {
            return Err("Слишком большой ответ сервера".into());
        }
        v.extend_from_slice(d);
        Ok(())
    })?;
    Ok((code, v))
}

pub fn get(url: &str) -> Res<Vec<u8>> {
    let mut last = String::new();
    for k in 0..3u64 {
        match send("GET", url, &[], &[]) {
            Ok((200, b)) => return Ok(b),
            Ok((c, _)) if c < 500 && c != 429 => return Err(format!("{} ответил {c}", host(url))),
            Ok((c, _)) => last = format!("{} ответил {c}", host(url)),
            Err(e) => last = e,
        }
        std::thread::sleep(std::time::Duration::from_millis(400 << k));
    }
    Err(last)
}
pub fn json(url: &str) -> Res<Value> {
    serde_json::from_slice(&get(url)?).map_err(|_| format!("{} прислал непонятный ответ", host(url)))
}
pub fn host(u: &str) -> &str {
    u.strip_prefix("https://").or(u.strip_prefix("http://")).unwrap_or(u).split('/').next().unwrap_or("")
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}
pub fn sha1_of(p: &Path) -> Res<String> {
    let mut f = std::fs::File::open(p).map_err(|e| disk(p, &e))?;
    let mut h = sha1::Sha1::new();
    std::io::copy(&mut f, &mut h).map_err(|e| disk(p, &e))?;
    Ok(hex(&h.finalize()))
}
pub fn disk(p: &Path, e: &std::io::Error) -> String {
    let n = p.file_name().unwrap_or_default().to_string_lossy();
    match e.raw_os_error() {
        Some(32 | 33) => format!("«{n}» занят другой программой"),
        Some(5 | 19) => format!("Нет доступа к «{n}»"),
        Some(2 | 3) => format!("Не найден «{n}»"),
        Some(112 | 39) => "На диске кончилось место".into(),
        _ => format!("Ошибка диска с «{n}»: {e}"),
    }
}

/// Файл для скачивания. Пустая сумма значит, что сервер её не сообщил.
#[derive(Clone, Default, Debug)]
pub struct Job {
    pub url: String,
    pub path: PathBuf,
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
}
impl Job {
    pub fn ready(&self) -> bool {
        let Ok(m) = self.path.metadata() else { return false };
        if self.size > 0 {
            return m.len() == self.size;
        }
        m.len() > 0 && (self.sha1.is_empty() || sha1_of(&self.path).is_ok_and(|h| h.eq_ignore_ascii_case(&self.sha1)))
    }
}

/// Один файл качает кто-то один: две сборки рядом просят одни и те же библиотеки.
struct Claim<'a>(&'a Path);
static BUSY: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);
impl<'a> Claim<'a> {
    fn take(p: &'a Path, stop: &AtomicBool) -> Res<(Self, bool)> {
        let mut waited = false;
        loop {
            {
                let mut b = BUSY.lock().unwrap_or_else(|e| e.into_inner());
                if !b.iter().any(|x| x == p) {
                    b.push(p.to_path_buf());
                    return Ok((Claim(p), waited));
                }
            }
            if stop.load(Relaxed) {
                return Err(STOP.into());
            }
            waited = true;
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}
impl Drop for Claim<'_> {
    fn drop(&mut self) {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).retain(|x| x != self.0);
    }
}
/// Старые библиотеки Forge лежат то у Forge, то у Mojang: при ответе 404 пробуем соседа.
fn other(url: &str) -> Option<String> {
    const M: [&str; 2] = ["https://maven.minecraftforge.net/", "https://libraries.minecraft.net/"];
    [(M[0], M[1]), (M[1], M[0])].iter().find_map(|(a, b)| url.strip_prefix(a).map(|r| format!("{b}{r}")))
}
/// Антивирус держит свежий файл долю секунды, поэтому переименование повторяем.
fn settle(tmp: &Path, to: &Path) -> std::io::Result<()> {
    let mut k = 0;
    loop {
        match std::fs::rename(tmp, to) {
            Err(e) if k < 20 && matches!(e.raw_os_error(), Some(5 | 32 | 33)) => { k += 1; std::thread::sleep(std::time::Duration::from_millis(100)); }
            r => return r,
        }
    }
}

pub fn file(j: &Job, stop: &AtomicBool, on: &dyn Fn(u64)) -> Res<()> {
    let (_claim, waited) = Claim::take(&j.path, stop)?;
    if waited && j.ready() {
        return Ok(());
    }
    let (mut url, mut swapped) = (j.url.clone(), false);
    if let Some(d) = j.path.parent() {
        std::fs::create_dir_all(d).map_err(|e| disk(d, &e))?;
    }
    static N: AtomicUsize = AtomicUsize::new(0);
    let tmp = PathBuf::from(format!("{}.{}-{}.part", j.path.display(), std::process::id(), N.fetch_add(1, Relaxed)));
    let mut last = String::new();
    for k in 0..5u64 {
        if stop.load(Relaxed) {
            return Err(STOP.into());
        }
        let (mut h1, mut h5, mut n) = (sha1::Sha1::new(), sha2::Sha512::new(), 0u64);
        let mut fatal = false;
        let r = (|| {
            let mut f = std::fs::File::create(&tmp).map_err(|e| { fatal = true; disk(&tmp, &e) })?;
            let code = request("GET", &url, &[], &[], &mut |c, d| {
                if stop.load(Relaxed) {
                    return Err(STOP.into());
                }
                if c == 200 {
                    f.write_all(d).map_err(|e| { fatal = true; disk(&j.path, &e) })?;
                    h1.update(d);
                    if !j.sha512.is_empty() {
                        h5.update(d);
                    }
                    n += d.len() as u64;
                    on(d.len() as u64);
                }
                Ok(())
            })?;
            if code != 200 {
                let was = host(&url).to_string();
                match other(&url).filter(|_| code == 404 && !swapped) {
                    Some(o) => { url = o; swapped = true; }
                    None => fatal = code < 500 && code != 429,
                }
                return Err(format!("{was} ответил {code} на «{}»", j.path.file_name().unwrap_or_default().to_string_lossy()));
            }
            let bad = !j.sha1.is_empty() && !hex(&h1.finalize_reset()).eq_ignore_ascii_case(&j.sha1) || !j.sha512.is_empty() && !hex(&h5.finalize_reset()).eq_ignore_ascii_case(&j.sha512) || j.size > 0 && n != j.size;
            if bad {
                return Err(format!("«{}» скачался с ошибкой: не сошлась контрольная сумма", j.path.file_name().unwrap_or_default().to_string_lossy()));
            }
            drop(f);
            settle(&tmp, &j.path).map_err(|e| { fatal = true; disk(&j.path, &e) })
        })();
        match r {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
        let _ = std::fs::remove_file(&tmp);
        if fatal || last == STOP {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500 << k));
    }
    Err(last)
}

/// Скачивает недостающее в несколько потоков. `on(готово, всего)` в байтах или файлах, если размеры неизвестны.
pub fn all(jobs: Vec<Job>, stop: &AtomicBool, on: &(dyn Fn(f64, usize) + Sync)) -> Res<()> {
    let mut seen = std::collections::HashSet::new();
    let jobs: Vec<Job> = jobs.into_iter().filter(|j| seen.insert(j.path.clone()) && !j.ready()).collect();
    if jobs.is_empty() {
        return Ok(());
    }
    let weigh = |j: &Job| j.size.max(20_000);
    let total: u64 = jobs.iter().map(weigh).sum();
    let (next, done, left, err) = (AtomicUsize::new(0), AtomicU64::new(0), AtomicUsize::new(jobs.len()), Mutex::new(None::<String>));
    let dead = AtomicBool::new(false);
    std::thread::scope(|s| {
        for _ in 0..12.min(jobs.len()) {
            s.spawn(|| loop {
                let Some(j) = jobs.get(next.fetch_add(1, Relaxed)) else { return };
                if dead.load(Relaxed) || stop.load(Relaxed) {
                    return;
                }
                let mine = AtomicU64::new(0);
                let r = file(j, stop, &|n| {
                    let room = weigh(j).saturating_sub(mine.load(Relaxed)).min(n); // повторная попытка не должна дать больше ста процентов
                    mine.fetch_add(room, Relaxed);
                    let d = done.fetch_add(room, Relaxed) + room;
                    on(d as f64 / total as f64, left.load(Relaxed));
                });
                if let Err(e) = r {
                    dead.store(true, Relaxed);
                    err.lock().unwrap().get_or_insert(e);
                    return;
                }
                done.fetch_add(weigh(j) - mine.load(Relaxed), Relaxed);
                left.fetch_sub(1, Relaxed);
            });
        }
    });
    if stop.load(Relaxed) {
        return Err(STOP.into());
    }
    err.into_inner().unwrap().map_or(Ok(()), Err)
}
