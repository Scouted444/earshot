# Earshot

![The Earshot card in light and dark, showing AirPods Pro with their battery levels](docs/card.png)

AirPods on Windows, without the dropouts. A tray app that shows the battery card when your
AirPods connect and works around the ways Windows loses them.

Works with Windows 10 (1809 or newer) and Windows 11, 64-bit.

## Install

Download **Earshot-Setup.exe** from the [latest release](https://github.com/Scouted444/earshot/releases/latest)
and open it. It installs for you only, so it doesn't need an administrator. Running a newer one updates in
place and keeps your settings. If Windows shows a blue "protected your PC" box, that's because the file isn't
signed: choose More info, then Run anyway.

**Earshot.exe** is the same app without installing. `Earshot-Setup.exe --silent` installs with no window.

To remove it, use Settings, Apps, Installed apps. That also puts back the Bluetooth power and microphone
settings it changed.

## What it does about dropouts

| Problem | Fix |
| --- | --- |
| Windows closes the sound link after a quiet spell and clips the next sound | Plays silence to hold it open, and lets go after 5 silent minutes so the PC can sleep |
| Still "connected", but the sound has frozen | Notices when the output stops, or when the buds report nothing is arriving, and starts the connection over, up to 3 times in 5 minutes |
| The connection drops | Reconnects with growing pauses, then waits up to 30 minutes for them to come back in range |
| Windows powers down the Bluetooth radio | Turns that off (needs administrator permission once; switching it off restores your old settings) |
| Some Bluetooth adapters can't keep AAC sound steady with AirPods | Switches Windows to SBC (needs administrator permission and a restart; switching it off puts AAC back) |
| They connect with sound but no microphone | Asks Windows for the microphone again, then restarts the link once nothing is playing |
| You can't tell which app switched them to call quality | The card names the app using the mic |
| Something it can't detect | **Reset sound** on the card or the tray menu |

It won't reconnect if the AirPods are in the case, playing from your phone, or if you pressed Disconnect.

## Working out a fault

Settings, **Open log**. It lists every connection change with the signal strength, the app using the mic,
and your Bluetooth adapter's driver version. It stays on your PC.

## What it can't do

- Stereo sound and the microphone at once. Bluetooth Classic has no mode for it, so sound drops to call
  quality while an app is recording.
- Noise control modes. Those use a Bluetooth channel that Windows only opens to kernel drivers, and
  64-bit Windows only loads kernel drivers signed through Microsoft.
- Exact battery. AirPods broadcast it in steps of 10%.
- Weak signal. If the list says "Weak signal", move closer or move the Bluetooth adapter.

## Build

    rustup target add x86_64-pc-windows-gnu      # on Linux, with mingw-w64 installed
    cargo build --release --target x86_64-pc-windows-gnu

On Windows, `cargo build --release` is enough. `cargo test --lib` runs the connection tests anywhere.
`cargo run --features demo -- --demo` shows the card without any AirPods.

The installer and the app are the same file: it installs when its name contains "Setup". The app goes in
`%LOCALAPPDATA%\Programs\Earshot`; settings and the log are in `%APPDATA%\Earshot`.

Pictures: see [CREDITS.txt](CREDITS.txt). The AirPods Max model is for non-commercial use only.
The code is MIT licensed.
