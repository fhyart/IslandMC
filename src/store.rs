//! Данные на диске: настройки лаунчера и сборки. Раскладка как у MultiMC: instances\<папка>\.minecraft,
//! выключенный мод получает хвост .disabled. Рядом лежат instance.json (сборка) и mods.json (откуда что скачано).
use crate::nbt::{self, Tag};
use crate::net::{disk, Res};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub fn root() -> &'static Path {
    static R: OnceLock<PathBuf> = OnceLock::new();
    R.get_or_init(|| {
        if cfg!(test) {
            return std::env::temp_dir().join(format!("sun-test-{}", std::process::id()));
        }
        std::env::var_os("SUN_DATA").map(PathBuf::from).unwrap_or_else(|| std::env::current_exe().unwrap_or_default().with_file_name("data"))
    })
}
pub fn slurp(p: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}
pub fn write_json(p: &Path, v: &Value) -> Res<()> {
    write_safe(p, &serde_json::to_vec_pretty(v).unwrap_or_default())
}
/// Сначала рядом, потом подмена: обрыв на середине не испортит прежний файл.
pub fn write_safe(p: &Path, b: &[u8]) -> Res<()> {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| disk(d, &e))?;
    }
    let t = PathBuf::from(format!("{}.{}.new", p.display(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::write(&t, b).and_then(|_| std::fs::rename(&t, p)).map_err(|e| { let _ = std::fs::remove_file(&t); disk(p, &e) })
}

static CFG: Mutex<Value> = Mutex::new(Value::Null);
pub fn load() {
    let f = root().join("launcher.json");
    let v = slurp(&f).unwrap_or_else(|| {
        if f.exists() {
            let _ = std::fs::rename(&f, f.with_extension("bad.json")); // не затираем то, что не смогли прочитать
        }
        json!({})
    });
    *CFG.lock().unwrap() = v;
}
pub fn cfg() -> Value {
    CFG.lock().unwrap().clone()
}
pub fn set_cfg(v: Value) -> Res<()> {
    let mut g = CFG.lock().unwrap();
    if *g != v {
        write_json(&root().join("launcher.json"), &v)?;
        *g = v;
    }
    Ok(())
}
/// Подпись для окон Windows на языке интерфейса.
pub fn say(ru: &'static str, eng: &'static str) -> &'static str {
    if en() { eng } else { ru }
}
/// Язык интерфейса: выбранный или язык Windows.
pub fn en() -> bool {
    match settings()["Language"].as_str() {
        Some("ru") => false,
        Some("en") => true,
        _ => !matches!(unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff, 0x19 | 0x22 | 0x23 | 0x3f), // русский, украинский, белорусский, казахский
    }
}
pub fn settings() -> Value {
    CFG.lock().unwrap()["set"].clone()
}
/// Папка из настроек: относительная считается от папки данных.
pub fn dir(key: &str) -> PathBuf {
    let s = settings();
    let d = match key { "InstanceDir" => "instances", "CentralModsDir" => "mods", "IconsDir" => "icons", "SkinsDir" => "skins", _ => "java" };
    root().join(s[key].as_str().map(str::trim).filter(|x| !x.is_empty()).unwrap_or(d))
}

/// Имя файла без путей: ничего, что вывело бы за пределы папки.
pub fn leaf(s: &str) -> Res<&str> {
    let ok = !s.is_empty() && !s.contains(['/', '\\', ':', '\0', '*', '?', '"', '<', '>', '|']) && s.trim_matches(['.', ' ']) != "" && !s.ends_with(['.', ' ']);
    if ok { Ok(s) } else { Err(format!("Недопустимое имя файла: {s}")) }
}
pub fn tidy(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { ' ' } else { c }).take(80).collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ").trim_matches(['.', ' ']).to_string();
    let up = t.split('.').next().unwrap_or("").to_uppercase();
    let dev = matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL") || up.len() == 4 && (up.starts_with("COM") || up.starts_with("LPT"));
    if t.is_empty() { "Сборка".into() } else if dev { format!("_{t}") } else { t }
}
pub fn free(base: &Path, name: &str) -> PathBuf {
    let n = tidy(name);
    (1..).map(|k| base.join(if k == 1 { n.clone() } else { format!("{n} {k}") })).find(|p| !p.exists()).unwrap()
}
pub fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    format!("b{:012x}", std::hash::RandomState::new().build_hasher().finish() >> 16)
}
pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
fn mtime(p: &Path) -> i64 {
    p.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
}

#[derive(Clone, Debug)]
pub struct Inst {
    pub dir: PathBuf,
    pub meta: Value,
}
impl Inst {
    pub fn id(&self) -> &str {
        self.meta["id"].as_str().unwrap_or("")
    }
    pub fn str(&self, k: &str) -> &str {
        self.meta[k].as_str().unwrap_or("")
    }
    /// Папка игры. MultiMC называл её и так, и так.
    pub fn game(&self) -> PathBuf {
        let old = self.dir.join("minecraft");
        if old.is_dir() { old } else { self.dir.join(".minecraft") }
    }
    pub fn folder(&self, kind: &str, world: &str) -> Res<PathBuf> {
        let g = self.game();
        Ok(match kind {
            "mod" => g.join("mods"),
            "resourcepack" => g.join(if g.join("texturepacks").is_dir() && !g.join("resourcepacks").is_dir() { "texturepacks" } else { "resourcepacks" }),
            "shader" => g.join("shaderpacks"),
            "datapack" => g.join("saves").join(leaf(world)?).join("datapacks"),
            _ => return Err(format!("Неизвестный вид файлов: {kind}")),
        })
    }
}

static LOCK: Mutex<()> = Mutex::new(());
fn read_inst(d: &Path) -> Option<Inst> {
    let f = d.join("instance.json");
    if let Some(meta) = slurp(&f).filter(|m| m["id"].is_string()) {
        return Some(Inst { dir: d.into(), meta });
    }
    if f.exists() {
        return None; // битое описание не трогаем
    }
    // папка из MultiMC или Prism: добавляем рядом своё описание, их файлы не меняем
    let meta = from_mmc(d)?;
    write_json(&f, &meta).ok()?;
    Some(Inst { dir: d.into(), meta })
}
pub fn list() -> Vec<Inst> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut v: Vec<Inst> = std::fs::read_dir(dir("InstanceDir")).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).filter_map(|e| read_inst(&e.path())).collect();
    // папку скопировали руками: у копии будет свой номер
    let mut seen = std::collections::HashSet::new();
    for i in &mut v {
        if !seen.insert(i.id().to_string()) {
            i.meta["id"] = json!(new_id());
            let _ = write_json(&i.dir.join("instance.json"), &i.meta);
        }
    }
    v
}
pub fn find(id: &str) -> Res<Inst> {
    list().into_iter().find(|i| i.id() == id).ok_or_else(|| "Папка этой сборки пропала с диска".into())
}
pub fn update(id: &str, f: impl FnOnce(&mut Value)) -> Res<()> {
    let i = find(id)?;
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let p = i.dir.join("instance.json");
    let mut m = slurp(&p).unwrap_or(i.meta);
    let was = m.clone();
    f(&mut m);
    if m != was { write_json(&p, &m) } else { Ok(()) }
}
pub fn create(mut meta: Value) -> Res<Inst> {
    let base = dir("InstanceDir");
    std::fs::create_dir_all(&base).map_err(|e| disk(&base, &e))?;
    let d = free(&base, meta["name"].as_str().unwrap_or(""));
    std::fs::create_dir_all(d.join(".minecraft")).map_err(|e| disk(&d, &e))?;
    meta["id"] = json!(new_id());
    write_json(&d.join("instance.json"), &meta)?;
    Ok(Inst { dir: d, meta })
}

pub fn ini(s: &str) -> HashMap<String, String> {
    s.lines().filter_map(|l| l.split_once('=')).map(|(a, b)| (a.trim().to_string(), b.trim().trim_matches('"').to_string())).collect()
}
/// Описание сборки MultiMC и Prism: mmc-pack.json и instance.cfg.
pub fn from_mmc(d: &Path) -> Option<Value> {
    let pack = slurp(&d.join("mmc-pack.json"))?;
    let cfg = ini(&std::fs::read_to_string(d.join("instance.cfg")).unwrap_or_default());
    let comp = |u: &str| pack["components"].as_array()?.iter().find(|c| c["uid"] == u).and_then(|c| c["version"].as_str().or(c["cachedVersion"].as_str())).map(str::to_string);
    let (loader, lver) = [("fabric", "net.fabricmc.fabric-loader"), ("quilt", "org.quiltmc.quilt-loader"), ("neoforge", "net.neoforged"), ("forge", "net.minecraftforge")].iter().find_map(|(n, u)| Some((*n, comp(u)?))).unwrap_or(("", String::new()));
    let num = |k: &str| cfg.get(k).and_then(|x| x.parse::<i64>().ok()).unwrap_or(0);
    let name = cfg.get("name").filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| d.file_name().unwrap_or_default().to_string_lossy().into());
    Some(json!({"id": new_id(), "name": name, "ver": comp("net.minecraft")?, "loader": loader, "lver": lver, "group": "", "icon": "grass", "last": num("lastLaunchTime"), "time": num("totalTimePlayed"), "fav": false, "notes": cfg.get("notes").map(|n| n.replace("\\n", "\n")).unwrap_or_default(), "own": {}, "set": {}}))
}

// ---------- содержимое ----------
pub const OFF: &str = ".disabled";
pub fn sources(i: &Inst) -> Map<String, Value> {
    slurp(&i.dir.join("mods.json")).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}
pub fn set_sources(i: &Inst, f: impl FnOnce(&mut Map<String, Value>)) -> Res<()> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut m = sources(i);
    f(&mut m);
    write_json(&i.dir.join("mods.json"), &Value::Object(m))
}
pub fn src_key(i: &Inst, folder: &Path, file: &str) -> String {
    let d = folder.strip_prefix(i.game()).unwrap_or(folder).to_string_lossy().replace('\\', "/");
    format!("{d}/{}", file.trim_end_matches(OFF))
}

/// Название и версия из самого мода.
fn jar_info(p: &Path) -> Option<(String, String)> {
    let mut z = crate::meta::open_zip(p).ok()?;
    let mut text = |n: &str| { let mut b = vec![]; z.by_name(n).ok()?.take(1 << 20).read_to_end(&mut b).ok()?; Some(String::from_utf8_lossy(&b).into_owned()) };
    let pair = |n: &Value, v: &Value| Some((n.as_str()?.to_string(), v.as_str().filter(|v| !v.contains("${")).unwrap_or("").to_string()));
    if let Some(v) = text("fabric.mod.json").and_then(|t| serde_json::from_str::<Value>(&t.replace(['\n', '\r', '\t'], " ")).ok()) {
        return pair(if v["name"].is_string() { &v["name"] } else { &v["id"] }, &v["version"]);
    }
    if let Some(v) = text("quilt.mod.json").and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        let q = &v["quilt_loader"];
        return pair(if q["metadata"]["name"].is_string() { &q["metadata"]["name"] } else { &q["id"] }, &q["version"]);
    }
    for f in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
        if let Some(t) = text(f) {
            let part = t.split("[[mods]]").nth(1)?;
            let g = |k: &str| part.lines().map(str::trim).filter(|l| l.starts_with(k)).find_map(|l| l.split_once('=')).map(|(_, v)| v.split('#').next().unwrap_or("").trim().trim_matches(['"', '\'']).to_string());
            let mut v = g("version").unwrap_or_default();
            if v.contains("${") {
                v = text("META-INF/MANIFEST.MF").and_then(|m| m.lines().find_map(|l| l.strip_prefix("Implementation-Version: ").map(|x| x.trim().to_string()))).unwrap_or_default();
            }
            return Some((g("displayName")?, v));
        }
    }
    let v: Value = serde_json::from_str(&text("mcmod.info")?.replace(['\n', '\r', '\t'], " ")).ok()?;
    let m = if v.is_array() { &v[0] } else { &v["modList"][0] };
    pair(&m["name"], &m["version"])
}
fn info(p: &Path) -> Option<(String, String)> {
    type Known = HashMap<(PathBuf, u64, i64), Option<(String, String)>>;
    static C: Mutex<Option<Known>> = Mutex::new(None);
    let k = (p.to_path_buf(), p.metadata().ok()?.len(), mtime(p));
    if let Some(r) = C.lock().unwrap().get_or_insert_default().get(&k) {
        return r.clone();
    }
    let r = jar_info(p);
    C.lock().unwrap().get_or_insert_default().insert(k, r.clone());
    r
}
fn content(i: &Inst, src: &Map<String, Value>, kind: &str, world: &str) -> Vec<Value> {
    let Ok(d) = i.folder(kind, world) else { return vec![] };
    let mut v: Vec<Value> = std::fs::read_dir(&d).into_iter().flatten().flatten().filter_map(|e| {
        let file = e.file_name().to_string_lossy().into_owned();
        let base = file.trim_end_matches(OFF);
        let low = base.to_lowercase();
        let fit = if e.path().is_dir() { kind != "mod" && !low.starts_with('.') } else if kind == "mod" { low.ends_with(".jar") || low.ends_with(".litemod") || low.ends_with(".zip") } else { low.ends_with(".zip") };
        if !fit {
            return None;
        }
        let s = &src.get(&src_key(i, &d, &file)).cloned().unwrap_or_default();
        let own = if s["name"].is_string() || kind != "mod" { None } else { info(&e.path()) };
        let stem = base.rsplit_once('.').filter(|_| !e.path().is_dir()).map_or(base, |x| x.0);
        let (n, ver) = own.unwrap_or((stem.to_string(), String::new()));
        Some(json!({"file": file, "name": s["name"].as_str().unwrap_or(&n), "ver": s["ver"].as_str().unwrap_or(&ver), "p": s["p"], "vid": s["vid"], "on": base == file, "world": world}))
    }).collect();
    v.sort_by_key(|x| x["name"].as_str().unwrap_or("").to_lowercase());
    v
}
fn world(p: &Path) -> Option<Value> {
    let f = p.join("level.dat");
    let raw = std::fs::read(&f).ok()?;
    let t = nbt::read(&raw).unwrap_or(Tag::Map(vec![]));
    let empty = Tag::Map(vec![]);
    let d = t.at("Data").unwrap_or(&empty);
    let hard = d.at("hardcore").or_else(|| d.at("difficulty_settings").and_then(|x| x.at("hardcore"))).is_some_and(|x| x.num() == 1);
    let mode = match d.at("GameType").map(Tag::num) { _ if hard => "Хардкор", Some(1) => "Творчество", Some(2) => "Приключение", Some(3) => "Наблюдатель", _ => "Выживание" };
    let dir = p.file_name()?.to_string_lossy().into_owned();
    Some(json!({"dir": dir, "name": d.at("LevelName").map(Tag::text).filter(|n| !n.trim().is_empty()).unwrap_or(dir.clone()), "mode": mode, "last": d.at("LastPlayed").map(Tag::num).filter(|x| *x > 0).unwrap_or_else(|| mtime(&f))}))
}
fn servers_tag(i: &Inst) -> Vec<Tag> {
    let t = std::fs::read(i.game().join("servers.dat")).ok().and_then(|b| nbt::read(&b));
    match t.as_ref().and_then(|t| t.at("servers")) { Some(Tag::List(_, l)) => l.clone(), _ => vec![] }
}
pub fn set_servers(i: &Inst, l: &[Value]) -> Res<()> {
    let old = servers_tag(i);
    let v = l.iter().map(|s| {
        // значок и прочее, чего лаунчер не показывает, остаётся от прежней записи
        let mut t = s["k"].as_u64().and_then(|k| old.get(k as usize).cloned()).unwrap_or(Tag::Map(vec![]));
        t.set("name", nbt::s(s["name"].as_str().unwrap_or("")));
        t.set("ip", nbt::s(s["addr"].as_str().unwrap_or("").trim()));
        match s["rp"].as_str() {
            Some("всегда ставить") => t.set("acceptTextures", Tag::Byte(1)),
            Some("не ставить") => t.set("acceptTextures", Tag::Byte(0)),
            _ => t.drop_key("acceptTextures"),
        }
        t
    }).collect();
    write_safe(&i.game().join("servers.dat"), &nbt::write(&Tag::Map(vec![(b"servers".to_vec(), Tag::List(10, v))]), false))
}
fn files(d: &Path, ext: &[&str]) -> Vec<Value> {
    let mut v: Vec<(i64, Value)> = std::fs::read_dir(d).into_iter().flatten().flatten().filter(|e| e.path().is_file()).filter_map(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        let low = n.to_lowercase();
        ext.iter().any(|x| low.ends_with(x)).then(|| { let t = mtime(&e.path()); (t, json!({"file": n, "time": t, "size": e.metadata().map_or(0, |m| m.len())})) })
    }).collect();
    v.sort_by_key(|x| -x.0);
    v.into_iter().take(500).map(|x| x.1).collect()
}
pub fn scan(i: &Inst) -> Value {
    let g = i.game();
    let src = sources(i);
    let mut m = i.meta.clone();
    m["dir"] = json!(i.dir.to_string_lossy());
    let mut w: Vec<Value> = std::fs::read_dir(g.join("saves")).into_iter().flatten().flatten().filter_map(|e| world(&e.path())).collect();
    w.sort_by_key(|x| -x["last"].as_i64().unwrap_or(0));
    m["datapack"] = json!(w.iter().flat_map(|x| content(i, &src, "datapack", x["dir"].as_str().unwrap_or(""))).collect::<Vec<_>>());
    m["worlds"] = json!(w);
    for k in ["mod", "resourcepack", "shader"] {
        m[k] = json!(content(i, &src, k, ""));
    }
    m["servers"] = json!(servers_tag(i).iter().enumerate().map(|(k, t)| json!({"k": k, "name": t.at("name").map(Tag::text).unwrap_or_default(), "addr": t.at("ip").map(Tag::text).unwrap_or_default(), "rp": match t.at("acceptTextures").map(Tag::num) { Some(0) => "не ставить", Some(_) => "всегда ставить", None => "спросить" }})).collect::<Vec<_>>());
    m["shots"] = json!(files(&g.join("screenshots"), &[".png", ".jpg"]));
    let tag = |v: Vec<Value>, d: &str| v.into_iter().map(|mut x| { x["dir"] = json!(d); x }).collect::<Vec<_>>();
    m["logs"] = json!([tag(files(&g.join("crash-reports"), &[".txt"]), "crash-reports"), tag(files(&g.join("logs"), &[".log", ".log.gz", ".txt"]), "logs")].concat());
    m["jars"] = json!(files(&i.dir.join("jarmods"), &[".jar", ".zip"]));
    m["undo"] = crate::undo::last(i);
    m["ownjar"] = json!(i.dir.join("custom.jar").is_file());
    m
}

pub fn copy_dir(a: &Path, b: &Path, skip: &dyn Fn(&Path) -> bool) -> Res<()> {
    std::fs::create_dir_all(b).map_err(|e| disk(b, &e))?;
    for e in std::fs::read_dir(a).map_err(|e| disk(a, &e))?.flatten() {
        let (p, to) = (e.path(), b.join(e.file_name()));
        // чужие ссылки на папки не разворачиваем
        if skip(&p) || e.file_type().is_ok_and(|t| t.is_symlink()) {
            continue;
        }
        if p.is_dir() {
            copy_dir(&p, &to, skip)?;
        } else {
            std::fs::copy(&p, &to).map_err(|x| disk(&p, &x))?;
        }
    }
    Ok(())
}
/// Копия мира получает и новое имя внутри игры, иначе в списке будут два одинаковых.
pub fn rename_world(p: &Path, name: &str) {
    let f = p.join("level.dat");
    if let Some(mut t) = std::fs::read(&f).ok().and_then(|b| nbt::read(&b)) {
        if let Some(d) = t.at_mut("Data") {
            d.set("LevelName", nbt::s(name));
            let _ = write_safe(&f, &nbt::write(&t, true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn safe_names() {
        assert!(leaf("../a").is_err() && leaf("a:b").is_err() && leaf("..").is_err() && leaf("Мод 1.2.jar").is_ok());
        assert_eq!(tidy(" Моя: сборка?. "), "Моя сборка");
        assert_eq!((tidy("..."), tidy("con")), ("Сборка".into(), "_con".into()));
    }
}
