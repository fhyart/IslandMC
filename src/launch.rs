//! Запуск: докачать, собрать команду, запустить Java и слушать журнал.
use crate::net::{self, disk, Job, Res};
use crate::store::{self, root, settings, slurp, Inst};
use crate::{auth, emit, java, meta};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

pub struct Run {
    pub stop: AtomicBool,
    pub pid: AtomicU32,
    child: Mutex<Option<std::process::Child>>,
    out: Mutex<Vec<Value>>,
}
static RUNS: Mutex<Option<HashMap<String, Arc<Run>>>> = Mutex::new(None);
pub fn running() -> Vec<String> {
    RUNS.lock().unwrap().get_or_insert_default().keys().cloned().collect()
}
pub fn run_of(id: &str) -> Option<Arc<Run>> {
    RUNS.lock().unwrap().get_or_insert_default().get(id).cloned()
}
pub fn stop(id: &str) {
    if let Some(r) = run_of(id) {
        r.stop.store(true, Relaxed);
        if let Some(c) = &mut *r.child.lock().unwrap() {
            let _ = c.kill();
        }
    }
}

/// Настройка сборки: своя, если для её раздела включены свои, иначе общая.
pub struct Opt(Value, Value);
impl Opt {
    pub fn new(i: &Inst) -> Self {
        Opt(settings(), i.meta.clone())
    }
    fn get(&self, k: &str) -> &Value {
        let g = match k {
            "JavaAuto" | "JavaPath" | "JvmArgs" => "java",
            "MinMemAlloc" | "MaxMemAlloc" | "PermGen" => "mem",
            "LaunchMaximized" | "MinecraftWinWidth" | "MinecraftWinHeight" => "win",
            "PreLaunchCommand" | "WrapperCommand" | "PostExitCommand" => "cmd",
            _ => "",
        };
        if self.1["own"][g] == true && !self.1["set"][k].is_null() { &self.1["set"][k] } else { &self.0[k] }
    }
    pub fn s(&self, k: &str) -> &str {
        self.get(k).as_str().unwrap_or("").trim()
    }
    fn n(&self, k: &str, d: u64) -> u64 {
        let v = self.get(k);
        v.as_u64().or(v.as_f64().map(|x| x as u64)).filter(|x| *x > 0).unwrap_or(d)
    }
    fn b(&self, k: &str, d: bool) -> bool {
        self.get(k).as_bool().unwrap_or(d)
    }
}

/// Делит строку на аргументы: кавычки держат пробелы вместе.
pub fn split(s: &str) -> Vec<String> {
    let (mut v, mut cur, mut q, mut any) = (vec![], String::new(), None, false);
    for c in s.chars() {
        match (q, c) {
            (Some(x), c) if x == c => q = None,
            (None, '"' | '\'') => { q = Some(c); any = true }
            (None, c) if c.is_whitespace() => if any { v.push(std::mem::take(&mut cur)); any = false },
            (_, c) => { cur.push(c); any = true }
        }
    }
    if any {
        v.push(cur);
    }
    v
}

fn clock() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}
impl Run {
    fn say(&self, t: &str, k: &str) {
        // своё время в строке уже есть, второй раз его не показываем
        let b = t.as_bytes();
        let t = if b.len() > 11 && b[0] == b'[' && b[3] == b':' && b[6] == b':' && b[9] == b']' { t[10..].trim_start() } else { t };
        let k = if !k.is_empty() { k } else if t.contains("/WARN]") { "warn" } else if t.contains("/ERROR]") || t.contains("/FATAL]") { "error" } else { k };
        self.out.lock().unwrap().push(json!([clock(), t, k]));
    }
}

#[derive(Default, Clone)]
pub struct Way {
    pub server: String,
    pub world: String,
    pub offline: bool,
    pub only: bool,
    pub prof: bool,
}

/// Начинает запуск и сразу возвращается: дальше всё приходит событиями run, log и end.
pub fn start(id: &str, w: Way) -> Res<()> {
    let i = store::find(id)?;
    let r = Arc::new(Run { stop: AtomicBool::new(false), pid: AtomicU32::new(0), child: Mutex::new(None), out: Mutex::new(vec![]) });
    {
        let mut g = RUNS.lock().unwrap();
        let m = g.get_or_insert_default();
        if m.contains_key(id) {
            return Err("Эта сборка уже запущена".into());
        }
        m.insert(id.into(), r.clone());
    }
    let id = id.to_string();
    // журнал уходит пачками, чтобы болтливый мод не завалил окно
    let (r2, id2) = (r.clone(), id.clone());
    let live = Arc::new(AtomicBool::new(true));
    let live2 = live.clone();
    let pump = std::thread::spawn(move || loop {
        let last = !live2.load(Relaxed);
        let l = std::mem::take(&mut *r2.out.lock().unwrap());
        for c in l.chunks(2000) {
            emit(json!({"ev": "log", "id": id2, "l": c}));
        }
        if last {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(120));
    });
    std::thread::spawn(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| go(&i, &w, &r))).unwrap_or_else(|_| Err("Внутренняя ошибка лаунчера".into()));
        let stopped = r.stop.load(Relaxed);
        let mut e = json!({"ev": "end", "id": id, "stopped": stopped, "only": w.only});
        match res {
            Ok(Some(d)) => {
                for k in ["code", "secs", "crash"] { e[k] = d[k].clone(); }
                r.say(&format!("Игра закрыта, код {}", d["code"]), if d["code"] == 0 || stopped { "" } else { "error" });
            }
            Ok(None) => r.say("Все файлы на месте", ""),
            Err(x) if stopped || x == net::STOP => { e["stopped"] = json!(true); r.say("Остановлено", "") }
            Err(x) => { r.say(&x, "error"); e["err"] = json!(x) }
        }
        live.store(false, Relaxed);
        let _ = pump.join();
        RUNS.lock().unwrap().get_or_insert_default().remove(&id);
        if let Ok(i) = store::find(&id) {
            e["inst"] = store::scan(&i);
        }
        emit(e);
        crate::game_over();
    });
    Ok(())
}

fn assets(v: &Value, i: &Inst, r: &Run, say: &(dyn Fn(f64, &str) + Sync)) -> Res<(Vec<Job>, Box<dyn Fn() -> Res<PathBuf>>)> {
    let base = root().join("assets");
    let ix = &v["assetIndex"];
    let id = ix["id"].as_str().or(v["assets"].as_str()).unwrap_or("legacy").to_string();
    let f = base.join("indexes").join(format!("{}.json", meta::plain(&id)?));
    let job = Job { url: ix["url"].as_str().unwrap_or("").into(), path: f.clone(), sha1: ix["sha1"].as_str().unwrap_or("").into(), size: ix["size"].as_u64().unwrap_or(0), ..Default::default() };
    net::all(vec![job], &r.stop, &|_, _| say(0.0, "Смотрю список ресурсов"))?;
    let l = slurp(&f).ok_or("Список ресурсов повреждён")?;
    let mut jobs = vec![];
    let mut names = vec![];
    for (n, o) in l["objects"].as_object().into_iter().flatten() {
        let h = o["hash"].as_str().filter(|h| h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit())).ok_or("Список ресурсов повреждён")?;
        let p = base.join("objects").join(&h[..2]).join(h);
        jobs.push(Job { url: format!("https://resources.download.minecraft.net/{}/{h}", &h[..2]), path: p.clone(), sha1: h.into(), size: o["size"].as_u64().unwrap_or(0), ..Default::default() });
        names.push((n.clone(), p));
    }
    // старые версии ждут ресурсы под обычными именами
    let to = if l["map_to_resources"] == true { Some(i.game().join("resources")) } else if l["virtual"] == true { Some(base.join("virtual").join(&id)) } else { None };
    let lay = move || -> Res<PathBuf> {
        let Some(to) = &to else { return Ok(base.clone()) };
        for (n, p) in &names {
            if n.contains("..") || n.contains(':') || n.starts_with('/') {
                continue;
            }
            let t = to.join(n);
            if !t.exists() {
                if let Some(d) = t.parent() {
                    std::fs::create_dir_all(d).map_err(|e| disk(d, &e))?;
                }
                std::fs::copy(p, &t).map_err(|e| disk(p, &e))?;
            }
        }
        Ok(to.clone())
    };
    Ok((jobs, Box::new(lay)))
}

/// jar игры: обычный, свой целиком или обычный с вложенными файлами.
fn game_jar(i: &Inst, ver: &str) -> Res<PathBuf> {
    let own = i.dir.join("custom.jar");
    let base = if own.is_file() { own } else { meta::client_jar(ver) };
    let mut mods: Vec<PathBuf> = std::fs::read_dir(i.dir.join("jarmods")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("jar") || x.eq_ignore_ascii_case("zip"))).collect();
    if mods.is_empty() {
        return Ok(base);
    }
    mods.sort();
    let to = i.dir.join("bin").join(format!("{ver}.jar"));
    std::fs::create_dir_all(i.dir.join("bin")).map_err(|e| disk(&to, &e))?;
    let mut w = zip::ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(&to).map_err(|e| disk(&to, &e))?));
    let mut seen = std::collections::HashSet::new();
    for p in mods.iter().rev().chain([&base]) {
        let mut z = meta::open_zip(p)?;
        for k in 0..z.len() {
            let e = z.by_index_raw(k).map_err(|_| "Файл для jar повреждён")?;
            let n = e.name().to_string();
            // подпись Mojang к изменённому jar не подходит
            if e.is_dir() || n.starts_with("META-INF/") || !seen.insert(n) {
                continue;
            }
            w.raw_copy_file(e).map_err(|_| "Не удалось собрать jar игры")?;
        }
    }
    w.finish().map_err(|_| "Не удалось собрать jar игры")?;
    Ok(to)
}

fn command(line: &str, i: &Inst, java: &Path, r: &Run, show: bool) -> Res<bool> {
    let mut c = Command::new("cmd");
    c.raw_arg(format!("/d /s /c \"{line}\"")).current_dir(i.game()).envs(env(i, java)).creation_flags(0x0800_0000).stdin(Stdio::null());
    let o = c.output().map_err(|e| format!("Команда не запустилась: {e}"))?;
    if show {
        for l in String::from_utf8_lossy(&o.stdout).lines().chain(String::from_utf8_lossy(&o.stderr).lines()).take(500) {
            r.say(l, "");
        }
    }
    Ok(o.status.success())
}
fn env(i: &Inst, java: &Path) -> Vec<(&'static str, String)> {
    vec![("INST_NAME", i.str("name").into()), ("INST_ID", i.id().into()), ("INST_DIR", i.dir.to_string_lossy().into()), ("INST_MC_DIR", i.game().to_string_lossy().into()), ("INST_JAVA", java.to_string_lossy().into())]
}

fn go(i: &Inst, w: &Way, r: &Arc<Run>) -> Res<Option<Value>> {
    // без купленной игры не запускаем; скачать файлы заранее можно
    if !w.only && !auth::owned() {
        return Err("Войдите через Microsoft: для запуска нужен аккаунт с купленной Minecraft: Java Edition".into());
    }
    let o = Opt::new(i);
    let (ver, loader) = (i.str("ver").to_string(), i.str("loader").to_string());
    let last = Mutex::new((std::time::Instant::now() - std::time::Duration::from_secs(1), String::new()));
    let say = |p: f64, t: &str| {
        let mut l = last.lock().unwrap();
        if l.1 != t || l.0.elapsed().as_millis() > 100 {
            *l = (std::time::Instant::now(), t.to_string());
            drop(l);
            emit(json!({"ev": "run", "id": i.id(), "p": p, "t": t}));
        }
    };
    r.say(&format!("Сборка «{}», Minecraft {ver}{}", i.str("name"), if loader.is_empty() { String::new() } else { format!(", {loader} {}", i.str("lver")) }), "");
    say(0.01, "Готовлю версию");
    let own_java = !o.b("JavaAuto", true) && !o.s("JavaPath").is_empty();
    let find_java = |want: u64| -> Res<PathBuf> {
        if own_java {
            let p = root().join(o.s("JavaPath"));
            return if p.is_file() { Ok(p) } else { Err("Java из настроек не найдена, проверьте путь".into()) };
        }
        java::pick(want, &r.stop, &say)
    };
    // Java, которой собирается загрузчик, всегда подбирается сама: ручная может не подойти
    let pick = |want: u64| java::pick(want, &r.stop, &say);
    let (v, lver) = meta::resolve(&meta::Need { ver: &ver, loader: &loader, lver: i.str("lver"), stop: &r.stop, say: &say, java: &pick })?;
    if !loader.is_empty() && i.str("lver").is_empty() {
        store::update(i.id(), |m| m["lver"] = json!(lver))?;
    }
    let want = v["javaVersion"]["majorVersion"].as_u64().unwrap_or(8);
    let exe = java::console(&find_java(want)?);

    let libs = meta::libraries(&v)?;
    let (mut jobs, lay) = assets(&v, i, r, &say)?;
    jobs.push(meta::client_job(&v, &ver));
    jobs.extend(libs.iter().map(|l| l.job.clone()).filter(|j| !j.url.is_empty()));
    let log = &v["logging"]["client"];
    let logf = root().join("assets").join("log_configs").join(store::tidy(log["file"]["id"].as_str().unwrap_or("client.xml")));
    if let Some(u) = log["file"]["url"].as_str() {
        jobs.push(Job { url: u.into(), path: logf.clone(), sha1: log["file"]["sha1"].as_str().unwrap_or("").into(), size: log["file"]["size"].as_u64().unwrap_or(0), ..Default::default() });
    }
    net::all(jobs, &r.stop, &|p, left| say(0.05 + p * 0.9, &format!("Скачиваю игру, осталось файлов: {left}")))?;
    if let Some(l) = libs.iter().find(|l| !l.job.path.is_file()) {
        return Err(format!("Не хватает библиотеки {}", l.job.path.file_name().unwrap_or_default().to_string_lossy()));
    }
    let assets_dir = lay()?;
    if w.only {
        return Ok(None);
    }
    say(0.96, "Проверяю аккаунт");
    let cfg = store::cfg();
    let cur = cfg["cur"].as_str().unwrap_or("").to_string();
    let msa = auth::shown().into_iter().find(|a| a["id"] == cur.as_str());
    let (name, uuid, token) = match &msa {
        Some(_) if !w.offline => { let a = auth::token(&cur)?; (a["name"].as_str().unwrap_or("").to_string(), cur.clone(), a["token"].as_str().unwrap_or("").to_string()) }
        Some(a) => (a["name"].as_str().unwrap_or("").to_string(), cur.clone(), "0".into()),
        None => {
            let n = cfg["acc"].as_array().into_iter().flatten().find(|a| a["id"] == cur.as_str()).and_then(|a| a["name"].as_str()).or(cfg["set"]["LastOfflinePlayerName"].as_str()).filter(|n| !n.is_empty()).unwrap_or("Player").to_string();
            let u = auth::offline_uuid(&n);
            (n, u, "0".to_string())
        }
    };

    if settings()["BackupLaunch"] != false {
        say(0.97, "Копирую миры");
        let n = crate::backup::all(i, "launch", &r.stop, &|t| r.say(t, "warn"));
        if n > 0 { r.say(&format!("Сделаны копии миров: {n}"), "") }
    }

    // команда
    let g = i.game();
    std::fs::create_dir_all(&g).map_err(|e| disk(&g, &e))?;
    let nat = i.dir.join("natives");
    std::fs::create_dir_all(&nat).map_err(|e| disk(&nat, &e))?;
    for l in libs.iter().filter(|l| l.native) {
        let mut z = meta::open_zip(&l.job.path)?;
        for k in 0..z.len() {
            let mut e = z.by_index(k).map_err(|_| "Библиотека повреждена")?;
            let Some(n) = e.name().rsplit('/').next().filter(|n| n.ends_with(".dll")).map(str::to_string) else { continue };
            let to = nat.join(store::leaf(&n)?);
            if to.metadata().is_ok_and(|m| m.len() == e.size()) {
                continue;
            }
            let mut b = vec![];
            e.read_to_end(&mut b).map_err(|_| "Библиотека повреждена")?;
            std::fs::write(&to, b).map_err(|e| disk(&to, &e))?;
        }
    }
    let mut cp: Vec<String> = libs.iter().filter(|l| !l.native).map(|l| l.job.path.to_string_lossy().into_owned()).collect();
    cp.push(game_jar(i, &ver)?.to_string_lossy().into_owned());
    let (host, port) = w.server.rsplit_once(':').filter(|(h, p)| p.parse::<u16>().is_ok() && !h.contains(':')).unwrap_or((&w.server, "25565"));
    let mut feat = vec![];
    let big = o.b("LaunchMaximized", false);
    if !big { feat.push("has_custom_resolution") }
    let quick = v["arguments"]["game"].to_string().contains("quickPlayMultiplayer");
    if quick && !w.server.is_empty() { feat.push("is_quick_play_multiplayer") } else if quick && !w.world.is_empty() { feat.push("is_quick_play_singleplayer") }
    let (ww, wh) = (o.n("MinecraftWinWidth", 854).to_string(), o.n("MinecraftWinHeight", 480).to_string());
    let full = if w.server.is_empty() || w.server.contains(':') { w.server.clone() } else { format!("{}:25565", w.server) };
    let st = |p: &Path| p.to_string_lossy().into_owned();
    let vars: Vec<(&str, String)> = vec![
        ("auth_player_name", name.clone()), ("version_name", ver.clone()), ("game_directory", st(&g)), ("assets_root", st(&root().join("assets"))), ("game_assets", st(&assets_dir)),
        ("assets_index_name", v["assetIndex"]["id"].as_str().or(v["assets"].as_str()).unwrap_or("legacy").into()), ("auth_uuid", uuid.clone()), ("auth_access_token", token.clone()), ("auth_session", format!("token:{token}:{uuid}")),
        ("clientid", "0".into()), ("auth_xuid", "0".into()), ("user_type", if msa.is_some() { "msa" } else { "legacy" }.into()), ("version_type", v["type"].as_str().unwrap_or("release").into()), ("user_properties", "{}".into()),
        ("resolution_width", ww.clone()), ("resolution_height", wh.clone()), ("natives_directory", st(&nat)), ("launcher_name", "IslandMC".into()), ("launcher_version", env!("CARGO_PKG_VERSION").into()), ("classpath", cp.join(";")),
        ("library_directory", st(&meta::libs())), ("classpath_separator", ";".into()), ("quickPlayPath", "quickPlay/log.json".into()), ("quickPlaySingleplayer", w.world.clone()), ("quickPlayMultiplayer", full), ("quickPlayRealms", String::new()),
    ];
    let fill = |s: &str| {
        // один проход: подставленное значение само уже не раскрывается
        let (mut out, mut s) = (String::new(), s);
        while let Some(a) = s.find("${") {
            let Some(b) = s[a..].find('}') else { break };
            let k = &s[a + 2..a + b];
            out += &s[..a];
            match vars.iter().find(|x| x.0 == k) { Some(x) => out += &x.1, None => out += &s[a..=a + b] }
            s = &s[a + b + 1..];
        }
        out + s
    };
    let list = |l: &Value| -> Vec<String> {
        l.as_array().into_iter().flatten().filter(|x| x.is_string() || meta::allowed(&x["rules"], &feat)).flat_map(|x| {
            let y = if x.is_string() { x } else { &x["value"] };
            y.as_array().cloned().unwrap_or_else(|| vec![y.clone()])
        }).filter_map(|x| x.as_str().map(&fill)).collect()
    };
    let jv = java::major(&java::probe(&exe)?.0);
    if jv < want {
        r.say(&format!("Для Minecraft {ver} нужна Java {want}, а выбрана {jv}"), "warn");
    }
    let mem = o.n("MaxMemAlloc", 4096);
    let mut a = vec![format!("-Xms{}m", o.n("MinMemAlloc", 512).min(mem)), format!("-Xmx{mem}m")];
    if jv < 8 { a.push(format!("-XX:PermSize={}m", o.n("PermGen", 128))) }
    a.extend(["-Dfile.encoding=UTF-8", "-Dstdout.encoding=UTF-8", "-Dstderr.encoding=UTF-8"].map(String::from));
    a.extend(split(o.s("JvmArgs")));
    if w.prof {
        let p = root().join(settings()["JProfilerPath"].as_str().unwrap_or("")).join("bin").join("windows-x64").join("jprofilerti.dll");
        if !p.is_file() { return Err("В папке JProfiler нет его библиотеки".into()) }
        a.push(format!("-agentpath:{}=port={}", p.display(), o.n("JProfilerPort", 42042)));
    }
    if v["arguments"]["jvm"].is_array() {
        a.extend(list(&v["arguments"]["jvm"]));
    } else {
        // загрузчик к старой версии может добавить свои параметры Java, но не classpath
        a.extend(["-Djava.library.path=${natives_directory}", "-cp", "${classpath}"].map(&fill));
    }
    if logf.is_file() && log["argument"].is_string() {
        a.push(log["argument"].as_str().unwrap_or("").replace("${path}", &st(&logf)));
    }
    a.push(v["mainClass"].as_str().ok_or("В описании версии нет главного класса")?.into());
    if let Some(m) = v["minecraftArguments"].as_str() {
        a.extend(m.split(' ').filter(|x| !x.is_empty()).map(&fill));
        if !big { a.extend(["--width".into(), ww, "--height".into(), wh]) }
    } else {
        a.extend(list(&v["arguments"]["game"]));
    }
    if !w.server.is_empty() && !quick {
        a.extend(["--server".into(), host.into(), "--port".into(), port.into()]);
    }
    if !w.world.is_empty() && !quick {
        r.say("Сразу в мир умеют заходить только версии с 1.20, выберите его в меню игры", "warn");
    }
    if r.stop.load(Relaxed) {
        return Err(net::STOP.into());
    }
    if !o.s("PreLaunchCommand").is_empty() && !command(o.s("PreLaunchCommand"), i, &exe, r, o.b("LogPrePostOutput", true))? {
        return Err("Команда перед запуском закончилась с ошибкой, игра не запущена".into());
    }
    r.say(&format!("Игрок {name}, Java {jv}, память до {mem} МБ"), "");
    let mut c = match split(o.s("WrapperCommand")) {
        x if x.is_empty() => Command::new(&exe),
        x => { let mut c = Command::new(&x[0]); c.args(&x[1..]).arg(&exe); c }
    };
    // Windows не принимает строки длиннее 32 тысяч знаков, а Java с девятой версии читает параметры из файла
    let argf = i.dir.join("args.txt");
    let secret = token.len() > 20;
    let long: usize = a.iter().map(|x| x.len() + 3).sum();
    if jv >= 9 && long > 30_000 {
        let at = a.iter().position(|x| x == "-cp").ok_or("Слишком длинная команда запуска")?;
        let q = format!("\"{}\"", a[at + 1].replace('\\', "\\\\"));
        store::write_safe(&argf, format!("-cp\n{q}\n").as_bytes())?;
        a.splice(at..at + 2, [format!("@{}", argf.display())]);
    }
    c.args(&a).current_dir(&g).envs(env(i, &exe)).env_remove("_JAVA_OPTIONS").env_remove("JAVA_TOOL_OPTIONS").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(0x0800_0000);
    let since = store::now();
    let mut ch = c.spawn().map_err(|e| format!("Игра не запустилась: {e}"))?;
    let (so, se) = (ch.stdout.take(), ch.stderr.take());
    r.pid.store(ch.id(), Relaxed);
    *r.child.lock().unwrap() = Some(ch);
    if r.stop.load(Relaxed) {
        stop(i.id());
    }
    let _ = store::update(i.id(), |m| m["last"] = json!(since));
    emit(json!({"ev": "run", "id": i.id(), "on": true, "last": since}));
    crate::game_on();
    let _status = crate::discord::show(i, r.pid.load(Relaxed), since);
    let hide = if secret { token.clone() } else { String::new() };
    let r2 = r.clone();
    let h2 = hide.clone();
    let t = std::thread::spawn(move || if let Some(s) = se { listen(s, &r2, &h2, "error") });
    if let Some(s) = so {
        listen(s, r, &hide, "");
    }
    let _ = t.join();
    let code = loop {
        // замок на миг: иначе кнопка «Остановить» ждала бы выхода игры
        match r.child.lock().unwrap().as_mut().map(|c| c.try_wait()) {
            Some(Ok(Some(s))) => break s.code().unwrap_or(-1),
            Some(Ok(None)) => {}
            _ => break -1,
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let secs = (store::now() - since) / 1000;
    let _ = std::fs::remove_file(&argf);
    if settings()["RecordGameTime"] != false {
        let _ = store::update(i.id(), |m| m["time"] = json!(m["time"].as_i64().unwrap_or(0) + secs));
    }
    if !o.s("PostExitCommand").is_empty() {
        let _ = command(o.s("PostExitCommand"), i, &exe, r, o.b("LogPrePostOutput", true));
    }
    let crash = std::fs::read_dir(g.join("crash-reports")).into_iter().flatten().flatten().filter(|e| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.duration_since(std::time::UNIX_EPOCH).is_ok_and(|d| d.as_millis() as i64 >= since))).map(|e| e.file_name().to_string_lossy().into_owned()).next();
    Ok(Some(json!({"code": code, "secs": secs, "crash": crash})))
}

fn attr<'a>(s: &'a str, k: &str) -> &'a str {
    s.split_once(&format!("{k}=\"")).and_then(|x| x.1.split('"').next()).unwrap_or("")
}
/// Игра пишет журнал в XML log4j. Собираем событие целиком и превращаем в обычные строки.
fn listen(s: impl Read, r: &Run, hide: &str, kind: &str) {
    let mut b = BufReader::new(s);
    let (mut raw, mut ev) = (vec![], String::new());
    let clean = |s: &str| if hide.is_empty() { s.to_string() } else { s.replace(hide, "•••") };
    loop {
        raw.clear();
        match b.by_ref().take(1 << 20).read_until(b'\n', &mut raw) { Ok(0) | Err(_) => break, _ => {} }
        let l = String::from_utf8_lossy(&raw);
        let l = l.trim_end();
        if ev.is_empty() && !l.trim_start().starts_with("<log4j:Event") {
            if !l.is_empty() {
                r.say(&clean(l), kind);
            }
            continue;
        }
        ev += l;
        ev.push('\n');
        if !l.trim_end().ends_with("</log4j:Event>") && ev.len() < 4 << 20 {
            continue;
        }
        for (t, k) in event(&std::mem::take(&mut ev)) {
            r.say(&clean(&t), k);
        }
    }
    if !ev.is_empty() {
        r.say(&clean(&ev), kind);
    }
}
fn event(e: &str) -> Vec<(String, &'static str)> {
    let lv = attr(e, "level");
    let k = match lv { "WARN" => "warn", "ERROR" | "FATAL" => "error", _ => "" };
    let body = |tag: &str| e.split_once(&format!("<log4j:{tag}")).and_then(|x| x.1.split_once("<![CDATA[")).and_then(|x| x.1.split_once(&format!("]]></log4j:{tag}>"))).map(|x| x.0.replace("]]]]><![CDATA[>", "]]>"));
    let head = format!("[{}/{lv}] ", attr(e, "thread"));
    let mut v: Vec<_> = body("Message").unwrap_or_default().lines().enumerate().map(|(n, l)| (if n == 0 { format!("{head}{l}") } else { l.to_string() }, k)).collect();
    v.extend(body("Throwable").iter().flat_map(|t| t.lines()).filter(|l| !l.trim().is_empty()).map(|l| (l.to_string(), "error")));
    v
}

pub fn read_log(p: &Path) -> Res<String> {
    let b = std::fs::read(p).map_err(|e| disk(p, &e))?;
    let mut t = vec![];
    if b.starts_with(&[0x1f, 0x8b]) {
        flate2::read::MultiGzDecoder::new(&b[..]).take(20 << 20).read_to_end(&mut t).map_err(|e| disk(p, &e))?;
    } else {
        t = b[b.len().saturating_sub(20 << 20)..].to_vec();
    }
    Ok(String::from_utf8_lossy(&t).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn args() {
        assert_eq!(split(r#"-Xa "-Db=c d"  -e='f g' """#), ["-Xa", "-Db=c d", "-e=f g", ""]);
    }
    #[test]
    fn log_event() {
        let e = "<log4j:Event logger=\"x\" timestamp=\"1\" level=\"WARN\" thread=\"main\">\n  <log4j:Message><![CDATA[один\nдва]]></log4j:Message>\n<log4j:Throwable><![CDATA[java.E\n\tat a]]></log4j:Throwable>\n</log4j:Event>";
        let v = event(e);
        assert_eq!(v[0], ("[main/WARN] один".to_string(), "warn"));
        assert!(v.len() == 4 && v[1].0 == "два" && v[3].1 == "error");
    }
}
