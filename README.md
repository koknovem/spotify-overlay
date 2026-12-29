# Spotify Overlay

Windows 11 desktop lyrics overlay. It follows Spotify playback and shows synced lyrics from LRCLIB.

The app is a native Rust overlay. It does not bundle Chromium.

The Spotify login is stored in `%APPDATA%\spotify-overlay\.tokens.json`. After the first connect, later launches reuse that session.

## Download

Download [Spotify Overlay Setup 1.0.4.exe](https://github.com/koknovem/spotify-overlay/releases/download/v1.0.4/Spotify.Overlay.Setup.1.0.4.exe) from the [latest release](https://github.com/koknovem/spotify-overlay/releases/latest), then run it.

## Build

```powershell
cd native
cargo build --release
& "$env:LOCALAPPDATA\electron-builder\Cache\nsis\nsis-3.0.4.1\makensis.exe" installer.nsi
```

The installer is written to `native/dist/Spotify Overlay Setup 1.0.4.exe`.

If the app is already installed, the installer asks whether to update or remove it. Uninstall from the Start menu, Windows Settings, or `Uninstall.exe` in the install folder.

The shareable installer does not include a personal Spotify login. Each person connects their own account. Add `http://127.0.0.1:8787/redirect` to the Spotify app redirect URLs before sending it out. If the Spotify app is still in development mode, add each recipient as an allowed user.

## Use

The overlay stays above the Windows taskbar. The top bar appears while the pointer is over the overlay, and hides when the pointer leaves. Drag the top bar to move the window. Drag the corner lines to resize it. Lyric text is centered at the top of the window. Lyric text size follows the window size and the longest line in the current song, so it stays steady while the lyrics change. Clicks on empty overlay space pass through to the windows underneath. The title bar, Settings, Close, and resize edges still capture the mouse. The top bar lists the lyric versions fetched for the current song, and the first version is used by default. The current lyric fills as the song plays, and lines slide when the lyric changes. Lyric glyphs have a thin contrasting outline so they stay readable at low background opacity. When the pointer is over the overlay, a border in the opposite of the lyric text color outlines the window so the interactive area stays visible. Settings can change background opacity from 0% to 100%, the number of lyric lines, the text color, and bold text. While Settings is open, the window uses 100% opacity so the controls stay easy to see. Done restores the saved background opacity. If the window is smaller than the settings panel, it temporarily enlarges and then restores the saved size.
