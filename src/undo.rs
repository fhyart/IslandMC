//! Откат обновлений: заменённые файлы лежат в папке сборки previous\<время>\ вместе с записью, откуда они.
use crate::net::{disk, Res};
use crate::store::{self, now, slurp, write_json, Inst, OFF};
use crate::win;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const KEEP: usize = 5;
fn base(i: &Inst) -> PathBuf {
    i.dir.join("previous")
}
/// Записи об обновлениях, новые первыми.
fn sets(i: &Inst) -> Vec<(PathBuf, Value)> {
    let mut v: Vec<_> = std::fs::read_dir(base(i)).into_iter().flatten().flatten().filter_map(|e| Some((e.path(), slurp(&e.path().join("undo.json"))?))).collect();
    v.sort_by_key(|x| -x.1["time"].as_i64().unwrap_or(0));
    v
}

pub struct Set {
    dir: PathBuf,
    rec: Value,
}
impl Set {
    pub fn new(i: &Inst, kind: &str, world: &str) -> Self {
        let t = now();
        Set { dir: base(i).join(t.to_string()), rec: json!({"time": t, "type": kind, "world": world, "items": []}) }
    }
    /// Убирает прежний файл из игры сюда. `key` и `src`: его запись в mods.json.
    pub fn keep(&mut self, file: &Path, key: &str, src: &Value) -> Res<()> {
        std::fs::create_dir_all(&self.dir).map_err(|e| disk(&self.dir, &e))?;
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        std::fs::rename(file, self.dir.join(&name)).map_err(|e| disk(file, &e))?;
        if let Some(l) = self.rec["items"].as_array_mut() {
            l.push(json!({"file": name, "key": key, "src": src}));
        }
        // запись сразу на диск: обрыв посередине не потеряет уже убранное
        write_json(&self.dir.join("undo.json"), &self.rec)
    }
    pub fn done(self, i: &Inst) {
        for (d, _) in sets(i).into_iter().skip(KEEP) {
            let _ = win::recycle(&d);
        }
    }
}
/// Что вернётся по кнопке.
pub fn last(i: &Inst) -> Value {
    sets(i).first().map_or(Value::Null, |(_, r)| json!({"time": r["time"], "type": r["type"], "world": r["world"], "names": r["items"].as_array().into_iter().flatten().map(|x| if x["src"]["name"].is_string() { x["src"]["name"].clone() } else { x["file"].clone() }).collect::<Vec<_>>()}))
}
pub fn back(i: &Inst) -> Res<usize> {
    let (dir, r) = sets(i).into_iter().next().ok_or("Возвращать нечего")?;
    let d = i.folder(r["type"].as_str().unwrap_or(""), r["world"].as_str().unwrap_or(""))?;
    let items = r["items"].as_array().cloned().unwrap_or_default();
    if let Some(x) = items.iter().find(|x| !dir.join(x["file"].as_str().unwrap_or("?")).is_file()) {
        return Err(format!("Прежний файл пропал: {}", x["file"].as_str().unwrap_or("")));
    }
    for x in &items {
        let (file, key, p) = (store::leaf(x["file"].as_str().unwrap_or(""))?, x["key"].as_str().unwrap_or(""), &x["src"]["p"]);
        let pre = &key[..key.rfind('/').map_or(0, |n| n + 1)];
        let now: Vec<String> = store::sources(i).iter().filter(|(k, v)| v["p"] == *p && k.strip_prefix(pre).is_some_and(|r| !r.contains('/'))).map(|(k, _)| k.clone()).collect();
        for k in &now {
            let n = &k[pre.len()..];
            win::recycle(&d.join(n))?;
            win::recycle(&d.join(format!("{n}{OFF}")))?;
        }
        win::recycle(&d.join(file))?;
        std::fs::rename(dir.join(file), d.join(file)).map_err(|e| disk(&d.join(file), &e))?;
        store::set_sources(i, |m| {
            now.iter().for_each(|k| { m.shift_remove(k); });
            m.insert(key.to_string(), x["src"].clone());
        })?;
    }
    let _ = std::fs::remove_dir_all(&dir); // своя папка, в ней осталась только запись
    Ok(items.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn there_and_back() {
        let d = std::env::temp_dir().join(format!("sun-undo-{}", std::process::id()));
        let i = Inst { dir: d.clone(), meta: json!({"id": "x"}) };
        let m = i.game().join("mods");
        std::fs::create_dir_all(&m).unwrap();
        std::fs::write(m.join("a-1.jar.disabled"), "старый").unwrap();
        let old = json!({"p": "AAA", "vid": "1", "name": "Мод"});
        let mut s = Set::new(&i, "mod", "");
        s.keep(&m.join("a-1.jar.disabled"), "mods/a-1.jar", &old).unwrap();
        s.done(&i);
        std::fs::write(m.join("a-2.jar"), "новый").unwrap();
        store::set_sources(&i, |x| { x.insert("mods/a-2.jar".into(), json!({"p": "AAA", "vid": "2"})); }).unwrap();
        assert_eq!(last(&i)["names"][0], "Мод");
        assert_eq!(back(&i).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(m.join("a-1.jar.disabled")).unwrap(), "старый");
        assert!(!m.join("a-2.jar").exists() && store::sources(&i)["mods/a-1.jar"]["vid"] == "1" && store::sources(&i).len() == 1);
        assert!(last(&i).is_null() && back(&i).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }
}
