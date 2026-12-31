//! Файлы, которые перетащили в окно: понять, что это, и положить на место.
use crate::net::{disk, Res};
use crate::store::{self, Inst};
use crate::{meta, pack, win};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

/// Странице достаются номера, а не пути: положить можно только то, что человек сам принёс.
static HELD: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);

fn kind(p: &Path) -> (&'static str, Vec<&'static str>) {
    let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    if p.is_dir() {
        let has = |n: &str| p.join(n).exists();
        return (if has("level.dat") { "world" } else if has("shaders") { "shader" } else if has("pack.mcmeta") { if has("data") && !has("assets") { "datapack" } else { "resourcepack" } } else { "" }, vec![]);
    }
    match ext.as_str() {
        "mrpack" => return ("pack", vec![]),
        "png" | "jpg" | "jpeg" | "webp" => return ("image", vec![]),
        "litemod" => return ("mod", vec![]),
        "jar" | "zip" => {}
        _ => return ("", vec![]),
    }
    let Ok(z) = meta::open_zip(p) else { return ("", vec![]) };
    let n: Vec<String> = z.file_names().map(|n| n.replace('\\', "/")).collect();
    let has = |x: &str| n.iter().any(|y| y == x);
    let l: Vec<&str> = [("fabric.mod.json", "fabric"), ("quilt.mod.json", "quilt"), ("META-INF/neoforge.mods.toml", "neoforge"), ("META-INF/mods.toml", "forge"), ("mcmod.info", "forge")].iter().filter(|x| has(x.0)).map(|x| x.1).collect();
    if ext == "jar" || !l.is_empty() {
        return ("mod", l);
    }
    let any = |f: &dyn Fn(&str) -> bool| n.iter().any(|y| f(y));
    let k = if has("modrinth.index.json") || has("manifest.json") && has("modlist.html") || any(&|y| y == "mmc-pack.json" || y.ends_with("/mmc-pack.json") && y.matches('/').count() == 1) { "pack" }
        else if any(&|y| y == "level.dat" || y.ends_with("/level.dat")) { "world" }
        else if any(&|y| y.starts_with("shaders/") || y.split('/').nth(1) == Some("shaders")) { "shader" }
        else if has("pack.mcmeta") && any(&|y| y.starts_with("data/")) && !any(&|y| y.starts_with("assets/")) { "datapack" }
        else if has("pack.mcmeta") || has("pack.txt") { "resourcepack" }
        else { "" };
    (k, l)
}
pub fn look(l: Vec<PathBuf>) -> Value {
    let v: Vec<Value> = l.iter().take(200).enumerate().map(|(n, p)| { let (k, ld) = kind(p); json!({"n": n, "name": p.file_name().unwrap_or_default().to_string_lossy(), "kind": k, "loaders": ld}) }).collect();
    *HELD.lock().unwrap() = l;
    json!(v)
}
pub fn held(n: &Value) -> Res<PathBuf> {
    HELD.lock().unwrap().get(n.as_u64().unwrap_or(u64::MAX) as usize).cloned().filter(|p| p.exists()).ok_or_else(|| "Файл пропал, перетащите его снова".into())
}
/// Мир из архива: папка с level.dat, как бы глубоко она ни лежала.
pub fn world(i: &Inst, p: &Path) -> Res<()> {
    let saves = i.game().join("saves");
    if p.is_dir() {
        return store::copy_dir(p, &store::free(&saves, &p.file_name().unwrap_or_default().to_string_lossy()), &|x| x.ends_with("session.lock"));
    }
    let mut z = meta::open_zip(p)?;
    let at = z.file_names().map(|n| n.replace('\\', "/")).filter(|n| n == "level.dat" || n.ends_with("/level.dat")).min_by_key(String::len).ok_or_else(|| format!("В «{}» нет мира Minecraft", p.file_name().unwrap_or_default().to_string_lossy()))?;
    let pre = at.trim_end_matches("level.dat");
    let name = pre.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| p.file_stem().unwrap_or_default().to_string_lossy().into());
    pack::unzip(&mut z, pre, &store::free(&saves, &name), &AtomicBool::new(false)).map(|_| ())
}
pub fn put(i: &Inst, n: &Value, to: &str) -> Res<()> {
    let p = held(n)?;
    let (k, _) = kind(&p);
    match k {
        "world" => return world(i, &p),
        "mod" | "resourcepack" | "shader" | "datapack" => {}
        _ => return Err("Такой файл в сборку не ставится".into()),
    }
    let d = i.folder(k, to)?;
    std::fs::create_dir_all(&d).map_err(|e| disk(&d, &e))?;
    let f = d.join(p.file_name().unwrap_or_default());
    if f == p {
        return Ok(());
    }
    win::recycle(&f)?;
    if p.is_dir() { store::copy_dir(&p, &f, &|_| false) } else { std::fs::copy(&p, &f).map(|_| ()).map_err(|e| disk(&p, &e)) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    #[test]
    fn kinds() {
        let d = std::env::temp_dir().join(format!("sun-drop-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let k = |n: &str, l: &[&str]| {
            let p = d.join(n);
            let mut z = zip::ZipWriter::new(std::fs::File::create(&p).unwrap());
            for x in l { z.start_file(*x, zip::write::SimpleFileOptions::default()).unwrap(); z.write_all(b"x").unwrap() }
            z.finish().unwrap();
            kind(&p)
        };
        assert_eq!(k("a.jar", &["fabric.mod.json", "META-INF/mods.toml"]), ("mod", vec!["fabric", "forge"]));
        for (n, l, w) in [("w.zip", vec!["Мир/level.dat"], "world"), ("s.zip", vec!["shaders/final.fsh"], "shader"), ("s2.zip", vec!["Pack/shaders/final.fsh"], "shader"), ("d.zip", vec!["pack.mcmeta", "data/x.json"], "datapack"), ("r.zip", vec!["pack.mcmeta", "assets/minecraft/shaders/a.fsh"], "resourcepack"), ("p.zip", vec!["Сборка/mmc-pack.json"], "pack"), ("m.zip", vec!["modrinth.index.json"], "pack"), ("x.zip", vec!["readme.txt"], "")] {
            assert_eq!(k(n, &l).0, w, "{n}");
        }
        std::fs::write(d.join("x.txt"), "x").unwrap();
        assert_eq!(kind(&d.join("x.txt")).0, "");
        std::fs::remove_dir_all(d).unwrap();
    }
}
