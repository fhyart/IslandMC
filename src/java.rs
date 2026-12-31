//! Java: найти на компьютере, проверить, поставить свою.
use crate::net::{self, disk, Job, Res};
use crate::store::{dir, slurp, write_json};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::*;

fn keys(path: &str) -> Vec<String> {
    let mut v = vec![];
    unsafe {
        let mut h = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, &HSTRING::from(path), None, KEY_READ, &mut h) != ERROR_SUCCESS {
            return v;
        }
        for k in 0..64 {
            let mut b = [0u16; 256];
            let mut n = 256u32;
            if RegEnumKeyExW(h, k, Some(PWSTR(b.as_mut_ptr())), &mut n, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            v.push(format!("{path}\\{}", String::from_utf16_lossy(&b[..n as usize])));
        }
        let _ = RegCloseKey(h);
    }
    v
}
fn value(path: &str, name: &str) -> Option<String> {
    let mut b = [0u16; 600];
    let mut n = 1200u32;
    let r = unsafe { RegGetValueW(HKEY_LOCAL_MACHINE, &HSTRING::from(path), &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)) };
    (r == ERROR_SUCCESS).then(|| unsafe { PCWSTR(b.as_ptr()).to_string().ok() }).flatten()
}

/// Сведения из файла release рядом с Java: быстрее, чем запускать её.
fn about(home: &Path) -> Option<Value> {
    let exe = home.join("bin").join("javaw.exe");
    if !exe.is_file() {
        return None;
    }
    let r = crate::store::ini(&std::fs::read_to_string(home.join("release")).unwrap_or_default());
    let full = match r.get("JAVA_VERSION") { Some(v) => v.clone(), None => probe(&exe).ok()?.0 };
    let arch = r.get("OS_ARCH").map(String::as_str).unwrap_or("x86_64");
    Some(json!({"v": major(&full), "full": full, "name": r.get("IMPLEMENTOR").cloned().unwrap_or("Java".into()), "path": exe.to_string_lossy(), "x64": arch != "x86" && arch != "i586", "own": home.starts_with(dir("JavaDir"))}))
}
pub fn major(v: &str) -> u64 {
    let v = v.strip_prefix("1.").unwrap_or(v);
    v.split(|c: char| !c.is_ascii_digit()).next().and_then(|x| x.parse().ok()).unwrap_or(0)
}
/// java.exe рядом с javaw.exe. Вторая показывает свои ошибки окном и ждёт «ОК», первая пишет их текстом.
pub fn console(exe: &Path) -> PathBuf {
    let con = exe.with_file_name("java.exe");
    if con.is_file() { con } else { exe.to_path_buf() }
}
/// Запускает Java и спрашивает версию. Второе: весь её ответ.
pub fn probe(exe: &Path) -> Res<(String, String)> {
    let exe = console(exe);
    let o = std::process::Command::new(&exe).arg("-version").creation_flags(0x0800_0000).output().map_err(|e| disk(&exe, &e))?;
    let t = String::from_utf8_lossy(&o.stderr).into_owned() + &String::from_utf8_lossy(&o.stdout);
    let v = t.split('"').nth(1).unwrap_or("").to_string();
    if major(&v) == 0 { Err("Программа не ответила как Java".into()) } else { Ok((v, t.trim().to_string())) }
}

pub fn list() -> Vec<Value> {
    let mut homes: Vec<PathBuf> = vec![];
    let sub = |p: PathBuf| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect::<Vec<_>>();
    homes.extend(sub(dir("JavaDir")));
    for b in ["SOFTWARE\\JavaSoft\\JDK", "SOFTWARE\\JavaSoft\\JRE", "SOFTWARE\\JavaSoft\\Java Development Kit", "SOFTWARE\\JavaSoft\\Java Runtime Environment"] {
        homes.extend(keys(b).iter().filter_map(|k| value(k, "JavaHome")).map(PathBuf::from));
    }
    for b in ["SOFTWARE\\Eclipse Adoptium\\JDK", "SOFTWARE\\Eclipse Adoptium\\JRE", "SOFTWARE\\Microsoft\\JDK"] {
        homes.extend(keys(b).iter().filter_map(|k| value(&format!("{k}\\hotspot\\MSI"), "Path")).map(PathBuf::from));
    }
    if let Some(p) = std::env::var_os("ProgramFiles") {
        for n in ["Java", "Eclipse Adoptium", "Microsoft", "Zulu", "BellSoft", "Amazon Corretto"] {
            homes.extend(sub(Path::new(&p).join(n)));
        }
    }
    homes.extend(std::env::var_os("JAVA_HOME").map(PathBuf::from));
    let mut seen = HashMap::new();
    for h in homes {
        let k = std::fs::canonicalize(&h).unwrap_or(h.clone()).to_string_lossy().to_lowercase();
        if let std::collections::hash_map::Entry::Vacant(e) = seen.entry(k) {
            if let Some(a) = about(&h) {
                e.insert(a);
            }
        }
    }
    let mut v: Vec<Value> = seen.into_values().collect();
    v.sort_by_key(|j| (std::cmp::Reverse(j["v"].as_u64()), j["path"].as_str().map(str::to_string)));
    v
}

pub fn install(want: u64, stop: &AtomicBool, say: &(dyn Fn(f64, &str) + Sync)) -> Res<PathBuf> {
    static ONE: Mutex<()> = Mutex::new(());
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let home = dir("JavaDir").join(format!("temurin-{want}"));
    let exe = home.join("bin").join("javaw.exe");
    if exe.is_file() {
        return Ok(exe);
    }
    let text = format!("Скачиваю Java {want}");
    say(0.0, &text);
    let a = net::json(&format!("https://api.adoptium.net/v3/assets/latest/{want}/hotspot?os=windows&architecture=x64&image_type=jre&vendor=eclipse"))?;
    let p = &a[0]["binary"]["package"];
    let url = p["link"].as_str().ok_or_else(|| format!("Java {want} для Windows не нашлась"))?;
    let zip = dir("JavaDir").join(format!("temurin-{want}.zip"));
    net::all(vec![Job { url: url.into(), path: zip.clone(), size: p["size"].as_u64().unwrap_or(0), ..Default::default() }], stop, &|k, _| say(k * 0.9, &text))?;
    // Adoptium сообщает только SHA-256
    let sum = { use sha2::Digest; net::hex(&sha2::Sha256::digest(std::fs::read(&zip).map_err(|e| disk(&zip, &e))?)) };
    if p["checksum"].as_str().is_some_and(|c| !c.eq_ignore_ascii_case(&sum)) {
        let _ = std::fs::remove_file(&zip);
        return Err(format!("Java {want} скачалась с ошибкой, попробуйте ещё раз"));
    }
    say(0.92, &format!("Распаковываю Java {want}"));
    let tmp = dir("JavaDir").join(format!("temurin-{want}.tmp"));
    let _ = std::fs::remove_dir_all(&tmp);
    crate::pack::unzip(&mut crate::meta::open_zip(&zip)?, "", &tmp, stop)?;
    let inner = std::fs::read_dir(&tmp).into_iter().flatten().flatten().map(|e| e.path()).find(|d| d.join("bin").join("javaw.exe").is_file()).ok_or("В архиве Java нет самой Java")?;
    std::fs::rename(&inner, &home).map_err(|e| disk(&home, &e))?;
    let _ = std::fs::remove_dir_all(&tmp);
    let _ = std::fs::remove_file(&zip);
    probe(&exe)?;
    Ok(exe)
}

/// Подходящая Java для версии игры: своя, найденная на компьютере или скачанная.
pub fn pick(want: u64, stop: &AtomicBool, say: &(dyn Fn(f64, &str) + Sync)) -> Res<PathBuf> {
    let f = crate::store::root().join("java.json");
    let known = slurp(&f).unwrap_or_default();
    if let Some(p) = known[want.to_string()].as_str().map(PathBuf::from).filter(|p| p.is_file()) {
        return Ok(p);
    }
    // старым версиям новая Java не подходит; игре 1.17 годится Java 17
    let ok = |v: u64| v == want || want == 16 && v == 17;
    let l = list();
    let found = l.iter().filter(|j| j["x64"] == true && ok(j["v"].as_u64().unwrap_or(0))).max_by_key(|j| j["own"] == true).and_then(|j| j["path"].as_str()).map(PathBuf::from).filter(|p| probe(p).is_ok());
    let p = match found { Some(p) => p, None => install(if want == 16 { 17 } else { want }, stop, say)? };
    let mut k = if known.is_object() { known } else { json!({}) };
    k[want.to_string()] = json!(p.to_string_lossy());
    let _ = write_json(&f, &k);
    Ok(p)
}

#[cfg(test)]
mod tests {
    #[test]
    fn versions() {
        assert_eq!((super::major("1.8.0_402"), super::major("21.0.11"), super::major("25"), super::major("")), (8, 21, 25, 0));
    }
}
