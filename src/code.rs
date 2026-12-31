//! Код сборки: версия, загрузчик и номера файлов на Modrinth в одной строке. Друг вставляет её и получает то же самое.
use crate::net::{self, Job, Res};
use crate::store::{self, leaf, Inst, OFF};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::sync::atomic::AtomicBool;

const HEAD: &str = "ISLAND1.";
const KINDS: [(&str, &str); 3] = [("m", "mod"), ("r", "resourcepack"), ("s", "shader")];
const API: &str = "https://api.modrinth.com/v2";

/// Код и список файлов, которые в него не попали: их нет на Modrinth.
pub fn make(i: &Inst) -> Res<Value> {
    let src = store::sources(i);
    let mut o = json!({"n": i.str("name"), "v": i.str("ver"), "l": i.str("loader"), "x": i.str("lver"), "i": if i.str("icon").len() < 20 { i.str("icon") } else { "grass" }});
    let (mut left, mut n) = (vec![], 0);
    for (k, kind) in KINDS {
        let (mut on, mut off) = (String::new(), String::new());
        let d = i.folder(kind, "")?;
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let f = e.file_name().to_string_lossy().into_owned();
            let base = f.trim_end_matches(OFF).to_lowercase();
            if !(base.ends_with(".jar") || base.ends_with(".zip") || base.ends_with(".litemod") || e.path().is_dir() && kind != "mod") {
                continue;
            }
            match src.get(&store::src_key(i, &d, &f)).and_then(|s| s["vid"].as_str()).filter(|v| v.len() == 8) {
                Some(v) => { n += 1; if f.ends_with(OFF) { &mut off } else { &mut on }.push_str(v) }
                None => left.push(f),
            }
        }
        o[k] = json!([on, off]);
    }
    let mut z = flate2::write::DeflateEncoder::new(vec![], flate2::Compression::best());
    z.write_all(o.to_string().as_bytes()).map_err(|_| "Код не собрался")?;
    Ok(json!({"code": format!("{HEAD}{}", URL_SAFE_NO_PAD.encode(z.finish().map_err(|_| "Код не собрался")?)), "n": n, "left": left}))
}
/// Разбирает код. Вокруг может быть любой текст, например сообщение из чата.
pub fn read(t: &str) -> Res<Value> {
    let bad = "Это не код сборки IslandMC";
    let t = &t[t.find(HEAD).ok_or(bad)? + HEAD.len()..];
    let ok = |c: &char| c.is_ascii_alphanumeric() || "-_".contains(*c);
    let open = |s: String| -> Option<Value> {
        let mut o = vec![];
        flate2::read::DeflateDecoder::new(&URL_SAFE_NO_PAD.decode(s).ok()?[..]).take(1 << 20).read_to_end(&mut o).ok()?;
        serde_json::from_slice(&o).ok()
    };
    // длинный код чат мог перенести на новую строку, поэтому вторая попытка склеивает куски
    let v = open(t.chars().take_while(ok).collect()).or_else(|| open(t.chars().filter(|c| !c.is_whitespace()).take_while(ok).collect())).ok_or("Код скопирован не целиком")?;
    crate::meta::plain(v["v"].as_str().unwrap_or(""))?;
    let loader = v["l"].as_str().unwrap_or("");
    if !matches!(loader, "" | "fabric" | "quilt" | "forge" | "neoforge") {
        return Err(bad.into());
    }
    let lver = v["x"].as_str().unwrap_or("");
    if !lver.is_empty() {
        crate::meta::plain(lver)?;
    }
    let mut f = vec![];
    for (k, kind) in KINDS {
        for (n, on) in [(0, true), (1, false)] {
            let s = v[k][n].as_str().unwrap_or("");
            if !s.bytes().all(|b| b.is_ascii_alphanumeric()) || s.len() % 8 != 0 {
                return Err(bad.into());
            }
            f.extend(s.as_bytes().chunks(8).map(|c| json!([kind, String::from_utf8_lossy(c), on])));
        }
    }
    if f.len() > 2000 {
        return Err(bad.into());
    }
    Ok(json!({"name": v["n"].as_str().unwrap_or("").chars().take(80).collect::<String>(), "ver": v["v"], "loader": loader, "lver": lver, "icon": v["i"].as_str().filter(|i| i.len() < 20).unwrap_or("grass"), "files": f}))
}
fn many(what: &str, ids: &[String]) -> Res<Vec<Value>> {
    let mut o = vec![];
    for c in ids.chunks(80) {
        let q = crate::auth::enc(&json!(c).to_string());
        o.extend(net::json(&format!("{API}/{what}?ids={q}"))?.as_array().cloned().unwrap_or_default());
    }
    Ok(o)
}
/// Создаёт сборку по коду. Файлы берутся только с Modrinth и сверяются по контрольным суммам.
pub fn put(t: &str, name: &str, stop: &AtomicBool, say: &(dyn Fn(f64, &str) + Sync)) -> Res<Inst> {
    let c = read(t)?;
    say(0.01, "Спрашиваю Modrinth");
    let f = c["files"].as_array().cloned().unwrap_or_default();
    let ids: Vec<String> = f.iter().filter_map(|x| x[1].as_str().map(String::from)).collect();
    let vs = many("versions", &ids)?;
    let mut ps: Vec<String> = vs.iter().filter_map(|v| v["project_id"].as_str().map(String::from)).collect();
    ps.sort();
    ps.dedup();
    let names = many("projects", &ps)?;
    let n = if name.trim().is_empty() { c["name"].as_str().unwrap_or("") } else { name.trim() };
    let i = store::create(json!({"name": if n.is_empty() { "Сборка" } else { n }, "ver": c["ver"], "loader": c["loader"], "lver": c["lver"], "group": "", "icon": c["icon"], "last": 0, "time": 0, "fav": false, "notes": "", "own": {}, "set": {}}))?;
    let r = (|| {
        let (mut jobs, mut src) = (vec![], vec![]);
        for x in &f {
            let v = vs.iter().find(|v| v["id"] == x[1]).ok_or_else(|| format!("Файл {} больше не лежит на Modrinth", x[1].as_str().unwrap_or("")))?;
            let l = v["files"].as_array().into_iter().flatten();
            let g = l.clone().find(|g| g["primary"] == true).or(l.clone().next()).ok_or("У версии нет файла")?;
            let s = |k: &Value| k.as_str().unwrap_or("").to_string();
            let (u, file) = (s(&g["url"]), s(&g["filename"]));
            if net::host(&u) != "cdn.modrinth.com" {
                return Err(format!("«{file}» лежит не на Modrinth"));
            }
            let d = i.folder(x[0].as_str().unwrap_or(""), "")?;
            let disk = if x[2] == true { leaf(&file)?.to_string() } else { format!("{}{OFF}", leaf(&file)?) };
            let (h1, h5, size) = (s(&g["hashes"]["sha1"]), s(&g["hashes"]["sha512"]), g["size"].as_u64().unwrap_or(0));
            src.push((store::src_key(&i, &d, &file), json!({"p": v["project_id"], "vid": v["id"], "name": names.iter().find(|p| p["id"] == v["project_id"]).map(|p| p["title"].clone()), "ver": v["version_number"], "url": u, "sha1": h1, "sha512": h5, "size": size})));
            jobs.push(Job { url: u, path: d.join(disk), sha1: h1, sha512: h5, size });
        }
        let n = jobs.len();
        net::all(jobs, stop, &|k, left| say(0.05 + k * 0.95, &format!("Скачиваю файлы, {} из {n}", n - left.min(n))))?;
        store::set_sources(&i, |m| m.extend(src))
    })();
    if let Err(e) = r {
        let _ = std::fs::remove_dir_all(&i.dir); // папку создали только что, чужого в ней нет
        return Err(e);
    }
    Ok(i)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round() {
        let d = std::env::temp_dir().join(format!("sun-code-{}", std::process::id()));
        let i = Inst { dir: d.clone(), meta: json!({"id": "x", "name": "Зимовка", "ver": "1.21.1", "loader": "fabric", "lver": "0.16.9", "icon": "snow"}) };
        std::fs::create_dir_all(i.game().join("mods")).unwrap();
        for f in ["a.jar", "b.jar.disabled", "свой.jar"] { std::fs::write(i.game().join("mods").join(f), "x").unwrap() }
        store::set_sources(&i, |m| { m.insert("mods/a.jar".into(), json!({"vid": "AAAAaaaa"})); m.insert("mods/b.jar".into(), json!({"vid": "BBBBbbbb"})); }).unwrap();
        let c = make(&i).unwrap();
        assert!(c["n"] == 2 && c["left"] == json!(["свой.jar"]), "{c}");
        let t = c["code"].as_str().unwrap();
        let v = read(&format!("держи код:\n{}\n{} ставь", &t[..20], &t[20..])).unwrap();
        assert_eq!(v, read(&format!("code {t} enjoy")).unwrap());
        assert_eq!(v, json!({"name": "Зимовка", "ver": "1.21.1", "loader": "fabric", "lver": "0.16.9", "icon": "snow", "files": [["mod", "AAAAaaaa", true], ["mod", "BBBBbbbb", false]]}));
        assert!(read("привет").is_err() && read(&t[..30]).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }
}
