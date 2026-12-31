//! Копии миров: backups\<мир>\<дата>_<повод>.zip в папке сборки. Мир, который не менялся с прошлой копии, второй раз не пишем.
use crate::net::{disk, Res, STOP};
use crate::store::{leaf, settings, Inst};
use crate::{meta, pack, win};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::SystemTime;
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

fn base(i: &Inst) -> PathBuf {
    i.dir.join("backups")
}
fn millis(t: SystemTime) -> i64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
fn stamp() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}
fn free_space(p: &Path) -> u64 {
    let mut n = 0u64;
    unsafe { let _ = GetDiskFreeSpaceExW(&HSTRING::from(p.as_os_str()), Some(&mut n), None, None); }
    n
}
/// Копии одного мира, новые первыми.
fn of(i: &Inst, world: &str) -> Vec<(PathBuf, SystemTime, u64)> {
    let mut v: Vec<_> = std::fs::read_dir(base(i).join(world)).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "zip")).filter_map(|e| { let m = e.metadata().ok()?; Some((e.path(), m.modified().ok()?, m.len())) }).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(b.0.cmp(&a.0)));
    v
}
fn why(p: &Path) -> String {
    p.file_stem().unwrap_or_default().to_string_lossy().rsplit('_').next().unwrap_or("").to_string()
}

/// Делает копию мира. `false`: мир не менялся, копия уже есть.
pub fn make(i: &Inst, world: &str, reason: &str, stop: &AtomicBool) -> Res<bool> {
    let from = i.game().join("saves").join(leaf(world)?);
    if !from.join("level.dat").is_file() {
        return Err(format!("Мир «{world}» не найден"));
    }
    let (mut size, mut newest) = (0u64, SystemTime::UNIX_EPOCH);
    pack::walk(&from, &mut |p| {
        if !p.ends_with("session.lock") {
            if let Ok(m) = p.metadata() {
                size += m.len();
                newest = newest.max(m.modified().unwrap_or(newest));
            }
        }
        Ok(())
    })?;
    if reason != "hand" && of(i, world).first().is_some_and(|x| x.1 >= newest) {
        return Ok(false);
    }
    let d = base(i).join(world);
    std::fs::create_dir_all(&d).map_err(|e| disk(&d, &e))?;
    if free_space(&d) < size + (1 << 30) {
        return Err("для копии мало места на диске".into());
    }
    let name = stamp();
    let to = (1..).map(|k| d.join(if k == 1 { format!("{name}_{reason}.zip") } else { format!("{name} {k}_{reason}.zip") })).find(|p| !p.exists()).unwrap();
    let part = to.with_extension("part");
    let r = (|| {
        let bad = |_| "Архив не записался".to_string();
        let f = std::fs::File::create(&part).map_err(|e| disk(&part, &e))?;
        let mut z = zip::ZipWriter::new(std::io::BufWriter::new(f));
        let opt = zip::write::SimpleFileOptions::default().large_file(true);
        pack::walk(&from, &mut |p| {
            if stop.load(Relaxed) {
                return Err(STOP.into());
            }
            if p.ends_with("session.lock") {
                return Ok(());
            }
            // карта мира уже сжата самой игрой, второй раз жать её незачем
            let how = if p.extension().is_some_and(|x| x == "mca") { zip::CompressionMethod::Stored } else { zip::CompressionMethod::Deflated };
            let rel = p.strip_prefix(&from).unwrap_or(p).to_string_lossy().replace('\\', "/");
            z.start_file(format!("{world}/{rel}"), opt.compression_method(how)).map_err(bad)?;
            std::io::copy(&mut std::fs::File::open(p).map_err(|e| disk(p, &e))?, &mut z).map(|_| ()).map_err(|e| disk(p, &e))
        })?;
        z.finish().map_err(bad)?.into_inner().map_err(|_| "Архив не записался")?.sync_all().map_err(|e| disk(&to, &e))?;
        std::fs::rename(&part, &to).map_err(|e| disk(&to, &e))
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r?;
    // свои автоматические копии подчищаем, сделанные человеком не трогаем
    let keep = settings()["BackupKeep"].as_u64().unwrap_or(3).max(1) as usize;
    for x in of(i, world).into_iter().filter(|x| why(&x.0) != "hand").skip(keep) {
        let _ = std::fs::remove_file(x.0);
    }
    Ok(true)
}
/// Копии всех миров сборки. Неудача не мешает игре, о ней только говорим.
pub fn all(i: &Inst, reason: &str, stop: &AtomicBool, warn: &dyn Fn(&str)) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(i.game().join("saves")).into_iter().flatten().flatten().filter(|e| e.path().join("level.dat").is_file()) {
        let w = e.file_name().to_string_lossy().into_owned();
        match make(i, &w, reason, stop) {
            Ok(true) => n += 1,
            Err(x) if x != STOP => warn(&format!("Копия мира «{w}» не сделана: {x}")),
            _ => {}
        }
    }
    n
}
pub fn list(i: &Inst) -> Vec<Value> {
    let mut v: Vec<Value> = std::fs::read_dir(base(i)).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).flat_map(|e| {
        let w = e.file_name().to_string_lossy().into_owned();
        of(i, &w).into_iter().map(|(p, t, n)| json!({"world": w, "file": p.file_name().unwrap_or_default().to_string_lossy(), "time": millis(t), "size": n, "why": why(&p)})).collect::<Vec<_>>()
    }).collect();
    v.sort_by_key(|x| -x["time"].as_i64().unwrap_or(0));
    v
}
fn zip_of(i: &Inst, world: &str, file: &str) -> Res<PathBuf> {
    Ok(base(i).join(leaf(world)?).join(leaf(file)?))
}
pub fn del(i: &Inst, world: &str, file: &str) -> Res<()> {
    win::recycle(&zip_of(i, world, file)?)
}
/// Возвращает мир из копии. Сначала распаковка рядом, потом копия нынешнего мира и только затем подмена.
pub fn back(i: &Inst, world: &str, file: &str, stop: &AtomicBool) -> Res<()> {
    let mut z = meta::open_zip(&zip_of(i, world, file)?)?;
    let to = i.game().join("saves").join(leaf(world)?);
    let id = crate::store::new_id();
    let tmp = base(i).join(format!(".{id}"));
    let clean = |e: String| { let _ = std::fs::remove_dir_all(&tmp); e };
    pack::unzip(&mut z, &format!("{world}/"), &tmp, stop).map_err(clean)?;
    if !tmp.join("level.dat").is_file() {
        return Err(clean("В копии нет мира".into()));
    }
    if to.exists() {
        make(i, world, "restore", stop).map_err(clean)?;
        let old = to.with_file_name(format!("{world}.{id}"));
        std::fs::rename(&to, &old).map_err(|e| clean(disk(&to, &e)))?;
        if let Err(e) = std::fs::rename(&tmp, &to) {
            let _ = std::fs::rename(&old, &to);
            return Err(clean(disk(&to, &e)));
        }
        return win::recycle(&old);
    }
    let _ = std::fs::create_dir_all(i.game().join("saves"));
    std::fs::rename(&tmp, &to).map_err(|e| clean(disk(&to, &e)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_and_back() {
        let d = std::env::temp_dir().join(format!("sun-bak-{}", std::process::id()));
        let i = Inst { dir: d.clone(), meta: json!({"id": "x"}) };
        let w = i.game().join("saves").join("Мой мир");
        std::fs::create_dir_all(w.join("region")).unwrap();
        for (n, t) in [("level.dat", "один"), ("region/r.0.0.mca", "карта"), ("session.lock", "x")] { std::fs::write(w.join(n), t).unwrap() }
        let no = AtomicBool::new(false);
        assert!(make(&i, "Мой мир", "launch", &no).unwrap());
        assert!(!make(&i, "Мой мир", "launch", &no).unwrap(), "неизменный мир копируется зря");
        assert!(make(&i, "Мой мир", "hand", &no).unwrap());
        for k in 0..5 {
            std::thread::sleep(std::time::Duration::from_millis(30));
            std::fs::write(w.join("level.dat"), format!("ещё {k}")).unwrap();
            assert!(make(&i, "Мой мир", "launch", &no).unwrap());
        }
        let l = list(&i);
        assert_eq!((l.iter().filter(|x| x["why"] == "launch").count(), l.iter().filter(|x| x["why"] == "hand").count()), (3, 1), "{l:?}");
        // остались три последние, а не любые три
        let text = |x: &Value| { let mut s = String::new(); std::io::Read::read_to_string(&mut meta::open_zip(&zip_of(&i, "Мой мир", x["file"].as_str().unwrap()).unwrap()).unwrap().by_name("Мой мир/level.dat").unwrap(), &mut s).unwrap(); s };
        assert_eq!(l.iter().filter(|x| x["why"] == "launch").map(text).collect::<Vec<_>>(), ["ещё 4", "ещё 3", "ещё 2"]);
        std::fs::remove_dir_all(&w).unwrap();
        let hand = l.iter().find(|x| x["why"] == "hand").unwrap()["file"].as_str().unwrap().to_string();
        back(&i, "Мой мир", &hand, &no).unwrap();
        assert_eq!(std::fs::read_to_string(w.join("level.dat")).unwrap(), "один");
        assert!(w.join("region/r.0.0.mca").is_file() && !w.join("session.lock").exists());
        assert!(back(&i, "..", &hand, &no).is_err() && back(&i, "Мой мир", "../x.zip", &no).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }
}
