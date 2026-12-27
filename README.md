# pad-kontrol

Hold a key and your Windows laptop's touchpad becomes a control pad. Let go and it is a normal touchpad again.

![The on-screen pad: volume, brightness, buttons and video scrubbing](docs/preview.png)

| Where | Move | What it does |
|---|---|---|
| Right edge | up / down | Volume |
| Left edge | up / down | Screen brightness |
| Bottom edge | left / right | Back / forward in a video (arrow keys) |
| Top strip | slide, then lift | Runs the button you stopped on |

Pull your finger to the lower half of the pad to cancel a button. The pointer stays still while the pad is open.
The screens are in Turkish.

## Inspired by ZincWolf Trackpad

The idea comes from [ZincWolf Trackpad](https://zincwolf.app/trackpad), a Mac app by Vivek Gowda S. If you have a Mac,
use that one: it does more, such as drawing shapes to run actions.

I wanted the same thing on my own laptop, so this is a version adapted for Windows. It is written from scratch in Rust,
uses none of the original's code or artwork, and is not affiliated with or endorsed by ZincWolf.

## Install

You need Windows 11 on a laptop with a Precision Touchpad.

1. Download the zip from the [Releases](../../releases) page.
2. Unzip it to a folder you will keep, and run `pad-kontrol.exe`. No admin rights needed.

The program is not signed, so Windows may show a warning the first time. If you would rather not trust a download, build
it yourself (see [Development](#development)).

It sits next to the clock as a turquoise icon. To start it with Windows, and to undo that, run this in the
same folder:

```
powershell -ExecutionPolicy Bypass -File otomatik-baslat.ps1
powershell -ExecutionPolicy Bypass -File otomatik-baslat.ps1 -Kaldir
```

The script warns you if other accounts on the computer can change that folder. If you share the computer, move the folder
to a place only you can write to.

## Choose your own key and buttons

The default key is **Right Ctrl**. To change it, click the tray icon, pick *Paneli açan tuşu değiştir* and press the key
you want. You can use Right Ctrl, Right Shift, Caps Lock, Menu, Scroll Lock, Insert, Home, End, Page Up, Page Down or
F1 to F24. Keys you need for typing are refused.

- A short press still does the key's own job, so Caps Lock keeps working. Holding it opens the pad.
- With Right Ctrl or Right Shift, shortcuts such as Right Ctrl + C keep working.

Everything else is in `config.toml` (tray icon, *Ayarları aç*). It is created next to the program on the first run and
read again a few seconds after you save it. The buttons on the top strip are yours to change, from 1 to 8 of them:

```toml
[[buton]]
ad = "Task view"
ikon = "E7C4"            # a Segoe Fluent Icons code
eylem = "win+tab"        # a shortcut, "ac:program.exe arguments", "sessiz" (mute), "oynat" (play/pause), "sonraki" or "onceki"
```

A bare name such as `notepad.exe` is looked up in Windows, never in the folder pad-kontrol sits in. For any other
program write the full path in single quotes: `'ac:C:\Tools\program.exe'`.

Edge widths, sensitivity and colours are there too. [varsayilan.toml](varsayilan.toml) has all settings with comments.

If AutoHotkey already uses Caps Lock as a layer key, set `caps_baska_programda = true`. The app then only watches Caps
Lock, and your Caps shortcuts keep working.

## When something goes wrong

**Hold the key and press Esc to quit at once.**

The app listens to the keyboard and mouse, so a bug here is annoying: an early version could leave a key stuck or keep jumping
to the desktop. These rules came out of that:

- Every key it sends is pressed and released in one go, and real key releases are never blocked.
- One button per press of the key, so a shaky touch cannot repeat a command.
- Palms, extra fingers and fingers that were already on the pad are ignored.
- `pad-kontrol.exe --deneme` is a trial mode: you see the pad, but no commands are sent.
- `pad-kontrol.log` records what the app decided. It never records the keys you type, and nothing leaves your computer.
  The log of the previous run is kept as `pad-kontrol.onceki.log`.

## Limits

- Windows does not pass key presses to it while a window running as administrator is in front.
- With Right Ctrl or Right Shift as the key, that key does not combine with a mouse: use the left one for Ctrl + click,
  Shift + click and Ctrl + scroll.
- Brightness works on the built-in screen only.
- If the touchpad is missing or turned off, it says so after 30 seconds and keeps waiting for it.
- It closes itself when a program listed under `[guvenlik]` starts. Valorant is on the list, because its anti-cheat is
  strict about programs that listen to input. I cannot promise how any anti-cheat will react.
- Tested on one laptop, an ASUS ROG Strix (G733PZ).

## Development

You need [Rust](https://rustup.rs) and the Visual Studio C++ build tools.

```
git clone https://github.com/LogStormKing/pad-kontrol
cd pad-kontrol
cargo build --release
cargo test
target\release\pad-kontrol.exe --onizleme some-folder
```

The last line saves pictures of the on-screen pad. The key handling is a small state machine in `src/keys.rs`, tested
with 30,000 random key sequences, including ones where Windows loses events.

A plain release build contains the path of your user folder. To build an exe for sharing, without it, run
`powershell -ExecutionPolicy Bypass -File surum-derle.ps1`.

## License

[MIT](LICENSE)
