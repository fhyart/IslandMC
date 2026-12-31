#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Лаунчер IslandMC: окно на Win32, интерфейс в WebView2, вся работа с диском и сетью здесь.
mod ai;
mod auth;
mod backup;
mod cmd;
mod code;
mod crash;
mod discord;
mod drop;
mod java;
mod launch;
mod meta;
mod nbt;
mod net;
mod pack;
mod ping;
mod store;
mod undo;
mod update;
mod win;

use serde_json::{json, Value};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::Mutex;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{w, Interface, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::CreateSolidBrush;
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::*;

const NAME: &str = "IslandMC";
const HOST: &str = "https://launcher.sunshine/";
const WM_JS: u32 = WM_APP;
const WM_GAME: u32 = WM_APP + 1;

static WND: AtomicIsize = AtomicIsize::new(0);
/// Окно закрыли, пока шла игра: ждём её конца, чтобы записать время.
static LEAVE: AtomicBool = AtomicBool::new(false);
/// Новая версия уже на месте: закрываемся и открываем её.
static AGAIN: AtomicBool = AtomicBool::new(false);
static ARGS: Mutex<Vec<String>> = Mutex::new(vec![]);
thread_local! {
    static WV: RefCell<Option<(ICoreWebView2Controller, ICoreWebView2, ICoreWebView2Environment)>> = const { RefCell::new(None) };
}

pub fn main_window() -> HWND {
    HWND(WND.load(Relaxed) as _)
}
/// Событие для страницы из любого потока.
pub fn emit(v: Value) {
    let b = Box::into_raw(Box::new(v.to_string()));
    unsafe {
        if PostMessageW(Some(main_window()), WM_JS, WPARAM(0), LPARAM(b as isize)).is_err() {
            drop(Box::from_raw(b));
        }
    }
}
pub fn restart() {
    AGAIN.store(true, Relaxed);
    unsafe { let _ = PostMessageW(Some(main_window()), WM_CLOSE, WPARAM(0), LPARAM(0)); }
}
pub fn game_on() {
    unsafe { let _ = PostMessageW(Some(main_window()), WM_GAME, WPARAM(1), LPARAM(0)); }
}
pub fn game_over() {
    unsafe { let _ = PostMessageW(Some(main_window()), WM_GAME, WPARAM(0), LPARAM(0)); }
}
/// Что запустить по ярлыку: отдаётся странице один раз.
pub fn take_args() -> Value {
    let a = std::mem::take(&mut *ARGS.lock().unwrap());
    let g = |k: &str| a.iter().find_map(|x| x.strip_prefix(k)).unwrap_or("").to_string();
    if g("--launch=").is_empty() { Value::Null } else { json!({"id": g("--launch="), "server": g("--server="), "world": g("--world=")}) }
}
fn fatal(msg: &str) -> ! {
    unsafe { MessageBoxW(None, &HSTRING::from(msg), &HSTRING::from(NAME), MB_ICONERROR) };
    std::process::exit(1)
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let args: Vec<String> = std::env::args().skip(1).collect();
        let key = store::root().to_string_lossy().to_lowercase().bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
        let class = HSTRING::from(format!("SunLauncher_{key:x}"));
        // одна папка данных, одно окно: второй запуск передаёт ярлык первому
        let one = CreateMutexW(None, false, &HSTRING::from(format!("Local\\SunLauncher_{key:x}")));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            for _ in 0..60 {
                if let Ok(h) = FindWindowW(&class, None) {
                    let u: Vec<u16> = args.join("\n").encode_utf16().collect();
                    let cd = COPYDATASTRUCT { dwData: 1, cbData: (u.len() * 2) as u32, lpData: u.as_ptr() as *mut _ };
                    let _ = SetForegroundWindow(h);
                    let mut r = 0usize;
                    SendMessageTimeoutW(h, WM_COPYDATA, WPARAM(0), LPARAM(&cd as *const _ as isize), SMTO_ABORTIFHUNG, 5000, Some(&mut r));
                    if r == 1 {
                        return;
                    }
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            fatal(store::say("Лаунчер уже запущен, но не отвечает. Закройте его в диспетчере задач и попробуйте снова.", "The launcher is already running but does not respond. Close it in Task Manager and try again."));
        }
        if let Err(e) = std::fs::create_dir_all(store::root()) {
            fatal(&format!("{}\n{e}", store::say("Не получается писать в папку лаунчера. Перенесите её туда, где есть доступ, например на диск D.", "The launcher cannot write to its folder. Move it somewhere writable, for example to drive D.")));
        }
        store::load();
        std::thread::spawn(update::clean);
        *ARGS.lock().unwrap() = args;

        let inst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let icon = |n: i32| LoadImageW(Some(inst), PCWSTR(1 as _), IMAGE_ICON, n, n, LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_default();
        let wc = WNDCLASSEXW { cbSize: size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wndproc), hInstance: inst, lpszClassName: PCWSTR(class.as_ptr()), hbrBackground: CreateSolidBrush(COLORREF(0x2a1a14)), hCursor: LoadCursorW(None, IDC_ARROW).unwrap(), hIcon: icon(32), hIconSm: icon(16), ..Default::default() };
        RegisterClassExW(&wc);
        let win = &store::cfg()["win"];
        let g = |k: usize| win[k].as_i64().unwrap_or(0) as i32;
        let k = GetDpiForSystem().max(96) as i32;
        let (mut x, mut y, mut cw, mut ch) = (CW_USEDEFAULT, CW_USEDEFAULT, 1280 * k / 96, 840 * k / 96);
        let rc = RECT { left: g(0) + 40, top: g(1) + 5, right: g(0) + g(2) - 40, bottom: g(1) + 40 };
        if g(2) > 400 && g(3) > 300 && !windows::Win32::Graphics::Gdi::MonitorFromRect(&rc, windows::Win32::Graphics::Gdi::MONITOR_DEFAULTTONULL).is_invalid() {
            (x, y, cw, ch) = (g(0), g(1), g(2), g(3));
        }
        let h = CreateWindowExW(WINDOW_EX_STYLE(0), &class, &HSTRING::from(NAME), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, x, y, cw, ch, None, None, Some(inst), None).unwrap_or_else(|e| fatal(&format!("{}: {e}", store::say("Не удалось создать окно", "Could not create the window"))));
        WND.store(h.0 as isize, Relaxed);
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
        let quiet = std::env::var_os("SUN_TEST").is_some();
        let _ = ShowWindow(h, if quiet { SW_SHOWNOACTIVATE } else if win[4] == true { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        web(h);
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        if AGAIN.load(Relaxed) {
            if let Ok(h) = one { let _ = CloseHandle(h); }
            if let Ok(p) = std::env::current_exe() {
                if std::process::Command::new(&p).spawn().is_err() {
                    fatal(store::say("Новая версия установлена. Откройте лаунчер снова.", "The new version is installed. Open the launcher again."));
                }
            }
        }
    }
}

fn text(f: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>) -> String {
    let mut p = PWSTR::null();
    if f(&mut p).is_err() || p.is_null() {
        return String::new();
    }
    unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s
    }
}

unsafe fn web(h: HWND) {
    let opts = CoreWebView2EnvironmentOptions::default();
    let s = store::settings();
    let mut extra = String::from("--disable-features=msSmartScreenProtection");
    if s["ProxyType"] == "HTTP" {
        let a: String = s["ProxyAddr"].as_str().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || ".-".contains(*c)).collect();
        extra += &format!(" --proxy-server={a}:{}", s["ProxyPort"].as_u64().unwrap_or(8080));
    } else if s["ProxyType"] == "None" {
        extra += " --no-proxy-server";
    }
    if let Some(p) = std::env::var("SUN_TEST").ok().and_then(|p| p.parse::<u16>().ok()) {
        extra += &format!(" --remote-debugging-port={p}");
    }
    opts.set_additional_browser_arguments(extra);
    opts.set_language("ru".into());
    let opts: ICoreWebView2EnvironmentOptions = opts.into();
    let no = |e: &windows::core::Error| -> ! { fatal(&format!("{}\n{e}", store::say("Не запустился WebView2, на нём работает окно лаунчера. Он есть в Windows 11, а для Windows 10 ставится с сайта Microsoft.", "WebView2 did not start, and the launcher window needs it. Windows 11 has it, for Windows 10 install it from the Microsoft site."))) };
    let made = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |r, env| {
        let env = match (r, env) { (Ok(()), Some(e)) => e, (r, _) => no(&r.err().unwrap_or(E_POINTER.into())) };
        let e2 = env.clone();
        env.CreateCoreWebView2Controller(h, &CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |r, c| {
            let c = match (r, c) { (Ok(()), Some(c)) => c, (r, _) => no(&r.err().unwrap_or(E_POINTER.into())) };
            if let Err(e) = ready(h, c, e2) {
                no(&e);
            }
            Ok(())
        })))
    }));
    if let Err(e) = CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &HSTRING::from(store::root().join("webview").as_os_str()), &opts, &made) {
        no(&e);
    }
}

unsafe fn ready(h: HWND, c: ICoreWebView2Controller, env: ICoreWebView2Environment) -> windows::core::Result<()> {
    let wv = c.CoreWebView2()?;
    let s = wv.Settings()?;
    let dev = cfg!(debug_assertions) || std::env::var_os("SUN_TEST").is_some();
    s.SetAreDevToolsEnabled(dev)?;
    s.SetAreDefaultContextMenusEnabled(false)?;
    s.SetIsStatusBarEnabled(false)?;
    s.SetIsZoomControlEnabled(false)?;
    s.SetAreHostObjectsAllowed(false)?;
    let mut t = 0i64;
    wv.AddWebResourceRequestedFilter(&HSTRING::from(format!("{HOST}*")), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
    let e2 = env.clone();
    wv.add_WebResourceRequested(&WebResourceRequestedEventHandler::create(Box::new(move |_, a| {
        let Some(a) = a else { return Ok(()) };
        let u = text(|p| a.Request().and_then(|r| r.Uri(p)));
        let (code, kind, body) = serve(u.strip_prefix(HOST).unwrap_or(""));
        let head = format!("Content-Type: {kind}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline' https://fonts.googleapis.com; font-src https://fonts.gstatic.com; img-src 'self' https: data: blob:; connect-src https:; base-uri 'none'; form-action 'none'; frame-src 'none'\r\n");
        a.SetResponse(&e2.CreateWebResourceResponse(SHCreateMemStream(Some(&body)).as_ref(), code, w!("OK"), &HSTRING::from(head))?)
    })), &mut t)?;
    wv.add_WebMessageReceived(&WebMessageReceivedEventHandler::create(Box::new(move |_, a| {
        let Some(a) = a else { return Ok(()) };
        // слушаем только собственную страницу
        if !text(|p| a.Source(p)).starts_with(HOST) {
            return Ok(());
        }
        let Ok(v) = serde_json::from_str::<Value>(&text(|p| a.WebMessageAsJson(p))) else { return Ok(()) };
        let mut v = v;
        if v["c"] == "drop" {
            // настоящие пути знает только WebView2, странице он их не показывает
            v["a"] = json!(dropped(&a));
        }
        std::thread::spawn(move || {
            let n = v["n"].clone();
            let r = std::panic::catch_unwind(|| cmd::run(v["c"].as_str().unwrap_or(""), &v["a"])).unwrap_or_else(|_| Err("Внутренняя ошибка лаунчера".into()));
            emit(match r { Ok(x) => json!({"n": n, "r": x}), Err(e) => json!({"n": n, "e": e}) });
        });
        Ok(())
    })), &mut t)?;
    wv.add_NavigationStarting(&NavigationStartingEventHandler::create(Box::new(|_, a| {
        if let Some(a) = a {
            if !text(|p| a.Uri(p)).starts_with(HOST) {
                a.SetCancel(true)?;
            }
        }
        Ok(())
    })), &mut t)?;
    wv.add_NewWindowRequested(&NewWindowRequestedEventHandler::create(Box::new(|_, a| {
        if let Some(a) = a {
            a.SetHandled(true)?;
            let u = text(|p| a.Uri(p));
            std::thread::spawn(move || win::browse(&u));
        }
        Ok(())
    })), &mut t)?;
    wv.add_ProcessFailed(&ProcessFailedEventHandler::create(Box::new(|v, _| { if let Some(v) = v { let _ = v.Reload(); } Ok(()) })), &mut t)?;
    c.cast2()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 255, R: 0x14, G: 0x1a, B: 0x2a })?;
    WV.with(|w| *w.borrow_mut() = Some((c, wv.clone(), env)));
    fit(h);
    wv.Navigate(&HSTRING::from(HOST))
}
fn dropped(a: &ICoreWebView2WebMessageReceivedEventArgs) -> Vec<String> {
    let mut v = vec![];
    let _ = (|| -> windows::core::Result<()> {
        unsafe {
            let l = a.cast::<ICoreWebView2WebMessageReceivedEventArgs2>()?.AdditionalObjects()?;
            let mut n = 0;
            l.Count(&mut n)?;
            for k in 0..n {
                if let Ok(f) = l.GetValueAtIndex(k)?.cast::<ICoreWebView2File>() {
                    v.push(text(|p| f.Path(p)));
                }
            }
        }
        Ok(())
    })();
    v
}
trait Cast2 {
    fn cast2(&self) -> windows::core::Result<ICoreWebView2Controller2>;
}
impl Cast2 for ICoreWebView2Controller {
    fn cast2(&self) -> windows::core::Result<ICoreWebView2Controller2> {
        windows::core::Interface::cast(self)
    }
}

/// Страница и скриншоты сборок: https://launcher.sunshine/shot/<сборка>/<файл>
fn serve(u: &str) -> (i32, &'static str, Vec<u8>) {
    if u.is_empty() || u == "index.html" {
        return (200, "text/html; charset=utf-8", include_bytes!("../ui.html").to_vec());
    }
    let un = |s: &str| {
        let b = s.as_bytes();
        let (mut o, mut i) = (vec![], 0);
        while i < b.len() {
            match (b[i] == b'%').then(|| s.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok()) { Some(x) => { o.push(x); i += 3 } None => { o.push(b[i]); i += 1 } }
        }
        String::from_utf8_lossy(&o).into_owned()
    };
    // имя берём из адреса: страница просит картинку раньше, чем сохранятся настройки
    if let Some(f) = u.strip_prefix("bg/") {
        if let Some(b) = store::leaf(f).ok().filter(|f| f.starts_with("background-")).and_then(|f| std::fs::read(store::root().join(f)).ok()) {
            return (200, match f.rsplit('.').next() { Some("png") => "image/png", Some("webp") => "image/webp", _ => "image/jpeg" }, b);
        }
    }
    let p: Vec<&str> = u.split('/').collect();
    if let ["shot", id, f] = p[..] {
        let f = un(f);
        if let (Ok(i), Ok(f)) = (store::find(id), store::leaf(&f)) {
            let low = f.to_lowercase();
            if low.ends_with(".png") || low.ends_with(".jpg") {
                if let Ok(b) = std::fs::read(i.game().join("screenshots").join(f)) {
                    return (200, if low.ends_with(".png") { "image/png" } else { "image/jpeg" }, b);
                }
            }
        }
    }
    (404, "text/plain", vec![])
}

fn fit(h: HWND) {
    WV.with(|w| if let Some((c, ..)) = &*w.borrow() {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(h, &mut r);
            // свёрнутое окно не тратит видеокарту: она нужна игре
            let _ = c.SetIsVisible(!IsIconic(h).as_bool() && IsWindowVisible(h).as_bool());
            if r.right > 0 && r.bottom > 0 {
                let _ = c.SetBounds(r);
            }
        }
    })
}
fn keep_place(h: HWND) {
    let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    if unsafe { GetWindowPlacement(h, &mut p) }.is_ok() {
        let r = p.rcNormalPosition;
        let mut c = store::cfg();
        if c.is_object() {
            c["win"] = json!([r.left, r.top, r.right - r.left, r.bottom - r.top, p.showCmd == SW_SHOWMAXIMIZED.0 as u32]);
            let _ = store::set_cfg(c);
        }
    }
}

extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_SIZE | WM_SHOWWINDOW => { fit(h); if m == WM_SIZE { return LRESULT(0) } }
            WM_MOVE => WV.with(|w| if let Some((c, ..)) = &*w.borrow() { let _ = c.NotifyParentWindowPositionChanged(); }),
            WM_GETMINMAXINFO => {
                let k = GetDpiForWindow(h).max(96) as i32;
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: 480 * k / 96, y: 600 * k / 96 };
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(h, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                return LRESULT(0);
            }
            WM_SETFOCUS => WV.with(|w| if let Some((c, ..)) = &*w.borrow() { let _ = c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC); }),
            WM_JS => {
                let s = *Box::from_raw(lp.0 as *mut String);
                // ответ может прийти до готовности страницы только на закрытии: тогда он уже не нужен
                let v = WV.with(|w| w.borrow().as_ref().map(|x| x.1.clone()));
                if let Some(v) = v { let _ = v.PostWebMessageAsJson(&HSTRING::from(s)); }
                return LRESULT(0);
            }
            WM_GAME => {
                let idle = launch::running().is_empty();
                if wp.0 == 1 && store::settings()["HideInGame"] != false {
                    let _ = ShowWindow(h, SW_SHOWMINNOACTIVE);
                } else if wp.0 == 0 && idle {
                    if LEAVE.load(Relaxed) {
                        let _ = DestroyWindow(h);
                    } else if IsIconic(h).as_bool() && store::settings()["HideInGame"] != false {
                        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                    }
                }
                return LRESULT(0);
            }
            WM_COPYDATA => {
                let c = &*(lp.0 as *const COPYDATASTRUCT);
                if c.dwData == 1 && c.cbData < 64 * 1024 {
                    let n = c.cbData as usize / 2;
                    let s = if n == 0 { String::new() } else { String::from_utf16_lossy(std::slice::from_raw_parts(c.lpData as *const u16, n)) };
                    LEAVE.store(false, Relaxed);
                    let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
                    *ARGS.lock().unwrap() = s.lines().map(str::to_string).collect();
                    let a = take_args();
                    if a.is_object() {
                        emit(json!({"ev": "args", "a": a}));
                    }
                }
                return LRESULT(1);
            }
            WM_CLOSE => {
                keep_place(h);
                if launch::running().is_empty() {
                    let _ = DestroyWindow(h);
                } else {
                    LEAVE.store(true, Relaxed);
                    let _ = ShowWindow(h, SW_HIDE);
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                WV.with(|w| if let Some((c, ..)) = w.borrow_mut().take() { let _ = c.Close(); });
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}
