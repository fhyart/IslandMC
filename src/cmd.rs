//! Команды интерфейса. Каждая выполняется в своём потоке и отвечает значением или понятной ошибкой.
use crate::launch::{self, Way};
use crate::net::{self, disk, Job, Res};
use crate::store::{self, leaf, Inst, OFF};
use crate::win::{self, Ask};
use crate::{ai, auth, backup, code, crash, discord, drop, emit, java, meta, pack, ping, undo, update};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

/// Поля сборки, которые правит интерфейс. Время игры считает само ядро.
const MINE: [&str; 11] = ["name", "ver", "loader", "lver", "group", "icon", "fav", "notes", "own", "set", "pack"];
static STOP: AtomicBool = AtomicBool::new(false);

fn exts(kind: &str) -> (&'static str, &'static str) {
    if kind == "mod" { (store::say("Моды", "Mods"), "*.jar;*.litemod;*.zip") } else { (store::say("Архивы zip", "Zip archives"), "*.zip") }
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
pub fn scrub(t: &str, user: &str) -> String {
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
        "boot" => json!({"cfg": store::cfg(), "inst": store::list().iter().map(store::scan).collect::<Vec<_>>(), "acc": auth::shown(), "owned": auth::owned(), "run": launch::running(), "ver": env!("CARGO_PKG_VERSION"), "data": store::root().to_string_lossy(), "ram": ram(), "args": crate::take_args(), "en": store::en(), "discord": !discord::APP.is_empty(), "ai": ai::info()}),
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
            let r = store::copy_dir(&i.dir, &n.dir, &|p| p == i.dir.join("instance.json") || p == i.dir.join("natives") || p == i.dir.join("backups") || p == i.dir.join("previous") || p == g.join("logs") || p == g.join("crash-reports") || a["worlds"] != true && p == g.join("saves"));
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
            for p in win::ask(Ask::Open { name: store::say("Мир в архиве", "Zipped world"), ext: "*.zip", many: true }) {
                crate::drop::world(&i, &p)?;
            }
            store::scan(&i)
        }
        "backups" => json!(backup::list(&one()?)),
        "backup" => { let i = one()?; busy(&i)?; backup::make(&i, s("world"), "hand", &AtomicBool::new(false))?; json!(backup::list(&i)) }
        "backup_del" => { let i = one()?; backup::del(&i, s("world"), s("file"))?; json!(backup::list(&i)) }
        "backup_back" => { let i = one()?; busy(&i)?; backup::back(&i, s("world"), s("file"), &AtomicBool::new(false))?; store::scan(&i) }
        "undo" => { let i = one()?; busy(&i)?; undo::back(&i)?; store::scan(&i) }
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
            for p in win::ask(Ask::Open { name: store::say("Файлы для minecraft.jar", "Files for minecraft.jar"), ext: "*.jar;*.zip", many: true }) {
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
            } else if let Some(p) = win::ask(Ask::Open { name: store::say("Свой minecraft.jar", "Custom minecraft.jar"), ext: "*.jar", many: false }).first() {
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
        "pick_exe" => json!(win::ask(Ask::Open { name: store::say("Программы", "Programs"), ext: "*.exe;*.bat;*.jar", many: false }).first().map(|p| p.to_string_lossy().into_owned())),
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
            let (n, e) = if mr { (store::say("Модпак Modrinth", "Modrinth modpack"), "mrpack") } else { (store::say("Архив MultiMC", "MultiMC archive"), "zip") };
            let Some(p) = win::ask(Ask::Save { name: n, ext: e, file: &store::tidy(i.str("name")) }).into_iter().next() else { return Ok(Value::Null) };
            pack::export(&i, &p, mr, &a["o"], i.str("lver"))?;
            json!(p.to_string_lossy())
        }
        "import" => {
            let Some(p) = win::ask(Ask::Open { name: store::say("Сборки", "Instances"), ext: "*.mrpack;*.zip", many: false }).into_iter().next() else { return Ok(Value::Null) };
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
        "code" => code::make(&one()?)?,
        "code_read" => code::read(s("t"))?,
        "code_put" => { STOP.store(false, Relaxed); store::scan(&code::put(s("t"), s("name"), &STOP, &task("pack"))?) }
        "drop" => drop::look(a.as_array().into_iter().flatten().filter_map(Value::as_str).filter(|p| !p.is_empty()).map(PathBuf::from).collect()),
        "drop_put" => {
            let i = one()?;
            for n in a["n"].as_array().into_iter().flatten() { drop::put(&i, n, s("world"))?; }
            store::scan(&i)
        }
        "drop_pack" => { STOP.store(false, Relaxed); store::scan(&pack::import(&drop::held(&a["n"])?, "", "grass", &Value::Null, &STOP, &task("pack"))?) }
        "bg" => {
            let p = if a["n"].is_u64() { Some(drop::held(&a["n"])?) } else { win::ask(Ask::Open { name: store::say("Картинки", "Pictures"), ext: "*.jpg;*.jpeg;*.png;*.webp", many: false }).into_iter().next() };
            match p { Some(p) => json!(background(&p)?), None => Value::Null }
        }
        "ping" => ping::ping(s("addr"))?,
        "discord_test" => { discord::test()?; Value::Null }
        "update_check" => update::check()?,
        "update_apply" => { STOP.store(false, Relaxed); update::apply(&STOP, &task("update"))?; crate::restart(); Value::Null }
        "why" => { let i = one()?; let c = crash::report(&i, s("crash")).unwrap_or_default(); json!(crash::why(&format!("{}\n{c}", s("text")), i.str("loader"), &crash::ids(&i))) }
        "ai_key" => { ai::set_key(s("key"))?; ai::info() }
        "ai_info" => ai::info(),
        "ai_models" => json!(ai::models()?),
        "ai_ask" => {
            let i = one()?;
            let c = crash::report(&i, s("crash")).unwrap_or_default();
            let mods: Vec<String> = store::scan(&i)["mod"].as_array().into_iter().flatten().map(|m| format!("{} {} ({}){}", m["name"].as_str().unwrap_or(""), m["ver"].as_str().unwrap_or(""), m["file"].as_str().unwrap_or(""), if m["on"] == true { "" } else { ", disabled" })).take(400).collect();
            let g = store::settings();
            let o = if i.meta["own"]["mem"] == true { &i.meta["set"] } else { &g };
            let about = format!("Minecraft {}, loader: {} {}, max memory: {} MB of {} MB in the computer\nMods ({}):\n{}\nFound by the launcher: {}", i.str("ver"), if i.str("loader").is_empty() { "none" } else { i.str("loader") }, i.str("lver"), o["MaxMemAlloc"], ram(), mods.len(), mods.join("\n"), s("found"));
            json!(ai::explain(&about, &c, s("text"), store::en())?)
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
    // запущенная игра держит файлы модов: лучше сказать сразу, чем после скачивания
    if a["items"].as_array().into_iter().flatten().any(|x| old.values().any(|v| v["p"] == x["p"])) {
        busy(i)?;
    }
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
    let mut set = undo::Set::new(i, kind, a["world"].as_str().unwrap_or(""));
    if kind == "mod" && store::settings()["BackupMods"] != false && put.iter().any(|(k, _, x)| old.iter().any(|(o, v)| o != k && v["p"] == x["p"])) {
        say(1.0, "Копирую миры");
        backup::all(i, "mods", &STOP, &|_| {});
    }
    for (k, f, x) in &put {
        let pre = k.trim_end_matches(f.as_str()).to_string();
        for (o, v) in old.iter().filter(|(o, v)| *o != k && v["p"] == x["p"] && o.strip_prefix(&pre).is_some_and(|r| !r.contains('/'))) {
            let n = o.trim_start_matches(&pre);
            let off = d.join(format!("{n}{OFF}"));
            let was_off = off.is_file();
            // прежний файл не удаляем, а откладываем: его вернёт кнопка «Вернуть прежние версии»
            if was_off { set.keep(&off, o, v)? }
            if d.join(n).is_file() { set.keep(&d.join(n), o, v)? }
            // обновлённый мод остаётся выключенным, если таким и был
            if was_off && v["vid"] != x["vid"] {
                move_to(&d.join(f), &d.join(format!("{f}{OFF}")))?;
            }
        }
    }
    set.done(i);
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

/// Своя картинка фона копируется в папку данных: исходный файл можно потом удалить.
fn background(p: &Path) -> Res<String> {
    let b = std::fs::read(p).map_err(|e| disk(p, &e))?;
    let ext = if b.starts_with(&[0x89, b'P', b'N', b'G']) { "png" } else if b.starts_with(&[0xff, 0xd8]) { "jpg" } else if b.get(8..12) == Some(b"WEBP") { "webp" } else { return Err("Подойдут картинки JPG, PNG и WebP".into()) };
    if b.len() > 60 << 20 {
        return Err("Картинка больше 60 МБ".into());
    }
    let n = format!("background-{}.{ext}", store::new_id());
    store::write_safe(&store::root().join(&n), &b)?;
    // прежние копии больше не нужны
    for e in std::fs::read_dir(store::root()).into_iter().flatten().flatten() {
        let f = e.file_name().to_string_lossy().into_owned();
        if f.starts_with("background-") && f != n { let _ = std::fs::remove_file(e.path()); }
    }
    Ok(n)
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