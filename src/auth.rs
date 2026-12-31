//! Вход Microsoft по коду: Microsoft → Xbox → Minecraft. Пароль лаунчер не видит, ключи лежат на диске
//! зашифрованными Windows (DPAPI) и в интерфейс не передаются.
use crate::net::{self, Res};
use crate::store::{root, settings, write_safe};
use base64::Engine;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::*;

pub fn dpapi(b: &[u8], seal: bool) -> Option<Vec<u8>> {
    unsafe {
        let i = CRYPT_INTEGER_BLOB { cbData: b.len() as u32, pbData: b.as_ptr() as *mut u8 };
        let mut o = CRYPT_INTEGER_BLOB::default();
        if seal {
            CryptProtectData(&i, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut o).ok()?;
        } else {
            CryptUnprotectData(&i, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut o).ok()?;
        }
        let v = std::slice::from_raw_parts(o.pbData, o.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(o.pbData as _)));
        Some(v)
    }
}
static LOCK: Mutex<()> = Mutex::new(());
fn read() -> Vec<Value> {
    std::fs::read(root().join("accounts.bin")).ok().and_then(|b| dpapi(&b, false)).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
fn change(f: impl FnOnce(&mut Vec<Value>)) -> Res<()> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut l = read();
    f(&mut l);
    write_safe(&root().join("accounts.bin"), &dpapi(&serde_json::to_vec(&l).unwrap_or_default(), true).ok_or("Windows не смогла зашифровать вход")?)
}
/// То, что можно показать: без ключей.
pub fn shown() -> Vec<Value> {
    read().iter().map(|a| json!({"id": a["id"], "name": a["name"], "type": "msa", "skins": a["skins"], "capes": a["capes"]})).collect()
}
pub fn remove(id: &str) -> Res<()> {
    change(|l| l.retain(|a| a["id"] != id))
}
/// Есть ли на компьютере вход с купленной игрой: без него игра не запускается. После первого входа можно играть и без сети.
pub fn owned() -> bool {
    !read().is_empty()
}

fn post(url: &str, body: Value) -> Res<(u32, Value)> {
    let (c, b) = net::send("POST", url, &[("Content-Type", "application/json"), ("Accept", "application/json")], body.to_string().as_bytes())?;
    Ok((c, serde_json::from_slice(&b).unwrap_or_default()))
}
fn form(url: &str, f: &[(&str, &str)]) -> Res<(u32, Value)> {
    let b = f.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect::<Vec<_>>().join("&");
    let (c, b) = net::send("POST", url, &[("Content-Type", "application/x-www-form-urlencoded")], b.as_bytes())?;
    Ok((c, serde_json::from_slice(&b).unwrap_or_default()))
}
pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
/// Номер приложения IslandMC у Microsoft. Он не секретный: его видит каждый, кто входит.
const APP: &str = "7602a2b4-ccc2-4e87-81f9-e8643147d54a";
/// Свой номер из настроек, если он указан, иначе встроенный.
fn client() -> String {
    settings()["MSAClientID"].as_str().map(str::trim).filter(|x| x.len() == 36 && x.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')).unwrap_or(APP).to_string()
}
const MS: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/";

/// От ключа Microsoft до профиля игры.
fn enter(ms: &Value) -> Res<Value> {
    let t = ms["access_token"].as_str().ok_or("Microsoft не прислал ключ")?;
    let (c, x) = post("https://user.auth.xboxlive.com/user/authenticate", json!({"Properties": {"AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={t}")}, "RelyingParty": "http://auth.xboxlive.com", "TokenType": "JWT"}))?;
    if c != 200 {
        return Err(format!("Xbox не принял вход ({c})"));
    }
    let (c, s) = post("https://xsts.auth.xboxlive.com/xsts/authorize", json!({"Properties": {"SandboxId": "RETAIL", "UserTokens": [x["Token"]]}, "RelyingParty": "rp://api.minecraftservices.com/", "TokenType": "JWT"}))?;
    if c != 200 {
        return Err(match s["XErr"].as_u64() {
            Some(2148916233) => "У этого аккаунта Microsoft нет профиля Xbox. Создайте его на xbox.com и войдите снова".into(),
            Some(2148916235) => "Xbox недоступен в стране этого аккаунта".into(),
            Some(2148916236 | 2148916237) => "Xbox просит подтвердить возраст на xbox.com".into(),
            Some(2148916238) => "Это детский аккаунт: взрослый должен добавить его в семью Microsoft".into(),
            _ => format!("Xbox не пустил в Minecraft ({c})"),
        });
    }
    let hash = s["DisplayClaims"]["xui"][0]["uhs"].as_str().unwrap_or("");
    let (c, m) = post("https://api.minecraftservices.com/authentication/login_with_xbox", json!({"identityToken": format!("XBL3.0 x={hash};{}", s["Token"].as_str().unwrap_or(""))}))?;
    if c == 403 {
        return Err("Mojang ещё не разрешил этому приложению вход в Minecraft. Заявка подаётся на странице aka.ms/mce-reviewappid".into());
    }
    let tok = m["access_token"].as_str().filter(|_| c == 200).ok_or_else(|| format!("Minecraft не принял вход ({c})"))?;
    let p = profile(tok)?;
    Ok(json!({"id": p["id"], "name": p["name"], "skins": p["skins"], "capes": p["capes"], "token": tok, "till": crate::store::now() / 1000 + m["expires_in"].as_i64().unwrap_or(3600), "refresh": ms["refresh_token"]}))
}
fn profile(tok: &str) -> Res<Value> {
    let (c, b) = net::send("GET", "https://api.minecraftservices.com/minecraft/profile", &[("Authorization", &format!("Bearer {tok}"))], &[])?;
    match c {
        200 => serde_json::from_slice(&b).map_err(|_| "Mojang прислал непонятный профиль".into()),
        404 => Err("На этом аккаунте нет Minecraft: Java Edition".into()),
        _ => Err(format!("Профиль не открылся ({c})")),
    }
}
fn keep(a: Value) -> Res<()> {
    change(|l| {
        l.retain(|x| x["id"] != a["id"]);
        l.push(a);
    })
}

static TURN: AtomicU64 = AtomicU64::new(0);
pub fn cancel() {
    TURN.fetch_add(1, Relaxed);
}
/// Просит код и ждёт подтверждения в своём потоке. Итог приходит событием login.
pub fn begin() -> Res<Value> {
    let id = client();
    let turn = TURN.fetch_add(1, Relaxed) + 1;
    let (c, d) = form(&format!("{MS}devicecode"), &[("client_id", &id), ("scope", "XboxLive.signin offline_access")])?;
    let code = d["device_code"].as_str().filter(|_| c == 200).ok_or_else(|| format!("Microsoft не дал код: {}", d["error_description"].as_str().and_then(|x| x.lines().next()).unwrap_or("проверьте ID приложения")))?.to_string();
    let (mut gap, end) = (d["interval"].as_u64().unwrap_or(5), std::time::Instant::now() + std::time::Duration::from_secs(d["expires_in"].as_u64().unwrap_or(900)));
    std::thread::spawn(move || {
        let r = loop {
            std::thread::sleep(std::time::Duration::from_secs(gap));
            if TURN.load(Relaxed) != turn {
                return;
            }
            if std::time::Instant::now() > end {
                break Err("Код устарел, начните вход заново".to_string());
            }
            match form(&format!("{MS}token"), &[("client_id", &id), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("device_code", &code)]) {
                Ok((200, t)) => break enter(&t).and_then(|a| { let i = a["id"].clone(); keep(a).map(|_| i) }),
                Ok((_, e)) => match e["error"].as_str() {
                    Some("authorization_pending") => {}
                    Some("slow_down") => gap += 5,
                    Some("authorization_declined" | "access_denied") => break Err("Вход отклонён на странице Microsoft".into()),
                    Some("expired_token") => break Err("Код устарел, начните вход заново".into()),
                    x => break Err(format!("Microsoft не принял вход: {}", x.unwrap_or("без объяснения"))),
                },
                Err(_) => {} // сеть моргнула, код ещё годен
            }
        };
        crate::emit(match r { Ok(i) => json!({"ev": "login", "id": i, "acc": shown()}), Err(e) => json!({"ev": "login", "err": e}) });
    });
    Ok(json!({"code": d["user_code"], "url": "https://www.microsoft.com/link"}))
}

/// Свежий ключ игры. Старый живёт сутки, потом обновляется без участия человека.
pub fn token(id: &str) -> Res<Value> {
    let a = read().into_iter().find(|a| a["id"] == id).ok_or("Войдите в аккаунт заново")?;
    if a["till"].as_i64().unwrap_or(0) - 600 > crate::store::now() / 1000 {
        return Ok(a);
    }
    let (c, t) = form(&format!("{MS}token"), &[("client_id", &client()), ("grant_type", "refresh_token"), ("refresh_token", a["refresh"].as_str().unwrap_or("")), ("scope", "XboxLive.signin offline_access")])?;
    if c != 200 {
        return Err("Вход устарел: войдите через Microsoft заново".into());
    }
    let n = enter(&t)?;
    keep(n.clone())?;
    Ok(n)
}
pub fn refresh(id: &str) -> Res<()> {
    let mut a = token(id)?;
    let p = profile(a["token"].as_str().unwrap_or(""))?;
    for k in ["name", "skins", "capes"] {
        a[k] = p[k].clone();
    }
    keep(a)
}

pub fn set_skin(id: &str, png: &str, slim: bool) -> Res<()> {
    let png = base64::engine::general_purpose::STANDARD.decode(png.strip_prefix("data:image/png;base64,").ok_or("Нужен PNG")?).map_err(|_| "Скин повреждён")?;
    let a = token(id)?;
    let b = "islandmc-skin-7f3a91";
    let mut body = format!("--{b}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{}\r\n--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n", if slim { "slim" } else { "classic" }).into_bytes();
    body.extend(png);
    body.extend(format!("\r\n--{b}--\r\n").bytes());
    done(net::send("POST", "https://api.minecraftservices.com/minecraft/profile/skins", &[("Authorization", &format!("Bearer {}", a["token"].as_str().unwrap_or(""))), ("Content-Type", &format!("multipart/form-data; boundary={b}"))], &body)?, "Скин", id)
}
pub fn set_cape(id: &str, cape: &str) -> Res<()> {
    let a = token(id)?;
    let h = format!("Bearer {}", a["token"].as_str().unwrap_or(""));
    let u = "https://api.minecraftservices.com/minecraft/profile/capes/active";
    let r = if cape.is_empty() { net::send("DELETE", u, &[("Authorization", &h)], &[]) } else { net::send("PUT", u, &[("Authorization", &h), ("Content-Type", "application/json")], json!({"capeId": cape}).to_string().as_bytes()) };
    done(r?, "Плащ", id)
}
fn done(r: (u32, Vec<u8>), what: &str, id: &str) -> Res<()> {
    match r.0 {
        200..=204 => refresh(id),
        429 => Err("Слишком часто: Mojang просит подождать минуту".into()),
        c => Err(format!("{what} не принят Mojang ({c})")),
    }
}
/// Картинка скина или плаща с сервера Mojang, готовая для страницы.
pub fn texture(url: &str) -> Res<String> {
    let u = url.replace("http://", "https://");
    if net::host(&u) != "textures.minecraft.net" {
        return Err("Чужой адрес картинки".into());
    }
    Ok(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(net::get(&u)?)))
}

/// Номер игрока без входа: тот же, что даёт сама игра.
pub fn offline_uuid(name: &str) -> String {
    use md5::Digest;
    let mut h: [u8; 16] = md5::Md5::digest(format!("OfflinePlayer:{name}").as_bytes()).into();
    h[6] = h[6] & 0x0f | 0x30;
    h[8] = h[8] & 0x3f | 0x80;
    net::hex(&h)
}

#[cfg(test)]
mod tests {
    #[test]
    fn offline() {
        assert_eq!(super::offline_uuid("Notch"), "b50ad385829d3141a2167e7d7539ba7f");
        assert_eq!(super::dpapi(&super::dpapi(b"abc", true).unwrap(), false).unwrap(), b"abc");
    }
}
