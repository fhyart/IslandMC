//! Сборки архивом: модпаки Modrinth, MultiMC и Prism. Чтение и запись.
use crate::meta::open_zip;
use crate::net::{self, disk, Job, Res};
use crate::store::{self, Inst, OFF};
use serde_json::{json, Value};
use std::io::{Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;

const HOSTS: [&str; 4] = ["cdn.modrinth.com", "github.com", "raw.githubusercontent.com", "gitlab.com"];

/// Путь из чужого архива: только внутрь папки игры.
fn within(base: &Path, rel: &str) -> Res<PathBuf> {
    let rel = rel.replace('\\', "/");
    let p = Path::new(&rel);
    if rel.contains(':') || rel.is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)) {
        return Err(format!("В архиве опасный путь: {rel}"));
    }
    Ok(base.join(p))
}
pub fn unzip<R: Read + Seek>(z: &mut zip::ZipArchive<R>, from: &str, to: &Path, stop: &AtomicBool) -> Res<usize> {
    let mut n = 0;
    for k in 0..z.len() {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(net::STOP.into());
        }
        let mut e = z.by_index(k).map_err(|_| "Архив повреждён")?;
        let name = e.name().replace('\\', "/");
        let Some(rel) = name.strip_prefix(from).map(str::to_string).filter(|r| !r.is_empty()) else { continue };
        let p = within(to, &rel)?;
        if e.is_dir() {
            std::fs::create_dir_all(&p).map_err(|x| disk(&p, &x))?;
            continue;
        }
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|x| disk(d, &x))?;
        }
        let mut f = std::fs::File::create(&p).map_err(|x| disk(&p, &x))?;
        std::io::copy(&mut e, &mut f).map_err(|x| disk(&p, &x))?;
        n += 1;
    }
    Ok(n)
}
fn text<R: Read + Seek>(z: &mut zip::ZipArchive<R>, n: &str) -> Option<String> {
    let mut b = vec![];
    z.by_name(n).ok()?.take(64 << 20).read_to_end(&mut b).ok()?;
    Some(String::from_utf8_lossy(&b).into_owned())
}
fn blank(name: &str, icon: &str) -> Value {
    json!({"name": name, "ver": "", "loader": "", "lver": "", "group": "", "icon": icon, "last": 0, "time": 0, "fav": false, "notes": "", "own": {}, "set": {}})
}

/// Разбирает архив и создаёт сборку. Если что-то не вышло, недоделанная папка убирается.
pub fn import(p: &Path, name: &str, icon: &str, src: &Value, stop: &AtomicBool, say: &(dyn Fn(f64, &str) + Sync)) -> Res<Inst> {
    let mut z = open_zip(p)?;
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let made = |m: Value| store::create(m);
    let undo = |i: Inst, r: Res<()>| match r {
        Ok(()) => Ok(i),
        Err(e) => { let _ = std::fs::remove_dir_all(&i.dir); Err(e) } // папку создали только что, чужого в ней нет
    };
    if let Some(ix) = text(&mut z, "modrinth.index.json") {
        let ix: Value = serde_json::from_str(&ix).map_err(|_| "Описание модпака повреждено")?;
        let d = &ix["dependencies"];
        let mut m = blank(if name.is_empty() { ix["name"].as_str().unwrap_or(&stem) } else { name }, icon);
        m["ver"] = json!(d["minecraft"].as_str().ok_or("В модпаке не указана версия игры")?);
        if let Some((k, v)) = [("fabric", "fabric-loader"), ("quilt", "quilt-loader"), ("neoforge", "neoforge"), ("forge", "forge")].iter().find_map(|(a, b)| Some((*a, d[*b].as_str()?))) {
            m["loader"] = json!(k);
            m["lver"] = json!(v);
        }
        if src.is_object() {
            m["pack"] = src.clone();
        }
        let i = made(m)?;
        let r = (|| {
            let g = i.game();
            let mut jobs = vec![];
            let mut from = vec![];
            for f in ix["files"].as_array().into_iter().flatten().filter(|f| f["env"]["client"] != "unsupported") {
                let rel = f["path"].as_str().unwrap_or("");
                let url = f["downloads"].as_array().into_iter().flatten().filter_map(Value::as_str).find(|u| u.starts_with("https://") && HOSTS.contains(&net::host(u))).ok_or_else(|| format!("Для «{rel}» нет разрешённой ссылки"))?;
                let (h1, h5, size) = (f["hashes"]["sha1"].as_str().unwrap_or(""), f["hashes"]["sha512"].as_str().unwrap_or(""), f["fileSize"].as_u64().unwrap_or(0));
                jobs.push(Job { url: url.into(), path: within(&g, rel)?, sha1: h1.into(), sha512: h5.into(), size });
                // адрес Modrinth сам говорит, какой это проект и версия: /data/<проект>/versions/<версия>/
                let q: Vec<&str> = url.split('/').collect();
                let mut s = json!({"url": url, "sha1": h1, "sha512": h5, "size": size});
                if net::host(url) == "cdn.modrinth.com" && q.len() > 6 {
                    s["p"] = json!(q[4]);
                    s["vid"] = json!(q[6]);
                }
                from.push((rel.replace('\\', "/"), s));
            }
            let n = jobs.len();
            net::all(jobs, stop, &|k, left| say(k * 0.9, &format!("Скачиваю файлы модпака, {} из {n}", n - left.min(n))))?;
            say(0.92, "Раскладываю настройки");
            unzip(&mut z, "overrides/", &g, stop)?;
            unzip(&mut z, "client-overrides/", &g, stop)?;
            store::set_sources(&i, |m| m.extend(from))
        })();
        return undo(i, r);
    }
    let names: Vec<String> = z.file_names().map(|n| n.replace('\\', "/")).collect();
    if let Some(at) = names.iter().find(|n| *n == "mmc-pack.json" || n.ends_with("/mmc-pack.json") && n.matches('/').count() == 1) {
        let pre = at.trim_end_matches("mmc-pack.json").to_string();
        let i = made(blank(&stem, icon))?;
        let r = (|| {
            say(0.2, "Распаковываю сборку");
            let _ = std::fs::remove_dir(i.dir.join(".minecraft")); // пустая, в архиве своя
            unzip(&mut z, &pre, &i.dir, stop)?;
            let mut m = store::from_mmc(&i.dir).ok_or("В архиве нет версии игры")?;
            m["id"] = i.meta["id"].clone();
            m["icon"] = json!(icon);
            if !name.is_empty() {
                m["name"] = json!(name);
            }
            store::write_json(&i.dir.join("instance.json"), &m)
        })();
        let i = undo(i, r)?;
        return store::find(i.id());
    }
    if names.iter().any(|n| n == "manifest.json") {
        return Err("Это модпак CurseForge: его моды раздаёт только CurseForge по своему ключу. Подойдут архивы .mrpack, MultiMC и Prism".into());
    }
    Err("В архиве не нашлось сборки. Подойдут .mrpack, MultiMC и Prism".into())
}

pub fn walk(d: &Path, f: &mut dyn FnMut(&Path) -> Res<()>) -> Res<()> {
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        if e.file_type().is_ok_and(|t| t.is_symlink()) {
            continue;
        }
        if e.path().is_dir() { walk(&e.path(), f)? } else { f(&e.path())? }
    }
    Ok(())
}
/// Экспорт. В .mrpack скачанное с Modrinth идёт ссылками, остальное файлами.
pub fn export(i: &Inst, to: &Path, mr: bool, o: &Value, lver: &str) -> Res<()> {
    let g = i.game();
    let on = |k: &str| o[k] != false;
    let take = |rel: &str| {
        let top = rel.split('/').next().unwrap_or("");
        match top {
            "mods" => on("mods"),
            "config" | "defaultconfigs" | "kubejs" | "scripts" | "options.txt" | "servers.dat" => on("config"),
            "resourcepacks" | "texturepacks" | "shaderpacks" => on("rp"),
            "saves" => o["worlds"] == true,
            _ => false, // журналы, кэши и прочее в архив не нужны
        }
    };
    let src = store::sources(i);
    let part = PathBuf::from(format!("{}.part", to.display()));
    let f = std::fs::File::create(&part).map_err(|e| disk(to, &e))?;
    let mut z = zip::ZipWriter::new(std::io::BufWriter::new(f));
    let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).large_file(true);
    let bad = |_| "Архив не записался".to_string();
    let r = (|| {
        let mut links = vec![];
        let pre = if mr { "overrides" } else { ".minecraft" };
        walk(&g, &mut |p| {
            let rel = p.strip_prefix(&g).unwrap_or(p).to_string_lossy().replace('\\', "/");
            if !take(&rel) || rel.ends_with("session.lock") {
                return Ok(());
            }
            let s = &src.get(rel.trim_end_matches(OFF)).cloned().unwrap_or_default();
            if mr && s["url"].as_str().is_some_and(|u| HOSTS.contains(&net::host(u))) && s["sha1"].as_str().is_some_and(|x| !x.is_empty()) && s["sha512"].as_str().is_some_and(|x| !x.is_empty()) {
                if !rel.ends_with(OFF) {
                    links.push(json!({"path": rel, "hashes": {"sha1": s["sha1"], "sha512": s["sha512"]}, "downloads": [s["url"]], "fileSize": s["size"]}));
                }
                return Ok(());
            }
            z.start_file(format!("{pre}/{rel}"), opt).map_err(bad)?;
            std::io::copy(&mut std::fs::File::open(p).map_err(|e| disk(p, &e))?, &mut z).map(|_| ()).map_err(|e| disk(p, &e))
        })?;
        let notes = if on("notes") { i.str("notes") } else { "" };
        let loader = i.str("loader");
        let mut add = |n: &str, t: String| { z.start_file(n, opt).map_err(bad)?; z.write_all(t.as_bytes()).map_err(|e| disk(to, &e)) };
        if mr {
            let mut d = json!({"minecraft": i.str("ver")});
            if !loader.is_empty() {
                d[if matches!(loader, "fabric" | "quilt") { format!("{loader}-loader") } else { loader.to_string() }] = json!(lver);
            }
            add("modrinth.index.json", json!({"formatVersion": 1, "game": "minecraft", "versionId": "1", "name": i.str("name"), "summary": notes, "files": links, "dependencies": d}).to_string())?;
        } else {
            let uid = match loader { "fabric" => "net.fabricmc.fabric-loader", "quilt" => "org.quiltmc.quilt-loader", "forge" => "net.minecraftforge", "neoforge" => "net.neoforged", _ => "" };
            let mut c = vec![json!({"uid": "net.minecraft", "version": i.str("ver"), "important": true})];
            if matches!(loader, "fabric" | "quilt") {
                c.push(json!({"uid": "net.fabricmc.intermediary", "version": i.str("ver")}));
            }
            if !uid.is_empty() {
                c.push(json!({"uid": uid, "version": lver}));
            }
            add("mmc-pack.json", json!({"formatVersion": 1, "components": c}).to_string())?;
            add("instance.cfg", format!("InstanceType=OneSix\nname={}\nnotes={}\niconKey=default\n", i.str("name").replace(['\n', '\r'], " "), notes.replace('\r', "").replace('\n', "\\n")))?;
        }
        z.finish().map_err(bad)?.flush().map_err(|e| disk(to, &e))
    })();
    let r = r.and_then(|_| std::fs::rename(&part, to).map_err(|e| disk(to, &e)));
    if r.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stays_inside() {
        let b = Path::new("C:\\g");
        assert!(within(b, "mods/a.jar").is_ok());
        for x in ["../x", "a/../../x", "/etc", "C:/x", "\\\\srv\\x", "mods\\..\\..\\x", ""] {
            assert!(within(b, x).is_err(), "{x}");
        }
    }
    #[test]
    fn export_and_back() {
        let base = store::root();
        let mut m = blank("Туда и обратно", "grass");
        (m["ver"], m["loader"], m["lver"], m["notes"]) = (json!("1.21.1"), json!("fabric"), json!("0.16.0"), json!("раз\nдва"));
        let i = store::create(m).unwrap();
        for (p, t) in [("mods/a.jar", "мод"), ("mods/b.jar.disabled", "выключен"), ("config/x/y.toml", "k=1"), ("saves/W/level.dat", "мир"), ("logs/latest.log", "лишнее")] {
            let f = i.game().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, t).unwrap();
        }
        for (mr, name) in [(false, "x.zip"), (true, "x.mrpack")] {
            let f = base.join(name);
            export(&i, &f, mr, &json!({"worlds": !mr}), "0.16.0").unwrap();
            let n = import(&f, "", "stone", &Value::Null, &AtomicBool::new(false), &|_, _| {}).unwrap();
            assert_eq!((n.str("ver"), n.str("loader"), n.str("lver")), ("1.21.1", "fabric", "0.16.0"), "{name}");
            let g = n.game();
            assert!(g.join("mods/b.jar.disabled").is_file() && g.join("config/x/y.toml").is_file() && !g.join("logs").exists() && g.join("saves/W/level.dat").is_file() != mr, "{name}");
            assert!(mr || n.str("notes") == "раз\nдва" && n.str("name") == "Туда и обратно");
        }
        assert_eq!(store::list().len(), 3);
        std::fs::remove_dir_all(base).unwrap();
    }
}