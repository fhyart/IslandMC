# IslandMC

A free Minecraft: Java Edition launcher for Windows, written in Rust. [Описание на русском](README.ru.md)

![Home screen](docs/home.jpg)

> **NOT AN OFFICIAL MINECRAFT PRODUCT. NOT APPROVED BY OR ASSOCIATED WITH MOJANG OR MICROSOFT.**

## What it does

- **Instances.** Separate game folders with their own version, mods, settings, notes and play time
- **Mod loaders.** Fabric, Quilt, NeoForge and Forge
- **Modrinth.** Search and install mods, modpacks, resource packs, shaders and data packs, together with the mods they depend on
- **Files.** Worlds, servers, screenshots, live game log and crash reports in one place
- **Java.** Finds a suitable Java on the computer or installs Eclipse Temurin
- **Import and export.** `.mrpack` files and MultiMC / Prism archives
- **Account.** Microsoft sign-in, 3D skin preview, skins and capes
- **Backups.** Worlds are backed up before launch and before mod updates, and an update of mods can be undone with one click
- **Crash analysis.** Known causes are explained in plain words. If you add your own AI key, the log can be sent to that AI, only when you click
- **Sharing.** A short code recreates an instance with the same version and Modrinth files
- **Drag and drop.** Mods, packs, worlds, modpacks, skins and background pictures
- **Your server.** Player count and a Join button on the home page
- **Extras.** English and Russian interface, your own background, Discord status, updates from GitHub

![Instances](docs/builds.jpg)
![Modrinth](docs/modrinth.jpg)

## Accounts and ownership

- IslandMC launches the game only after a Microsoft sign-in with an account that owns Minecraft: Java Edition. After the first sign-in the game can also be played offline
- Sign-in uses the Microsoft device code flow: you enter a code on microsoft.com, and the launcher never sees or asks for your password
- Tokens are encrypted with Windows DPAPI and stay on your computer
- Game files are downloaded from Mojang servers, loaders from their official repositories, mods from Modrinth

**Current status.** Access to the Minecraft API for this application is awaiting approval by Mojang. Until it is granted, sign-in cannot be completed and the game cannot be launched. Everything else works.

## Install

1. Download `IslandMC-0.2.0.zip` from [Releases](../../releases)
2. Unpack it into its own folder and run `IslandMC.exe`. Keep `WebView2Loader.dll` next to it

Windows 10 or 11, 64-bit, with [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (already part of Windows 11). The program is not code-signed, so Windows SmartScreen may show a warning. All data is stored in the `data` folder next to the program.

## Build

You need Rust with the `x86_64-pc-windows-gnu` toolchain and Node.js.

```powershell
.\build.ps1
```

The result appears in `dist`. Tests: `.\cargo.ps1 test`.

| Folder | Contents |
|---|---|
| `src` | Rust core: window, downloads, loaders, Java, sign-in, game launch |
| `ui` | Interface: HTML, CSS and JavaScript without frameworks |
| `vendor/windows-link` | Import libraries for the GNU toolchain |

## Not supported yet

- CurseForge modpacks

## License

Copyright © 2026 fhyart. All rights reserved. The source code is published for reading and review.

Minecraft is a trademark of Mojang Synergies AB. The background art was rendered for this project and contains no Mojang textures.