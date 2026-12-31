//! Команды интерфейса. Каждая выполняется в своём потоке и отвечает значением или понятной ошибкой.
use crate::launch::{self, Way};
use crate::net::{self, disk, Job, Res};
use crate::store::{self, leaf, Inst, OFF};
use crate::win::{self, Ask};
use crate::{auth, emit, java, meta, pack};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Поля сборки, которые правит интерфейс. Время игры считает само ядро.
const MINE: [&str; 11] = ["name", "ver", "loader", "lver", "group", "icon", "fav", "notes", "own", "set", "pack"];
static STOP: AtomicBool = AtomicBool::new(false);

fn exts(kind: &str) -> (&'static str, &'static str) {
    if kind == "mod" { ("Моды", "*.jar;*.litemod;*.zip") } else { ("Архивы zip", "*.zip") }
}
fn task(k: &str) -> impl Fn(f64, &str) + Sync + '_ {
    move |p, t| emit(json!({"ev": "task", "k": k, "p": p, "t": t}))
}
fn busy(i: &Inst) -> Res<()> {
    if launch::run_of(i.id()).is_some() { Err("Сначала закройте игру этой сборки".into()) } else { Ok(()) }
}
fn item(i: &Inst, a: &Value) -> Res<PathBuf> {
    Ok(i.folder(a["type"].as_str().unwrap_or(""), a["world"].as_str().unwrap_or(""))?.join(leaf(a["file"].as_str().unwrap_or(""))?))
}
fn move_to(a: &Path, b: &Path) -> Res<()> {
    std::fs::rename(a, b).map_err(|e| disk(a, &e))
}

/// Убирает из журнала перед отправкой имя пользователя Windows и ключи входа: старые версии игры пишут их сами.
fn scrub(t: &str, user: &str) -> String {
    let mut t = t.to_string();
    if user.len() > 2 {
        t = t.replace(&format!("Users\\{user}"), "Users\\…").replace(&format!("Users/{user}"), "Users/…");
    }
    let end = |c: char| c.is_whitespace() || matches!(c, ')' | ']' | '"' | '\'' | ',' | ';' | '&');
    for k in ["Session ID is ", "--accessToken ", "--accessToken, ", "accessToken=", "--session ", "Bearer ", "eyJ"] {
        let (mut out, mut rest) = (String::with_capacity(t.len()), t.as_str());
        while let Some(p) = rest.find(k) {
            out.push_str(&rest[..p]);
            let tail = &rest[p + k.len()..];
            let n = tail.find(end).unwrap_or(tail.len());
            if k == "eyJ" && n < 20 {
                out.push_str(&rest[p..p + k.len() + n]);
            } else {
                out.push_str(if k == "eyJ" { "" } else { k });
                out.push('…');
            }
            rest = &tail[n..];
        }
        out.push_str(rest);
        t = out;
    }
    t
}
pub fn run(cmd: &str, a: &Value) -> Res<Value> {
    let s = |k: &str| a[k].as_str().unwrap_or("");
    let one = || store::find(s("id"));
    let seen = |id: &str| -> Res<Value> { Ok(store::scan(&store::find(id)?)) };
    Ok(match cmd {
        "boot" => json!({"cfg": store::cfg(), "inst": store::list().iter().map(store::scan).collect::<Vec<_>>(), "acc": auth::shown(), "owned": auth::owned(), "run": launch::running(), "ver": env!("CARGO_PKG_VERSION"), "data": store::root().to_string_lossy(), "ram": ram(), "args": crate::take_args()}),
        "cfg" => { let mut c = a["cfg"].clone(); c["win"] = store::cfg()["win"].clone(); store::set_cfg(c)?; Value::Null }
        "list" => json!(store::list().iter().map(store::scan).collect::<Vec<_>>()),
        "scan" => seen(s("id"))?,
        "inst" => {
            let m = a["meta"].as_object().ok_or("Пустое описание сборки")?;
            store::update(s("id"), |x| MINE.iter().for_each(|k| if let Some(v) = m.get(*k) { x[*k] = v.clone() }))?;
            Value::Null
        }
        "new" => {
            meta::plain(a["meta"]["ver"].as_str().unwrap_or(""))?;
            store::scan(&store::create(a["meta"].clone())?)
        }
        "copy" => {
            let i = one()?;
            busy(&i)?;
            let mut m = i.meta.clone();
            m["name"] = json!(s("name"));
            m["fav"] = json!(false);
            m["last"] = json!(0);
            if a["time"] != true {
                m["time"] = json!(0);
            }
            let n = store::create(m)?;
            let g = i.game();
            let r = store::copy_dir(&i.dir, &n.dir, &|p| p == i.dir.join("instance.json") || p == i.dir.join("natives") || p == g.join("logs") || p == g.join("crash-reports") || a["worlds"] != true && p == g.join("saves"));
            if let Err(e) = r {
                let _ = std::fs::remove_dir_all(&n.dir); // только что созданная копия, исходная сборка цела
                return Err(e);
            }
            store::scan(&n)
        }
        "del" => { let i = one()?; busy(&i)?; win::recycle(&i.dir)?; Value::Null }
        "open" => {
            let p = match (s("id"), s("what")) {
                ("", "data") => store::root().to_path_buf(),
                ("", "libraries") => meta::libs(),
                ("", k) => store::dir(k),
                (_, "") => one()?.dir,
                (_, "game") => one()?.game(),
                (_, k) if k.split('\\').all(|x| leaf(x).is_ok()) => one()?.game().join(k),
                _ => return Err("Неизвестная папка".into()),
            };
            if p.extension().is_none() {
                std::fs::create_dir_all(&p).map_err(|e| disk(&p, &e))?;
            }
            // файлы открываем только безобидные: скриншоты и журналы
            if p.is_dir() || p.extension().is_some_and(|x| ["png", "jpg", "log", "txt"].iter().any(|y| x.eq_ignore_ascii_case(y))) { win::open(&p) }
            Value::Null
        }
        "toggle" => {
            let i = one()?;
            for f in a["files"].as_array().into_iter().flatten() {
                let mut q = a.clone();
                q["file"] = f.clone();
                let p = item(&i, &q)?;
                let n = f.as_str().unwrap_or("");
                let to = if a["on"] == true { n.trim_end_matches(OFF).to_string() } else if n.ends_with(OFF) { n.to_string() } else { format!("{n}{OFF}") };
                if to != n {
                    if p.with_file_name(&to).exists() {
                        return Err(format!("Рядом уже лежит «{to}»"));
                    }
                    move_to(&p, &p.with_file_name(&to))?;
                }
            }
            store::scan(&i)
        }
        "remove" => {
            let i = one()?;
            let p = item(&i, a)?;
            win::recycle(&p)?;
            let k = store::src_key(&i, p.parent().unwrap_or(Path::new("")), s("file"));
            store::set_sources(&i, |m| { m.shift_remove(&k); })?;
            store::scan(&i)
        }
        "add" => {
            let i = one()?;
            let d = i.folder(s("type"), s("world"))?;
            let (n, e) = exts(s("type"));
            for p in win::ask(Ask::Open { name: n, ext: e, many: true }) {
                std::fs::create_dir_all(&d).map_err(|e| disk(&d, &e))?;
                std::fs::copy(&p, d.join(p.file_name().unwrap_or_default())).map_err(|e| disk(&p, &e))?;
            }
            store::scan(&i)
        }
        "install" => install(&one()?, a)?,
        "hashes" => {
            let i = one()?;
            let d = i.folder(s("type"), s("world"))?;
            let mut m = Map::new();
            for f in a["files"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if let Ok(h) = net::sha1_of(&d.join(leaf(f)?)) {
                    m.insert(h, json!(f));
                }
            }
            Value::Object(m)
        }
        "link" => {
            let i = one()?;
            let d = i.folder(s("type"), s("world"))?;
            store::set_sources(&i, |m| for x in a["items"].as_array().into_iter().flatten() { m.insert(store::src_key(&i, &d, x["file"].as_str().unwrap_or("")), x["src"].clone()); })?;
            store::scan(&i)
        }
        "world_copy" => {
            let i = one()?;
            let g = i.game().join("saves");
            let to = store::free(&g, s("name"));
            store::copy_dir(&g.join(leaf(s("world"))?), &to, &|p| p.ends_with("session.lock"))?;
            store::rename_world(&to, s("name"));
            store::scan(&i)
        }
        "world_del" => { let i = one()?; busy(&i)?; win::recycle(&i.game().join("saves").join(leaf(s("world"))?))?; store::scan(&i) }
        "world_add" => {
            let i = one()?;
            for p in win::ask(Ask::Open { name: "Мир в архиве", ext: "*.zip", many: true }) {
                let mut z = meta::open_zip(&p)?;
                let at = z.file_names().map(|n| n.replace('\\', "/")).filter(|n| n == "level.dat" || n.ends_with("/level.dat")).min_by_key(String::len).ok_or_else(|| format!("В «{}» нет мира Minecraft", p.file_name().unwrap_or_default().to_string_lossy()))?;
                let pre = at.trim_end_matches("level.dat");
                let name = pre.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()).map(str::to_string).unwrap_or_else(|| p.file_stem().unwrap_or_default().to_string_lossy().into());
                pack::unzip(&mut z, pre, &store::free(&i.game().join("saves"), &name), &AtomicBool::new(false))?;
            }
            store::scan(&i)
        }
        "servers" => { let i = one()?; busy(&i)?; store::set_servers(&i, a["list"].as_array().map_or(&[], |v| v))?; store::scan(&i) }
        "shot_del" => { let i = one()?; win::recycle(&i.game().join("screenshots").join(leaf(s("file"))?))?; store::scan(&i) }
        "read_log" => { let i = one()?; let d = if s("dir") == "crash-reports" { "crash-reports" } else { "logs" }; json!(launch::read_log(&i.game().join(d).join(leaf(s("file"))?))?) }
        "share" => {
            let t = scrub(s("text"), &std::env::var("USERNAME").unwrap_or_default());
            let (c, b) = net::send("POST", "https://api.mclo.gs/1/log", &[("Content-Type", "application/x-www-form-urlencoded")], format!("content={}", auth::enc(&t)).as_bytes())?;
            let v: Value = serde_json::from_slice(&b).unwrap_or_default();
            v["url"].as_str().filter(|_| c == 200).map(|u| json!(u)).ok_or("mclo.gs не принял журнал")?
        }
        "jar_add" => {
            let i = one()?;
            let d = i.dir.join("jarmods");
            for p in win::ask(Ask::Open { name: "Файлы для minecraft.jar", ext: "*.jar;*.zip", many: true }) {
                std::fs::create_dir_all(&d).map_err(|e| disk(&d, &e))?;
                std::fs::copy(&p, d.join(p.file_name().unwrap_or_default())).map_err(|e| disk(&p, &e))?;
            }
            store::scan(&i)
        }
        "jar_del" => { let i = one()?; win::recycle(&i.dir.join("jarmods").join(leaf(s("file"))?))?; store::scan(&i) }
        "jar_own" => {
            let i = one()?;
            let to = i.dir.join("custom.jar");
            if a["off"] == true {
                win::recycle(&to)?;
            } else if let Some(p) = win::ask(Ask::Open { name: "Свой minecraft.jar", ext: "*.jar", many: false }).first() {
                std::fs::copy(p, &to).map_err(|e| disk(p, &e))?;
            }
            store::scan(&i)
        }
        "launch" => { launch::start(s("id"), Way { server: s("server").into(), world: s("world").into(), offline: a["offline"] == true, only: a["only"] == true, prof: a["prof"] == true })?; Value::Null }
        "stop" => { launch::stop(s("id")); Value::Null }
        "java_list" => json!(java::list()),
        "java_check" => json!(java::probe(&store::root().join(s("path")))?.1),
        "java_install" => { let v = a["v"].as_u64().unwrap_or(0); java::install(v, &STOP, &task(&format!("java{v}")))?; json!(java::list()) }
        "java_del" => {
            let p = PathBuf::from(s("path"));
            let home = p.parent().and_then(Path::parent).ok_or("Неизвестная Java")?;
            if home.parent() != Some(&store::dir("JavaDir")) {
                return Err("Удалить можно только Java, которую поставил лаунчер".into());
            }
            win::recycle(home)?;
            json!(java::list())
        }
        "login" => auth::begin()?,
        "login_stop" => { auth::cancel(); Value::Null }
        "acc" => json!({"acc": auth::shown(), "owned": auth::owned()}),
        "acc_del" => { auth::remove(s("id"))?; json!({"acc": auth::shown(), "owned": auth::owned()}) }
        "acc_new" => { auth::refresh(s("id"))?; json!({"acc": auth::shown(), "owned": auth::owned()}) }
        "skin" => { auth::set_skin(s("acc"), s("png"), a["slim"] == true)?; json!({"acc": auth::shown(), "owned": true}) }
        "cape" => { auth::set_cape(s("acc"), s("cape"))?; json!({"acc": auth::shown(), "owned": true}) }
        "texture" => json!(auth::texture(s("url"))?),
        "pick_dir" => json!(win::ask(Ask::Dir).first().map(|p| p.to_string_lossy().into_owned())),
        "pick_exe" => json!(win::ask(Ask::Open { name: "Программы", ext: "*.exe;*.bat;*.jar", many: false }).first().map(|p| p.to_string_lossy().into_owned())),
        "shortcut" => {
            let i = one()?;
            let mut arg = format!("--launch={}", i.id());
            for k in ["server", "world"] {
                // кавычка в имени разорвала бы строку запуска
                if !s(k).is_empty() { arg += &format!(" \"--{k}={}\"", s(k).replace('"', "")) }
            }
            let d = win::desktop().ok_or("Рабочий стол не нашёлся")?;
            let n = store::tidy(i.str("name"));
            let f = (1..).map(|k| d.join(if k == 1 { format!("{n}.lnk") } else { format!("{n} {k}.lnk") })).find(|p| !p.exists()).unwrap();
            win::shortcut(&f, &arg, &format!("Minecraft {}", i.str("ver")))?;
            Value::Null
        }
        "export" => {
            let i = one()?;
            let mr = s("kind") == "mrpack";
            let (n, e) = if mr { ("Модпак Modrinth", "mrpack") } else { ("Архив MultiMC", "zip") };
            let Some(p) = win::ask(Ask::Save { name: n, ext: e, file: &store::tidy(i.str("name")) }).into_iter().next() else { return Ok(Value::Null) };
            pack::export(&i, &p, mr, &a["o"], i.str("lver"))?;
            json!(p.to_string_lossy())
        }
        "import" => {
            let Some(p) = win::ask(Ask::Open { name: "Сборки", ext: "*.mrpack;*.zip", many: false }).into_iter().next() else { return Ok(Value::Null) };
            STOP.store(false, Relaxed);
            store::scan(&pack::import(&p, "", s("icon"), &Value::Null, &STOP, &task("pack"))?)
        }
        "pack" => {
            STOP.store(false, Relaxed);
            let say = task("pack");
            let u = s("url");
            if net::host(u) != "cdn.modrinth.com" {
                return Err("Модпак лежит не на Modrinth".into());
            }
            let f = store::root().join("cache").join(format!("{}.mrpack", store::new_id()));
            let r = net::all(vec![Job { url: u.into(), path: f.clone(), sha1: s("sha1").into(), size: a["size"].as_u64().unwrap_or(0), ..Default::default() }], &STOP, &|p, _| say(p * 0.05, "Скачиваю модпак"))
                .and_then(|_| pack::import(&f, s("name"), s("icon"), &a["src"], &STOP, &|p, t| say(0.05 + p * 0.95, t)));
            let _ = std::fs::remove_file(&f);
            store::scan(&r?)
        }
        "task_stop" => { STOP.store(true, Relaxed); Value::Null }
        "forge" => meta::forge_list(meta::plain(s("v"))?)?,
        "url" => { win::browse(s("u"))?; Value::Null }
        "tool" => {
            let c = store::settings();
            let p = c[s("k")].as_str().filter(|p| !p.is_empty()).ok_or("Укажите путь к программе в настройках, раздел «Инструменты»")?;
            let mut c = std::process::Command::new(p);
            match s("k") {
                "JVisualVMPath" => { let r = launch::run_of(s("id")).ok_or("Сначала запустите сборку")?; c.arg("--openpid").arg(r.pid.load(Relaxed).to_string()); }
                "MCEditPath" => { c.arg(one()?.game().join("saves").join(leaf(s("world"))?)); }
                "JsonEditor" => { c.arg(one()?.game().join("options.txt")); }
                _ => return Err("Неизвестный инструмент".into()),
            }
            c.spawn().map_err(|e| format!("Программа не запустилась: {e}"))?;
            Value::Null
        }
        _ => return Err(format!("Неизвестная команда {cmd}")),
    })
}

/// Ставит файлы, выбранные в каталоге. Сначала всё скачивается, и только потом убираются прежние версии.
fn install(i: &Inst, a: &Value) -> Res<Value> {
    let kind = a["type"].as_str().unwrap_or("");
    let d = i.folder(kind, a["world"].as_str().unwrap_or(""))?;
    STOP.store(false, Relaxed);
    let say = task("install");
    let mut jobs = vec![];
    let mut put = vec![];
    let old = store::sources(i);
    for x in a["items"].as_array().into_iter().flatten() {
        let g = |k: &str| x[k].as_str().unwrap_or("").to_string();
        if net::host(&g("url")) != "cdn.modrinth.com" {
            return Err(format!("«{}» лежит не на Modrinth", g("name")));
        }
        let f = leaf(&g("file"))?.to_string();
        jobs.push(Job { url: g("url"), path: d.join(&f), sha1: g("sha1"), sha512: g("sha512"), size: x["size"].as_u64().unwrap_or(0) });
        put.push((store::src_key(i, &d, &f), f, x));
    }
    net::all(jobs, &STOP, &|p, _| say(p, "Скачиваю"))?;
    for (k, f, x) in &put {
        let pre = k.trim_end_matches(f.as_str()).to_string();
        for (o, v) in old.iter().filter(|(o, v)| *o != k && v["p"] == x["p"] && o.strip_prefix(&pre).is_some_and(|r| !r.contains('/'))) {
            let n = o.trim_start_matches(&pre);
            let off = d.join(format!("{n}{OFF}"));
            let was_off = off.is_file();
            win::recycle(&d.join(n))?;
            win::recycle(&off)?;
            // обновлённый мод остаётся выключенным, если таким и был
            if was_off && v["vid"] != x["vid"] {
                move_to(&d.join(f), &d.join(format!("{f}{OFF}")))?;
            }
        }
    }
    store::set_sources(i, |m| {
        for (k, f, x) in &put {
            let pre = k.trim_end_matches(f.as_str());
            m.retain(|o, v| v["p"] != x["p"] || !o.strip_prefix(pre).is_some_and(|r| !r.contains('/')));
            let mut v = (*x).clone();
            if let Some(o) = v.as_object_mut() { o.shift_remove("file"); }
            m.insert(k.clone(), v);
        }
    })?;
    Ok(store::scan(i))
}

fn ram() -> u64 {
    use windows::Win32::System::SystemInformation::*;
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    unsafe { let _ = GlobalMemoryStatusEx(&mut m); }
    m.ullTotalPhys >> 20
}

#[cfg(test)]
mod scrub_tests {
    #[test]
    fn keys_do_not_leave() {
        let j = format!("eyJ{}.abc-DEF_1", "x".repeat(60));
        let t = super::scrub(&format!("Setting user: Вася\n(Session ID is token:{j}:0123abcd)\n--accessToken {j} --version 1\nC:\\Users\\vasya\\x {j}\"\neyJ ok"), "vasya");
        assert!(!t.contains("xxxx") && !t.contains("0123abcd") && !t.contains("vasya"), "{t}");
        assert!(t.contains("--version 1") && t.contains("Вася") && t.ends_with("eyJ ok"), "{t}");
    }
}