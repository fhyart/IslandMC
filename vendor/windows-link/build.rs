use std::{env, fs, path::PathBuf};

// DLL, которые упоминаются во включённых возможностях крейта windows.
const DLLS: &[&str] = &[
    "kernel32", "user32", "gdi32", "advapi32", "ole32", "oleaut32", "combase", "shell32", "shlwapi", "dwmapi",
    "comctl32", "uxtheme", "msimg32", "opengl32", "propsys", "shcore", "comdlg32", "ntdll", "userenv", "cfgmgr32",
    "fontsub", "t2embed", "avrt", "urlmon", "cabinet", "imm32", "version", "wintrust", "bcrypt", "crypt32", "winhttp", "dnsapi", "windowscodecs", "ktmw32", "txfw32", "clfsw32", "wofutil", "virtdisk", "netapi32",
    "bcp47mrm", "normaliz", "elscore", "usp10", "icuuc", "icuin", "icu",
    "oledlg", "oleacc", "rtworkq", "windows.ui", "hlink", "shdocvw", "rpcrt4", "psapi", "gdiplus",
];
// Наборы API: настоящая DLL с теми же функциями (через kernel32 они доступны как пересылки).
const SETS: &[(&str, &str)] = &[
    ("api-ms-win-core-winrt-l1-1-0", "combase"),
    ("api-ms-win-core-winrt-string-l1-1-0", "combase"),
    ("api-ms-win-core-winrt-string-l1-1-1", "combase"),
    ("api-ms-win-core-winrt-error-l1-1-0", "combase"),
    ("api-ms-win-core-winrt-error-l1-1-1", "combase"),
    ("api-ms-win-core-synch-l1-2-0", "kernel32"),
    ("api-ms-win-core-wow64-l1-1-1", "kernel32"),
    ("api-ms-win-core-handle-l1-1-0", "kernel32"),
    ("api-ms-win-core-marshal-l1-1-0", "combase"),
    ("api-ms-win-core-path-l1-1-0", "kernel32"),
    ("api-ms-win-core-libraryloader-l2-1-0", "kernel32"),
    ("api-ms-win-shcore-stream-winrt-l1-1-0", "shcore"),
    ("api-ms-win-core-winrt-registration-l1-1-0", "combase"),
    ("api-ms-win-core-psm-appnotify-l1-1-0", "kernel32"), // не используются, нужен только файл
    ("api-ms-win-core-psm-appnotify-l1-1-1", "kernel32"),
    ("api-ms-win-security-base-l1-2-2", "kernel32"),
    ("infocardapi", "kernel32"), ("cryptnet", "cryptnet"), ("cryptxml", "cryptxml"), ("bcryptprimitives", "bcryptprimitives"), ("ncrypt", "ncrypt"), ("mssign32", "mssign32"),
    ("api-ms-win-core-memory-l1-1-3", "kernel32"),
    ("api-ms-win-core-memory-l1-1-4", "kernel32"),
    ("api-ms-win-core-memory-l1-1-5", "kernel32"),
    ("api-ms-win-core-memory-l1-1-6", "kernel32"),
    ("api-ms-win-core-memory-l1-1-7", "kernel32"),
    ("api-ms-win-core-memory-l1-1-8", "kernel32"),
    ("api-ms-win-core-sysinfo-l1-2-0", "kernel32"), ("api-ms-win-core-sysinfo-l1-2-3", "kernel32"), ("api-ms-win-core-sysinfo-l1-2-4", "kernelbase"), ("api-ms-win-core-sysinfo-l1-2-6", "kernelbase"), ("ntdllk", "ntdll"),
    ("mrmsupport", "kernel32"), ("dflayout", "kernel32"),
    ("api-ms-win-core-state-helpers-l1-1-0", "kernelbase"),
    ("api-ms-win-core-ioring-l1-1-0", "kernelbase"), // не используются, нужен только файл
    ("api-ms-win-core-file-fromapp-l1-1-0", "kernelbase"),
    ("api-ms-win-shcore-scaling-l1-1-0", "shcore"),
    ("api-ms-win-shcore-scaling-l1-1-1", "shcore"),
    ("api-ms-win-shcore-scaling-l1-1-2", "shcore"),
];

/// Имена экспортируемых функций DLL.
fn exports(data: &[u8]) -> Vec<String> {
    use object::read::pe::PeFile64;
    let pe = PeFile64::parse(data).unwrap();
    let Ok(Some(t)) = pe.export_table() else { return vec![] };
    t.name_iter().filter_map(|(p, _)| t.name_from_pointer(p).ok()).filter_map(|n| String::from_utf8(n.to_vec()).ok())
        // только обычные имена: C++-имена с ? и @ нам не нужны
        .filter(|n| n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).collect()
}

fn main() {
    use implib::{Flavor, ImportLibrary, MachineType};
    let sys = PathBuf::from(env::var("SystemRoot").unwrap()).join("System32");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    for (name, real) in DLLS.iter().map(|d| (*d, *d)).chain(SETS.iter().copied()) {
        let Ok(data) = fs::read(sys.join(format!("{real}.dll"))) else { continue };
        let def = format!("LIBRARY {real}.dll\nEXPORTS\n{}\n", exports(&data).join("\n"));
        let mut lib = vec![];
        ImportLibrary::new(&def, MachineType::AMD64, Flavor::Gnu)
            .and_then(|l| l.write_to(&mut std::io::Cursor::new(&mut lib)))
            .unwrap_or_else(|e| panic!("{real}: {e}"));
        // имя «x.dll», потому что крейты просят библиотеку именно с таким именем (+verbatim)
        fs::write(out.join(format!("{name}.dll")), lib).unwrap();
    }
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rerun-if-changed=build.rs");
}