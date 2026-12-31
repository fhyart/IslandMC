//! Версии игры и загрузчики: из чего собрать запуск. Forge и NeoForge ставятся их же установщиком, шаг за шагом.
use crate::net::{self, disk, Job, Res};
use crate::store::{root, slurp, write_json};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

pub fn libs() -> PathBuf {
    root().join("libraries")
}
fn vdir(id: &str) -> PathBuf {
    root().join("versions").join(id)
}
fn vfile(id: &str) -> PathBuf {
    vdir(id).join(format!("{id}.json"))
}
/// Имя версии попадает в путь, поэтому лишнее не пропускаем.
pub fn plain(s: &str) -> Res<&str> {
    let ok = !s.is_empty() && s.len() < 100 && !s.contains("..") && s.chars().all(|c| c.is_ascii_alphanumeric() || " ._-+".contains(c));
    if ok { Ok(s) } else { Err(format!("Странное имя версии: {s}")) }
}

pub fn manifest() -> Res<Value> {
    static M: Mutex<Option<Value>> = Mutex::new(None);
    if let Some(m) = &*M.lock().unwrap() {
        return Ok(m.clone());
    }
    let f = root().join("versions").join("manifest.json");
    let m = match net::json("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json") {
        Ok(m) => { let _ = write_json(&f, &m); m }
        Err(e) => return slurp(&f).ok_or(e), // без сети годится прошлый список, но не запоминаем его
    };
    *M.lock().unwrap() = Some(m.clone());
    Ok(m)
}

pub fn vanilla(ver: &str) -> Res<Value> {
    let f = vfile(plain(ver)?);
    if let Some(v) = slurp(&f).filter(|v| v["id"] == ver) {
        return Ok(v);
    }
    let m = manifest()?;
    let u = m["versions"].as_array().and_then(|l| l.iter().find(|v| v["id"] == ver)).and_then(|v| v["url"].as_str()).ok_or_else(|| format!("Minecraft {ver} нет в списке Mojang"))?;
    let v = net::json(u)?;
    write_json(&f, &v)?;
    Ok(v)
}

pub fn client_jar(ver: &str) -> PathBuf {
    vdir(ver).join(format!("{ver}.jar"))
}
pub fn client_job(v: &Value, ver: &str) -> Job {
    let d = &v["downloads"]["client"];
    Job { url: d["url"].as_str().unwrap_or("").into(), path: client_jar(ver), sha1: d["sha1"].as_str().unwrap_or("").into(), size: d["size"].as_u64().unwrap_or(0), ..Default::default() }
}

/// group:artifact:version[:classifier][@ext] → путь внутри папки библиотек.
pub fn maven(n: &str) -> Option<String> {
    let (n, ext) = n.split_once('@').unwrap_or((n, "jar"));
    let p: Vec<&str> = n.split(':').collect();
    if p.len() < 3 || p.iter().any(|x| x.is_empty() || x.contains(['/', '\\']) || x.contains("..")) {
        return None;
    }
    let c = p.get(3).map(|c| format!("-{c}")).unwrap_or_default();
    Some(format!("{}/{}/{}/{}-{}{c}.{ext}", p[0].replace('.', "/"), p[1], p[2], p[1], p[2]))
}
fn inside(base: &Path, rel: &str) -> Res<PathBuf> {
    let r = Path::new(rel);
    if r.components().all(|c| matches!(c, std::path::Component::Normal(_))) && !rel.contains(':') { Ok(base.join(r)) } else { Err(format!("Опасный путь в описании: {rel}")) }
}

/// Правила описания: подходит ли запись этой Windows и этому способу запуска.
pub fn allowed(rules: &Value, feat: &[&str]) -> bool {
    let Some(l) = rules.as_array() else { return true };
    let mut ok = l.is_empty();
    for r in l {
        let os = &r["os"];
        let fit = os["name"].as_str().is_none_or(|n| n == "windows")
            && os["arch"].as_str().is_none_or(|a| matches!(a, "x86_64" | "amd64"))
            && os["version"].as_str().is_none_or(|v| v.contains("10"))
            && r["features"].as_object().is_none_or(|f| f.iter().all(|(k, v)| feat.contains(&k.as_str()) == v.as_bool().unwrap_or(true)));
        if fit {
            ok = r["action"] == "allow";
        }
    }
    ok
}

#[derive(Debug)]
pub struct Lib {
    pub job: Job,
    pub native: bool,
}
/// Библиотеки описания. Одинаковые берём один раз: первой идёт запись загрузчика.
pub fn libraries(v: &Value) -> Res<Vec<Lib>> {
    listed(v, false)
}
/// `all`: вместе с разными версиями одной библиотеки. Шагам установщика нужны именно свои.
fn listed(v: &Value, all: bool) -> Res<Vec<Lib>> {
    let mut out: Vec<Lib> = vec![];
    let mut seen = std::collections::HashSet::new();
    for l in v["libraries"].as_array().into_iter().flatten() {
        let name = l["name"].as_str().unwrap_or("");
        if !allowed(&l["rules"], &[]) || l["clientreq"] == false {
            continue;
        }
        let p: Vec<&str> = name.split('@').next().unwrap_or("").split(':').collect();
        let art = &l["downloads"]["artifact"];
        let job = |d: &Value, n: &str| -> Res<Job> {
            let path = d["path"].as_str().map(str::to_string).or_else(|| maven(n)).ok_or_else(|| format!("Непонятная библиотека {n}"))?;
            let url = d["url"].as_str().map(str::to_string).unwrap_or_else(|| {
                let b = l["url"].as_str().unwrap_or("https://libraries.minecraft.net/").replace("http://", "https://");
                format!("{}/{path}", b.trim_end_matches('/'))
            });
            Ok(Job { url, path: inside(&libs(), &path)?, sha1: d["sha1"].as_str().or(l["sha1"].as_str()).unwrap_or("").into(), size: d["size"].as_u64().unwrap_or(0), ..Default::default() })
        };
        let key = if all { name.to_string() } else { format!("{}:{}:{}", p.first().unwrap_or(&""), p.get(1).unwrap_or(&""), p.get(3).unwrap_or(&"")) };
        let nat = l["natives"]["windows"].as_str().map(|c| c.replace("${arch}", "64"));
        // у старых версий рядом с обычной лежит ещё и запись только с библиотеками Windows
        if (nat.is_none() || art.is_object()) && seen.insert(key.clone()) {
            out.push(Lib { job: job(art, name)?, native: false });
        }
        if let Some(c) = nat.filter(|_| seen.insert(key + "!")) {
            out.push(Lib { job: job(&l["downloads"]["classifiers"][&c], &format!("{name}:{c}"))?, native: true });
        }
    }
    Ok(out)
}

/// Накладывает описание загрузчика на описание игры.
pub fn merge(base: &Value, over: &Value) -> Value {
    let mut r = base.clone();
    for k in ["mainClass", "minecraftArguments", "logging", "type"] {
        if !over[k].is_null() && !(k == "logging" && over[k].as_object().is_some_and(|o| o.is_empty())) {
            r[k] = over[k].clone();
        }
    }
    let cat = |a: &Value, b: &Value| Value::Array(a.as_array().into_iter().chain(b.as_array()).flatten().cloned().collect());
    r["libraries"] = cat(&over["libraries"], &base["libraries"]);
    if over["minecraftArguments"].is_null() {
        for k in ["game", "jvm"] {
            if !over["arguments"][k].is_null() {
                r["arguments"][k] = cat(&base["arguments"][k], &over["arguments"][k]);
            }
        }
    }
    r
}

// ---------- загрузчики ----------
pub fn forge_list(ver: &str) -> Res<Value> {
    let m = net::json("https://files.minecraftforge.net/net/minecraftforge/forge/maven-metadata.json")?;
    let pre = format!("{ver}-");
    let l: Vec<String> = m[ver].as_array().into_iter().flatten().rev().filter_map(|x| x.as_str()?.strip_prefix(&pre)).map(|x| x.trim_end_matches(&format!("-{ver}")).to_string()).collect();
    let p = net::json("https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json").unwrap_or_default();
    Ok(json!({"list": l, "best": p["promos"][format!("{ver}-recommended")]}))
}
fn first_loader(url: &str) -> Res<String> {
    let l = net::json(url)?;
    let l = l.as_array().ok_or("Список загрузчика пуст")?;
    let v = |x: &Value| x["loader"]["version"].as_str().unwrap_or("").to_string();
    l.iter().find(|x| !v(x).contains("beta") && !v(x).contains("pre")).or(l.first()).map(v).ok_or_else(|| "Для этой версии игры загрузчика ещё нет".into())
}

pub struct Need<'a> {
    pub ver: &'a str,
    pub loader: &'a str,
    pub lver: &'a str,
    pub stop: &'a AtomicBool,
    pub say: &'a (dyn Fn(f64, &str) + Sync),
    pub java: &'a dyn Fn(u64) -> Res<PathBuf>,
}

/// Полное описание запуска. Второе значение: версия загрузчика, если её пришлось выбрать здесь.
pub fn resolve(n: &Need) -> Res<(Value, String)> {
    let base = vanilla(n.ver)?;
    if n.loader.is_empty() {
        return Ok((base, String::new()));
    }
    let fab = |api: &str, n: &Need| -> Res<(Value, String)> {
        let at = format!("{api}/versions/loader/{}", n.ver);
        let l = if n.lver.is_empty() { first_loader(&at)? } else { plain(n.lver)?.to_string() };
        let f = vfile(&format!("{}-{l}-{}", n.loader, n.ver));
        let p = match slurp(&f) {
            Some(p) => p,
            None => { let p = net::json(&format!("{at}/{l}/profile/json"))?; write_json(&f, &p)?; p }
        };
        Ok((p, l))
    };
    let (over, l) = match n.loader {
        "fabric" => fab("https://meta.fabricmc.net/v2", n)?,
        "quilt" => fab("https://meta.quiltmc.org/v3", n)?,
        "forge" | "neoforge" => installer(n, &base)?,
        x => return Err(format!("Загрузчик {x} пока не поддерживается")),
    };
    Ok((merge(&base, &over), l))
}

fn unzip_one(z: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<Vec<u8>> {
    let mut b = vec![];
    z.by_name(name).ok()?.take(256 << 20).read_to_end(&mut b).ok()?;
    Some(b)
}
pub fn open_zip(p: &Path) -> Res<zip::ZipArchive<std::fs::File>> {
    let f = std::fs::File::open(p).map_err(|e| disk(p, &e))?;
    zip::ZipArchive::new(f).map_err(|_| format!("«{}» не открывается как архив", p.file_name().unwrap_or_default().to_string_lossy()))
}
fn put(p: &Path, b: &[u8]) -> Res<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| disk(d, &e))?;
    }
    std::fs::write(p, b).map_err(|e| disk(p, &e))
}

fn installer(n: &Need, base: &Value) -> Res<(Value, String)> {
    static ONE: Mutex<()> = Mutex::new(()); // две сборки не должны ставить одно и то же одновременно
    let _g = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let lver = if !n.lver.is_empty() {
        plain(n.lver)?.to_string()
    } else if n.loader == "forge" {
        let l = forge_list(n.ver)?;
        l["best"].as_str().or(l["list"][0].as_str()).ok_or_else(|| format!("Forge для {} нет", n.ver))?.to_string()
    } else {
        return Err("Выберите версию NeoForge в разделе «Версия»".into());
    };
    let id = format!("{}-{}-{lver}", n.loader, n.ver);
    let f = vfile(&id);
    if let Some(v) = slurp(&f) {
        return Ok((v, lver));
    }
    (n.say)(0.0, "Скачиваю установщик загрузчика");
    let url = if n.loader == "forge" {
        let m = net::json("https://files.minecraftforge.net/net/minecraftforge/forge/maven-metadata.json")?;
        let k = format!("{}-{lver}", n.ver);
        let full = m[n.ver].as_array().into_iter().flatten().filter_map(Value::as_str).find(|x| *x == k || x.strip_prefix(&k).is_some_and(|r| r.starts_with('-'))).ok_or_else(|| format!("Forge {lver} для {} не найден", n.ver))?.to_string();
        format!("https://maven.minecraftforge.net/net/minecraftforge/forge/{full}/forge-{full}-installer.jar")
    } else {
        format!("https://maven.neoforged.net/releases/net/neoforged/neoforge/{lver}/neoforge-{lver}-installer.jar")
    };
    let jar = vdir(&id).join("installer.jar");
    let sum = net::get(&format!("{url}.sha1")).ok().map(|b| String::from_utf8_lossy(&b).trim().to_string()).filter(|s| s.len() == 40).unwrap_or_default();
    net::all(vec![Job { url, path: jar.clone(), sha1: sum, ..Default::default() }], n.stop, &|p, _| (n.say)(p * 0.2, "Скачиваю установщик загрузчика"))?;
    let mut z = open_zip(&jar)?;
    let prof: Value = unzip_one(&mut z, "install_profile.json").and_then(|b| serde_json::from_slice(&b).ok()).ok_or("В установщике нет описания, эта версия Forge слишком старая")?;

    // старый вид, до 1.12: описание версии лежит прямо в профиле
    if prof["versionInfo"].is_object() {
        let mut v = prof["versionInfo"].clone();
        let i = &prof["install"];
        let (path, inner) = (i["path"].as_str().and_then(maven).ok_or("Непонятный установщик Forge")?, i["filePath"].as_str().unwrap_or(""));
        put(&inside(&libs(), &path)?, &unzip_one(&mut z, inner).ok_or("В установщике нет самого Forge")?)?;
        for l in v["libraries"].as_array_mut().into_iter().flatten() {
            let nm = l["name"].as_str().unwrap_or("").to_string();
            if l["name"] == i["path"] {
                l["downloads"]["artifact"] = json!({"path": path, "url": ""});
            } else if l["url"].is_null() {
                // часть библиотек Mojang раздаёт сама, старые остались только у Forge
                let own = nm.starts_with("org.scala-lang") || nm.starts_with("com.typesafe") || nm.starts_with("net.minecraftforge") || nm.starts_with("lzma");
                l["url"] = json!(if own { "https://maven.minecraftforge.net/" } else { "https://libraries.minecraft.net/" });
            } else {
                l["url"] = json!("https://maven.minecraftforge.net/");
            }
        }
        write_json(&f, &v)?;
        return Ok((v, lver));
    }

    let v: Value = prof["json"].as_str().and_then(|p| unzip_one(&mut z, p.trim_start_matches('/'))).and_then(|b| serde_json::from_slice(&b).ok()).ok_or("В установщике нет описания версии")?;
    for k in 0..z.len() {
        let mut e = z.by_index(k).map_err(|_| "Установщик повреждён")?;
        let Some(p) = e.name().strip_prefix("maven/").filter(|p| !p.is_empty() && !p.ends_with('/')).map(str::to_string) else { continue };
        let mut b = vec![];
        e.read_to_end(&mut b).map_err(|_| "Установщик повреждён")?;
        put(&inside(&libs(), &p)?, &b)?;
    }
    let mut jobs = vec![client_job(base, n.ver)];
    for d in [&prof, &v] {
        jobs.extend(listed(d, true)?.into_iter().map(|l| l.job).filter(|j| !j.url.is_empty()));
    }
    net::all(jobs, n.stop, &|p, _| (n.say)(0.2 + p * 0.4, "Скачиваю части загрузчика"))?;

    let tmp = vdir(&id).join("tmp");
    let path = |m: &str| maven(m.trim_matches(['[', ']'])).ok_or_else(|| format!("Непонятная запись {m}")).and_then(|p| inside(&libs(), &p)).map(|p| p.to_string_lossy().into_owned());
    let mut data: HashMap<String, String> = [("SIDE", "client".to_string()), ("MINECRAFT_JAR", client_jar(n.ver).to_string_lossy().into()), ("MINECRAFT_VERSION", n.ver.into()), ("ROOT", root().to_string_lossy().into()), ("INSTALLER", jar.to_string_lossy().into()), ("LIBRARY_DIR", libs().to_string_lossy().into())].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    for (k, d) in prof["data"].as_object().into_iter().flatten() {
        let s = d["client"].as_str().unwrap_or("");
        let r = if s.starts_with('[') {
            path(s)?
        } else if s.starts_with('\'') {
            s.trim_matches('\'').to_string()
        } else {
            let rel = s.trim_start_matches('/');
            let to = inside(&tmp, rel)?;
            put(&to, &unzip_one(&mut z, rel).ok_or_else(|| format!("В установщике нет {rel}"))?)?;
            to.to_string_lossy().into_owned()
        };
        data.insert(k.clone(), r);
    }
    let fill = |s: &str| -> Res<String> {
        if s.starts_with('[') && s.ends_with(']') {
            return path(s);
        }
        Ok(data.iter().fold(s.to_string(), |a, (k, v)| a.replace(&format!("{{{k}}}"), v)).trim_matches('\'').to_string())
    };
    let steps: Vec<&Value> = prof["processors"].as_array().into_iter().flatten().filter(|p| p["sides"].as_array().is_none_or(|s| s.iter().any(|x| x == "client"))).collect();
    if !steps.is_empty() {
        let java = crate::java::console(&(n.java)(base["javaVersion"]["majorVersion"].as_u64().unwrap_or(8))?);
        for (k, p) in steps.iter().enumerate() {
            if n.stop.load(std::sync::atomic::Ordering::Relaxed) {
                return Err(net::STOP.into());
            }
            (n.say)(0.6 + 0.4 * k as f64 / steps.len() as f64, &format!("Собираю загрузчик, шаг {} из {}", k + 1, steps.len()));
            let outs: Vec<(String, String)> = p["outputs"].as_object().into_iter().flatten().map(|(a, b)| Ok((fill(a)?, fill(b.as_str().unwrap_or(""))?))).collect::<Res<_>>()?;
            let good = |o: &[(String, String)]| o.iter().all(|(a, b)| net::sha1_of(Path::new(a)).is_ok_and(|h| h.eq_ignore_ascii_case(b)));
            if !outs.is_empty() && good(&outs) {
                continue;
            }
            let jar = path(p["jar"].as_str().unwrap_or(""))?;
            let main = open_zip(Path::new(&jar)).ok().and_then(|mut z| unzip_one(&mut z, "META-INF/MANIFEST.MF")).and_then(|m| String::from_utf8_lossy(&m).lines().find_map(|l| l.strip_prefix("Main-Class: ").map(|s| s.trim().to_string()))).ok_or("У шага установки нет главного класса")?;
            let mut cp = vec![jar];
            for c in p["classpath"].as_array().into_iter().flatten() {
                cp.push(path(c.as_str().unwrap_or(""))?);
            }
            let args: Vec<String> = p["args"].as_array().into_iter().flatten().map(|a| fill(a.as_str().unwrap_or(""))).collect::<Res<_>>()?;
            // вывод сразу в файл: его не надо вычитывать, и он остаётся для разбора
            let log = vdir(&id).join("install.log");
            let f = std::fs::File::create(&log).map_err(|e| disk(&log, &e))?;
            let f2 = f.try_clone().map_err(|e| disk(&log, &e))?;
            let mut c = std::process::Command::new(&java).arg("-cp").arg(cp.join(";")).arg(main).args(args).current_dir(vdir(&id)).creation_flags(0x0800_0000).stdin(std::process::Stdio::null()).stdout(f).stderr(f2).spawn().map_err(|e| disk(&java, &e))?;
            let done = loop {
                if let Some(s) = c.try_wait().map_err(|e| disk(&java, &e))? {
                    break s.success();
                }
                if n.stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let _ = c.kill();
                    let _ = c.wait();
                    return Err(net::STOP.into());
                }
                std::thread::sleep(std::time::Duration::from_millis(60));
            };
            if !done || !good(&outs) {
                let t = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).into_owned();
                return Err(format!("Загрузчик не собрался на шаге {}: {}", k + 1, t.lines().find(|l| l.contains("Exception") || l.contains("Error")).or(t.lines().rfind(|l| !l.trim().is_empty())).unwrap_or("без объяснения").chars().take(200).collect::<String>()));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    write_json(&f, &v)?; // пишем последним: есть описание, значит загрузчик собран целиком
    Ok((v, lver))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(maven("net.a.b:c:1.0:x@zip").unwrap(), "net/a/b/c/1.0/c-1.0-x.zip");
        assert!(maven("a:..:1").is_none() && plain("../x").is_err() && plain("1.20.1").is_ok() && inside(Path::new("d"), "../x").is_err());
    }
    #[test]
    fn rules() {
        assert!(allowed(&json!([{"action":"allow"},{"action":"disallow","os":{"name":"osx"}}]), &[]));
        assert!(!allowed(&json!([{"action":"allow","os":{"name":"linux"}}]), &[]));
        let q = json!([{"action":"allow","features":{"is_demo_user":true}}]);
        assert!(!allowed(&q, &[]) && allowed(&q, &["is_demo_user"]));
    }
    #[test]
    fn loader_library_wins() {
        let m = merge(&json!({"libraries":[{"name":"org.ow2.asm:asm:9.3"}],"mainClass":"a"}), &json!({"libraries":[{"name":"org.ow2.asm:asm:9.8","url":"https://maven.fabricmc.net/"}],"mainClass":"b"}));
        let l = libraries(&m).unwrap();
        assert!(l.len() == 1 && l[0].job.url.ends_with("asm-9.8.jar") && m["mainClass"] == "b");
    }
}
