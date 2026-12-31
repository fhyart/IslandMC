//! Замена крейта windows-link для сборки без Visual Studio.
//! Оригинал использует raw-dylib, которому в gnu-тулчейне нужен ассемблер `as.exe`, а в rustup его нет.
//! Здесь build.rs сам делает библиотеки импорта по экспорту системных DLL.
#![no_std]

#[macro_export]
macro_rules! link {
    ($library:literal $abi:literal $($link_name:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "dylib", modifiers = "+verbatim")]
        extern $abi {
            $(#[link_name=$link_name])?
            pub fn $($function)*;
        }
    )
}