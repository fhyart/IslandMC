//! Обновление самого лаунчера из выпусков на GitHub. Ставится только архив, у которого сошлась сумма SHA-256.
use crate::net::{self, disk, Job, Res};
use crate::{launch, store};
use serde_json::{json, Value};
use sha2::Digest;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

const API: &str = "https://api.github.com/repos/fhyart/IslandMC/releases/latest";
const FROM: &str = "https://github.com/fhyart/IslandMC/releases/download/";
const DLL: &str = "WebView2Loader.dll";

fn parts(v: &str) -> [u64; 3] {
    let mut o = [0; 3];
    for (k, x) in v.trim_start_matches('v').split(['.', '-', '+']).take(3).enumerate() {
        o[k] = x.parse().unwrap_or(0);
    }
    o
}
fn newer(a: &str, b: &str) -> bool {
    parts(a) > parts(b)
}
fn latest() -> Res<Value> {
    let (c, b) = net::send("GET", API, &[("Accept", "application/vnd.github+json")], &[])?;
    match c {
        200 => serde_json::from_slice(&b).map_err(|_| "GitHub прислал непонятный ответ".into()),
        403 | 429 => Err("GitHub просит подождать, попробуйте через час".into()),
        _ => Err(format!("GitHub ответил {c}")),
    }
}
fn asset(r: &Value) -> Option<&Value> {
    let n = format!("IslandMC-{}.zip", r["tag_name"].as_str()?.trim_start_matches('v'));
    r["assets"].as_array()?.iter().find(|a| a["name"] == n.as_str() && a["browser_download_url"].as_str().is_some_and(|u| u.starts_with(FROM)))
}
pub fn check() -> Res<Value> {
    let r = latest()?;
    let v = r["tag_name"].as_str().unwrap_or("").trim_start_matches('v');
    let a = asset(&r);
    Ok(json!({"ver": v, "newer": newer(v, env!("CARGO_PKG_VERSION")) && a.is_some(), "size": a.map_or(0, |a| a["size"].as_u64().unwrap_or(0)), "notes": r["body"].as_str().unwrap_or(""), "date": r["published_at"]}))
}
pub fn apply(stop: &AtomicBool, say: &(dyn Fn(f64, &str) + Sync)) -> Res<()> {
    if !launch::running().is_empty() {
        return Err("Сначала закройте игру".into());
    }
    let r = latest()?;
    let a = asset(&r).filter(|_| newer(r["tag_name"].as_str().unwrap_or(""), env!("CARGO_PKG_VERSION"))).ok_or("Новой версии нет")?;
    let want = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).ok_or("GitHub не сообщил контрольную сумму, обновление не ставлю")?;
    let f = store::root().join("cache").join(format!("{}.zip", store::new_id()));
    let res = (|| {
        net::all(vec![Job { url: a["browser_download_url"].as_str().unwrap_or("").into(), path: f.clone(), size: a["size"].as_u64().unwrap_or(0), ..Default::default() }], stop, &|p, _| say(p, "Скачиваю новую версию"))?;
        let b = std::fs::read(&f).map_err(|e| disk(&f, &e))?;
        if !net::hex(&sha2::Sha256::digest(&b)).eq_ignore_ascii_case(want) {
            return Err("Архив скачался с ошибкой: не сошлась контрольная сумма".into());
        }
        let exe = std::env::current_exe().map_err(|_| "Лаунчер не нашёл сам себя")?;
        swap(&f, &exe)
    })();
    let _ = std::fs::remove_file(&f);
    res
}
fn tail(p: &Path, x: &str) -> PathBuf {
    PathBuf::from(format!("{}.{x}", p.display()))
}
/// Работающую программу Windows не даёт перезаписать, но даёт переименовать: старая уходит в .old, новая встаёт на её место.
fn swap(zip: &Path, exe: &Path) -> Res<()> {
    let mut z = crate::meta::open_zip(zip)?;
    let mut put = vec![];
    for (name, to) in [("IslandMC.exe", exe.to_path_buf()), (DLL, exe.with_file_name(DLL))] {
        let mut b = vec![];
        z.by_name(name).map_err(|_| "В архиве нет программы")?.take(200 << 20).read_to_end(&mut b).map_err(|_| "Архив повреждён")?;
        if !b.starts_with(b"MZ") {
            return Err("В архиве не программа".into());
        }
        let n = tail(&to, "new");
        std::fs::write(&n, b).map_err(|e| disk(&n, &e))?;
        put.push((n, to));
    }
    let mut did: Vec<&PathBuf> = vec![];
    for (n, to) in &put {
        let old = tail(to, "old");
        let _ = std::fs::remove_file(&old);
        let r = std::fs::rename(to, &old).and_then(|_| std::fs::rename(n, to).inspect_err(|_| { let _ = std::fs::rename(&old, to); }));
        if let Err(e) = r {
            for d in did {
                let _ = std::fs::remove_file(d);
                let _ = std::fs::rename(tail(d, "old"), d);
            }
            put.iter().for_each(|x| { let _ = std::fs::remove_file(&x.0); });
            return Err(disk(to, &e));
        }
        did.push(to);
    }
    Ok(())
}
/// Убирает прежнюю версию после обновления.
pub fn clean() {
    let Ok(exe) = std::env::current_exe() else { return };
    let l = [tail(&exe, "old"), tail(&exe.with_file_name(DLL), "old")];
    for _ in 0..20 {
        if l.iter().filter(|p| p.exists() && std::fs::remove_file(p).is_err()).count() == 0 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn versions() {
        assert!(newer("v0.10.0", "0.9.9") && newer("1.0", "0.9.9") && !newer("0.2.0", "0.2.0") && !newer("", "0.1.0"));
    }
    #[test]
    fn swaps_or_leaves() {
        let d = std::env::temp_dir().join(format!("sun-upd-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (exe, dll) = (d.join("Мой.exe"), d.join(DLL));
        std::fs::write(&exe, "MZстарый").unwrap();
        std::fs::write(&dll, "MZстарый").unwrap();
        let pack = |n: &str, l: &[(&str, &str)]| {
            let p = d.join(n);
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            for (n, t) in l { z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap(); z.write_all(t.as_bytes()).unwrap() }
            z.finish().unwrap();
            p
        };
        assert!(swap(&pack("a.zip", &[("IslandMC.exe", "MZновый")]), &exe).is_err());
        assert!(swap(&pack("b.zip", &[("IslandMC.exe", "текст"), (DLL, "MZ")]), &exe).is_err());
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "MZстарый");
        swap(&pack("c.zip", &[("IslandMC.exe", "MZновый"), (DLL, "MZновый")]), &exe).unwrap();
        assert!(std::fs::read_to_string(&exe).unwrap() == "MZновый" && std::fs::read_to_string(&dll).unwrap() == "MZновый" && tail(&exe, "old").is_file());
        std::fs::remove_dir_all(d).unwrap();
    }
}
