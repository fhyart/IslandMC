//! Разбор вылета по журналу: известные причины и что с ними делать. Всё решается на компьютере, без сети.
use crate::net::Res;
use crate::store::{self, Inst};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::Read;

fn mid<'a>(s: &'a str, a: &str, b: &str) -> Option<&'a str> {
    let x = &s[s.find(a)? + a.len()..];
    Some(&x[..if b.is_empty() { x.len() } else { x.find(b)? }])
}
/// «mod 'Sodium' (sodium)» или просто «sodium»: имя и номер мода.
fn who(s: &str) -> (String, String) {
    let s = s.trim().trim_start_matches("mod ").trim();
    let id = mid(s, "(", ")").unwrap_or(s).trim_matches('\'').to_string();
    let name = mid(s, "'", "'").unwrap_or(&id).to_string();
    (name, id)
}
/// Номер мода из записи «sodium», «sodium.mixins.json» или «mixins.sodium.json».
fn stem(s: &str) -> String {
    let s = s.trim();
    s.split(['.', '-']).find(|x| !matches!(*x, "mixins" | "mixin" | "json" | "")).unwrap_or(s).to_string()
}
/// Номера модов сборки и их файлы.
pub fn ids(i: &Inst) -> HashMap<String, String> {
    let mut m = HashMap::new();
    for e in std::fs::read_dir(i.game().join("mods")).into_iter().flatten().flatten() {
        let f = e.file_name().to_string_lossy().into_owned();
        if !f.to_lowercase().ends_with(".jar") {
            continue;
        }
        let Ok(mut z) = crate::meta::open_zip(&e.path()) else { continue };
        let mut text = |n: &str| { let mut b = vec![]; z.by_name(n).ok()?.take(1 << 20).read_to_end(&mut b).ok()?; Some(String::from_utf8_lossy(&b).into_owned()) };
        if let Some(id) = text("fabric.mod.json").and_then(|t| serde_json::from_str::<Value>(&t.replace(['\n', '\r', '\t'], " ")).ok()).and_then(|v| v["id"].as_str().map(String::from)) {
            m.insert(id, f.clone());
        }
        for n in ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"] {
            for part in text(n).unwrap_or_default().split("[[mods]]").skip(1) {
                if let Some(id) = part.lines().map(str::trim).find(|l| l.starts_with("modId")).and_then(|l| l.split_once('=')).map(|(_, v)| v.split('#').next().unwrap_or("").trim().trim_matches(['"', '\'']).to_string()) {
                    m.insert(id, f.clone());
                }
            }
        }
    }
    m
}

struct Found<'a> {
    l: Vec<Value>,
    ids: &'a HashMap<String, String>,
}
impl Found<'_> {
    fn add(&mut self, t: String, s: &str, fix: Value) {
        if self.l.len() < 12 && !self.l.iter().any(|x| x["t"] == t.as_str()) {
            self.l.push(json!({"t": t, "s": s, "fix": fix}));
        }
    }
    /// Виноват мод: если его файл нашёлся, предлагаем выключить.
    fn blame(&mut self, t: String, s: &str, id: &str) {
        let f = match self.ids.get(id) { Some(f) => json!({"k": "off", "file": f}), None => json!({"k": "mods"}) };
        self.add(t, s, f);
    }
}

/// Причины по тексту журнала, самые верные первыми.
pub fn why(text: &str, loader: &str, ids: &HashMap<String, String>) -> Vec<Value> {
    let mut o = Found { l: vec![], ids };
    let low = text.to_lowercase();
    let has = |s: &str| low.contains(&s.to_lowercase());
    let lines: Vec<&str> = text.lines().collect();
    for (n, l) in lines.iter().enumerate() {
        // Fabric и Quilt: «Mod 'A' (a) 1.0 requires version 2 or later of mod 'B' (b), which is missing!»
        if let Some((a, r)) = l.split_once(" requires ").filter(|(a, _)| a.contains("Mod '") || a.contains("mod '")) {
            let (name, _) = who(&a[a.to_lowercase().find("mod '").unwrap_or(0) + 4..]);
            let (req, now) = r.split_once(", which is missing").map(|x| (x.0, None)).or_else(|| r.split_once(", but only the wrong version is present: ").map(|x| (x.0, Some(x.1.trim_end_matches('!'))))).unwrap_or(("", None));
            if let Some((v, t)) = req.rsplit_once(" of ") {
                let (tn, tid) = who(t);
                let v = v.trim_start_matches("version ").replace(" or later", " и новее").replace("any version", "").trim().to_string();
                let need = if v.is_empty() { String::new() } else { format!(" {v}") };
                if tid == "java" {
                    let k = v.split(|c: char| !c.is_ascii_digit()).next().and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
                    o.add(format!("Моду «{name}» нужна Java{need}"), "Включите в настройках «Выбирать Java самому лаунчеру»", json!({"k": "java", "v": k}));
                } else if tid == "minecraft" {
                    o.blame(format!("«{name}» сделан для другой версии игры: нужна Minecraft{need}"), "Поставьте версию мода для своей Minecraft или выключите его", &who(a.rsplit("od ").next().unwrap_or("")).1);
                } else if matches!(tid.as_str(), "fabricloader" | "quilt_loader") {
                    o.add(format!("«{name}» просит загрузчик новее: нужен{need}"), "Обновите загрузчик на странице «Версия»", json!({"k": "ver"}));
                } else if let Some(now) = now {
                    o.add(format!("«{name}» не подходит к «{tn}» {now}: нужна версия{need}"), "Обновите оба мода", json!({"k": "update"}));
                } else {
                    o.add(format!("Не хватает мода «{tn}»{need}: его просит «{name}»"), "Поставьте его с Modrinth", json!({"k": "find", "q": if tid == "fabric" { "fabric-api".into() } else { tid }}));
                }
            }
        }
        if let Some((a, b)) = l.split_once(" is incompatible with ").filter(|(a, _)| a.contains("od '")) {
            let (na, ia) = who(&a[a.find("od '").unwrap_or(0) + 3..]);
            let (nb, _) = who(b.split(", but").next().unwrap_or(b).rsplit(" of ").next().unwrap_or(""));
            o.blame(format!("Моды «{na}» и «{nb}» не работают вместе"), "Обновите оба, а если не поможет, выключите один из них", &ia);
        }
        // Forge и NeoForge: «Mod ID: 'jei', Requested by: 'x', Expected range: '[1,)', Actual version: '[MISSING]'»
        if let Some(id) = mid(l, "Mod ID: '", "'").filter(|_| l.contains("Requested by: '")) {
            let (by, range, now) = (mid(l, "Requested by: '", "'").unwrap_or(""), mid(l, "Expected range: '", "'").unwrap_or(""), mid(l, "Actual version: '", "'").unwrap_or(""));
            match id {
                "minecraft" => o.blame(format!("«{by}» сделан для другой версии игры: нужна Minecraft {range}"), "Поставьте версию мода для своей Minecraft или выключите его", by),
                "forge" | "neoforge" => o.add(format!("«{by}» просит другую версию загрузчика: {range}"), "Смените версию загрузчика на странице «Версия»", json!({"k": "ver"})),
                _ if now.contains("MISSING") => o.add(format!("Не хватает мода «{id}» {range}: его просит «{by}»"), "Поставьте его с Modrinth", json!({"k": "find", "q": id})),
                _ => o.add(format!("«{by}» не подходит к «{id}» {now}: нужна версия {range}"), "Обновите оба мода", json!({"k": "update"})),
            }
        }
        if let Some(a) = mid(l, "Could not execute entrypoint stage '", "").and_then(|x| mid(x, "provided by '", "'")) {
            o.blame(format!("Мод «{a}» сломался при запуске"), "Обновите его. Если не поможет, выключите", a);
        }
        if let Some(a) = mid(l, "(", ") has failed to load correctly").or_else(|| mid(l, "(", ") encountered an error")) {
            o.blame(format!("Мод «{a}» сломался при запуске"), "Обновите его. Если не поможет, выключите", a);
        }
        if l.contains("Mixin apply for mod ") || l.contains("Mixin transformation of ") || l.contains("Mixin apply failed ") || l.contains("InvalidInjectionException") || l.contains("InjectionError") {
            let a = mid(l, "from mod ", " ").or_else(|| mid(l, "Mixin apply for mod ", " ")).map(str::to_string).or_else(|| l.split_whitespace().find(|w| w.contains(".mixins.json") || w.contains("mixins.") && w.contains(".json")).map(|w| stem(w.trim_matches(['[', ']', '(', ')'])))).filter(|a| !a.is_empty() && a != "(unknown)");
            if let Some(a) = a {
                o.blame(format!("Мод «{a}» не смог встроиться в игру"), "Чаще всего он не подходит к версии игры или спорит с другим модом. Обновите его или выключите", &a);
            }
        }
        if l.contains("Found duplicate mods") || l.contains("Found a duplicate mod") || l.contains("DuplicateModsFoundException") {
            let f: Vec<&str> = lines[n..].iter().take(12).flat_map(|x| x.split(|c: char| c.is_whitespace() || ",'\"()[]".contains(c))).filter(|w| w.ends_with(".jar")).map(|w| w.rsplit(['/', '\\']).next().unwrap_or(w)).take(4).collect();
            o.add(if f.is_empty() { "Один и тот же мод стоит дважды".into() } else { format!("Один и тот же мод стоит дважды: {}", f.join(", ")) }, "Оставьте одну версию, остальные удалите", json!({"k": "mods"}));
        }
        if let Some(a) = mid(l, "class file version ", ".").and_then(|x| x.parse::<u64>().ok()).filter(|_| l.contains("UnsupportedClassVersionError") || l.contains("more recent version of the Java")) {
            o.add(format!("Нужна Java {} или новее", a.saturating_sub(44)), "Включите в настройках «Выбирать Java самому лаунчеру»", json!({"k": "java", "v": a.saturating_sub(44)}));
        }
        if let Some(a) = mid(l, "Suspected Mods: ", "").or_else(|| mid(l, "Suspected Mod: ", "")).filter(|a| !a.starts_with("NONE") && !a.trim().is_empty()) {
            let (name, id) = (a.split(['(', ',']).next().unwrap_or(a).trim(), mid(a, "(", ")").unwrap_or(""));
            o.blame(format!("Игра подозревает мод «{name}»"), "Обновите его. Если не поможет, выключите", id);
        }
    }
    if has("OutOfMemoryError") {
        o.add("Игре не хватило памяти".into(), "Поднимите «Память самое большее». С модами обычно хватает 4–6 ГБ", json!({"k": "mem"}));
    }
    if has("Could not reserve enough space") || has("insufficient memory for the Java Runtime") || has("Invalid maximum heap size") || has("error='The paging file is too small") {
        o.add("Компьютер не смог выделить столько памяти".into(), "Уменьшите «Память самое большее» или закройте другие программы", json!({"k": "mem"}));
    }
    if has("Unrecognized VM option") || has("Unrecognized option:") || has("Conflicting collector combinations") {
        let x = lines.iter().find_map(|l| mid(l, "Unrecognized VM option '", "'").or_else(|| mid(l, "Unrecognized option: ", ""))).unwrap_or("");
        o.add(format!("Java не понимает параметр {x}").trim().into(), "Исправьте «Параметры Java» в настройках", json!({"k": "javaset"}));
    }
    if ["atio6axx", "atig6pxx", "nvoglv", "ig9icd", "ig11icd", "ig12icd", "igxelp", "ig75icd", "ig4icd", "ig8icd"].iter().any(|d| has(d)) && (has("EXCEPTION_ACCESS_VIOLATION") || has("Problematic frame")) {
        o.add("Упал драйвер видеокарты".into(), "Обновите драйвер с сайта Intel, AMD или NVIDIA. Если стоят шейдеры, попробуйте без них", Value::Null);
    }
    if has("GLFW error 65542") || has("GLFW error 65543") || has("does not appear to support OpenGL") || has("Pixel format not accelerated") {
        o.add("Видеокарта не дала игре OpenGL".into(), "Поставьте драйвер с сайта производителя видеокарты, стандартный драйвер Windows не подходит", Value::Null);
    }
    if !matches!(loader, "fabric" | "quilt") && (has("ClassNotFoundException: net.fabricmc") || has("NoClassDefFoundError: net/fabricmc")) {
        o.add("Среди модов есть моды для Fabric, а сборка на другом загрузчике".into(), "Уберите их или создайте сборку на Fabric", json!({"k": "mods"}));
    }
    if matches!(loader, "fabric" | "quilt") && (has("ClassNotFoundException: net.minecraftforge") || has("NoClassDefFoundError: net/minecraftforge") || has("NoClassDefFoundError: net/neoforged")) {
        o.add("Среди модов есть моды для Forge, а сборка на Fabric".into(), "Уберите их или создайте сборку на Forge или NeoForge", json!({"k": "mods"}));
    }
    if has("zip END header not found") || has("ZipException") || has("Error reading zip file") || has("invalid LOC header") {
        let f = lines.iter().filter(|l| l.contains("ip")).flat_map(|l| l.split(|c: char| c.is_whitespace() || "'\"()[]".contains(c))).find(|w| w.ends_with(".jar")).map(|w| w.rsplit(['/', '\\']).next().unwrap_or(w));
        o.add(match f { Some(f) => format!("Файл {f} повреждён"), None => "Один из файлов повреждён".into() }, "Удалите его и скачайте снова", json!({"k": "mods"}));
    }
    if has("session.lock") && (has("already locked") || has("another process")) {
        o.add("Мир уже открыт другой игрой".into(), "Закройте вторую игру или программу, которая держит папку мира", Value::Null);
    }
    if has("There is not enough space on the disk") || has("Недостаточно места на диске") || has("No space left on device") {
        o.add("На диске кончилось место".into(), "Освободите несколько гигабайт и запустите снова", Value::Null);
    }
    if has("Invalid session") || has("Status: 401") && has("sessionserver") {
        o.add("Вход в аккаунт устарел".into(), "Войдите через Microsoft снова", json!({"k": "login"}));
    }
    if has("Failed to validate datapacks") || has("Failed to load level") || has("Exception reading") && has("level.dat") {
        o.add("Мир не загрузился".into(), "Верните его из копии на странице «Миры»", json!({"k": "worlds"}));
    }
    for (k, t) in [("Ticking entity", "Игру роняет существо в мире"), ("Exception ticking world", "Ошибка в самом мире"), ("Ticking block entity", "Игру роняет блок в мире")] {
        if has(&format!("Description: {k}")) || has(&format!("Description: {}", k.to_lowercase())) {
            let who = lines.iter().find_map(|l| mid(l, "Entity Type: ", "").or_else(|| mid(l, "Name: ", " //"))).unwrap_or("").trim().to_string();
            let at = lines.iter().find_map(|l| mid(l, "Entity's Exact location: ", "").or_else(|| mid(l, "Block location: World: ", ","))).unwrap_or("").trim().to_string();
            o.add(format!("{t}{}{}", if who.is_empty() { String::new() } else { format!(": {who}") }, if at.is_empty() { String::new() } else { format!(", место {at}") }), "Верните копию мира или выключите мод, который это добавляет", json!({"k": "worlds"}));
        }
    }
    o.l
}
/// Последние отчёт о вылете и журнал сборки одним текстом: для разбора и для вопроса к ИИ.
pub fn report(i: &Inst, crash: &str) -> Res<String> {
    if crash.is_empty() {
        return Ok(String::new());
    }
    crate::launch::read_log(&i.game().join("crash-reports").join(store::leaf(crash)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(log: &str, loader: &str) -> Vec<String> {
        why(log, loader, &HashMap::from([("badmod".to_string(), "bad-1.jar".to_string())])).iter().map(|x| format!("{} [{}{}]", x["t"].as_str().unwrap(), x["fix"]["k"].as_str().unwrap_or(""), ["q", "v", "file"].iter().filter(|k| !x["fix"][**k].is_null()).map(|k| format!(" {}", x["fix"][*k].to_string().trim_matches('"'))).collect::<String>())).collect()
    }
    #[test]
    fn fabric() {
        assert_eq!(t("\t - Mod 'Sodium Extra' (sodium-extra) 0.6.0 requires version 0.6.0 or later of sodium, which is missing!\n - Mod 'Sodium Extra' (sodium-extra) 0.6.0 requires version 0.6.0 or later of sodium, which is missing!", "fabric"), ["Не хватает мода «sodium» 0.6.0 и новее: его просит «Sodium Extra» [find sodium]"]);
        assert_eq!(t(" - Mod 'Iris' (iris) 1.8.0 requires any version of mod 'Fabric API' (fabric-api), which is missing!", "fabric"), ["Не хватает мода «Fabric API»: его просит «Iris» [find fabric-api]"]);
        assert_eq!(t(" - Mod 'Iris' (iris) 1.8.0 requires version 0.6.x of mod 'Sodium' (sodium), but only the wrong version is present: 0.5.8!", "fabric"), ["«Iris» не подходит к «Sodium» 0.5.8: нужна версия 0.6.x [update]"]);
        assert_eq!(t(" - Mod 'Bad' (badmod) 1 requires version 1.21.1 of 'Minecraft' (minecraft), but only the wrong version is present: 1.21.4!", "fabric"), ["«Bad» сделан для другой версии игры: нужна Minecraft 1.21.1 [off bad-1.jar]"]);
        assert_eq!(t(" - Mod 'Bad' (badmod) 1 requires version 25 or later of 'OpenJDK 64-Bit Server VM' (java), but only the wrong version is present: 21!", "fabric"), ["Моду «Bad» нужна Java 25 и новее [java 25]"]);
        assert_eq!(t(" - Mod 'Bad' (badmod) 1 is incompatible with any version of mod 'OptiFabric' (optifabric), but a matching version is present: 1.13!", "fabric"), ["Моды «Bad» и «OptiFabric» не работают вместе [off bad-1.jar]"]);
        assert_eq!(t("java.lang.RuntimeException: Could not execute entrypoint stage 'client' due to errors, provided by 'badmod' at 'x.Y'!", "fabric"), ["Мод «badmod» сломался при запуске [off bad-1.jar]"]);
    }
    #[test]
    fn forge() {
        assert_eq!(t("Missing or unsupported mandatory dependencies:\n\tMod ID: 'geckolib', Requested by: 'mobs', Expected range: '[4.4,)', Actual version: '[MISSING]'\n\tMod ID: 'jei', Requested by: 'x', Expected range: '[19,)', Actual version: '15.2'\n\tMod ID: 'minecraft', Requested by: 'badmod', Expected range: '[1.20,1.21)', Actual version: '1.21.1'", "forge"), ["Не хватает мода «geckolib» [4.4,): его просит «mobs» [find geckolib]", "«x» не подходит к «jei» 15.2: нужна версия [19,) [update]", "«badmod» сделан для другой версии игры: нужна Minecraft [1.20,1.21) [off bad-1.jar]"]);
        assert_eq!(t("[main/ERROR] Found duplicate mods:\n\tMod ID: 'jei' from mod files: jei-1.jar, jei-2.jar", "forge"), ["Один и тот же мод стоит дважды: jei-1.jar, jei-2.jar [mods]"]);
        assert_eq!(t("Caused by: java.lang.NoClassDefFoundError: net/fabricmc/api/ModInitializer", "neoforge"), ["Среди модов есть моды для Fabric, а сборка на другом загрузчике [mods]"]);
    }
    #[test]
    fn machine() {
        assert_eq!(t("Exception java.lang.UnsupportedClassVersionError: net/minecraft/client/main/Main has been compiled by a more recent version of the Java Runtime (class file version 65.0), this version recognizes up to 61.0", ""), ["Нужна Java 21 или новее [java 21]"]);
        assert_eq!(t("java.lang.OutOfMemoryError: Java heap space", ""), ["Игре не хватило памяти [mem]"]);
        assert_eq!(t("Unrecognized VM option 'UseFoo'\nError: Could not create the Java Virtual Machine.", ""), ["Java не понимает параметр UseFoo [javaset]"]);
        assert_eq!(t("# EXCEPTION_ACCESS_VIOLATION (0xc0000005)\n# Problematic frame:\n# C  [atio6axx.dll+0x1]", ""), ["Упал драйвер видеокарты []"]);
        assert_eq!(t("Mixin apply for mod badmod failed badmod.mixins.json:Foo from mod badmod -> net.minecraft.X", "fabric"), ["Мод «badmod» не смог встроиться в игру [off bad-1.jar]"]);
        assert_eq!(t("Description: Ticking entity\nEntity Type: minecraft:zombie (net.X)\nEntity's Exact location: 1.50, 64.00, 2.50", ""), ["Игру роняет существо в мире: minecraft:zombie (net.X), место 1.50, 64.00, 2.50 [worlds]"]);
    }
    #[test]
    fn quiet_when_fine() {
        assert!(t("[main/INFO] Loading 45 mods\n[Render thread/WARN] Missing sound for event\n[main/INFO] Stopping!", "fabric").is_empty());
    }
}
