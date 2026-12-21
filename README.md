# TouchDeck

A portable Rust controller for x64 Windows 10 and 11 laptops with a Windows Precision Touchpad. One executable, no driver installation. The executable starts in the OFF state.

## Run

1. Extract the Windows ZIP to a writable folder. Open it in File Explorer.
2. Press **Win+R**, enter `ms-settings:devices-touchpad`, then press **Enter**.
3. Keep **Touchpad** on. Choose **Most sensitive**. Clear all **Taps** checkboxes, **Drag two fingers to scroll** and **Pinch to zoom**. Set **Swipes** and **Taps** to **Nothing** under both **Three-finger gestures** and **Four-finger gestures**. Disable any custom gestures.
4. In the extracted folder, type `powershell` in the address bar and press **Enter**.
5. Run `.\touchdeck.exe`. Focus the game, lift all fingers and press **F8**. Use **Fn+F8** if the laptop uses media keys by default.
6. Press **F8** to switch off or **F9** to quit. Restore your previous Windows gesture settings manually when done.

## Controls

| Touch | Result |
| --- | --- |
| One finger anywhere in the left half | Hold left mouse until the last left finger lifts |
| One finger in the right half | Move that finger to aim |
| A second right finger | Hold right mouse and keep aiming with the first |
| One left plus two right | Hold both buttons and keep aiming |
| Lift the aiming finger | Transfer aiming to a remaining right finger without a position jump |
| Change foreground window | Release held inputs and switch off. Press F8 again in the game |

Rest fingers on the surface without depressing the click mechanism. Each contact keeps its starting action even across the divider. The first aiming finger controls motion so a resting second finger cannot halve the speed or pull the cursor sideways. When two arrive together, the leftmost takes aim. Two or more aiming contacts hold right mouse. The pad must report at least three simultaneous intentional contacts for the full combination.

## Known limits

- While ON, the mouse hook blocks ordinary mouse input from other devices and software, including a USB mouse. It cannot filter another application's independent Raw Input stream. Shell and vendor gestures can bypass the hook. Windows can silently remove a delayed hook. Toggle off and back on to reinstall it.
- Output uses relative Win32 SendInput events. Games that require physical-device input or reject synthetic input may ignore them or still receive native motion. Try disabling in-game **Raw Input** if available. Use the same standard privilege level for the game and TouchDeck. Follow the game's input rules.
- Palm rejection relies on firmware confidence. A rejected finger stays ignored until it lifts. An unusual HID descriptor, firmware that stops reporting stationary contacts, or fewer than three visible contacts can reduce functionality. Driver resets and disconnects may require restarting TouchDeck.
- The recovery helper can retry releases after the controller exits. Killing both processes, a blocked desktop, a privilege boundary, or a game that ignores releases can still leave a held state. See emergency recovery below.
- The binary is unsigned. This project has no measured hardware latency or confirmed game compatibility. The physical tests below require a real Windows machine.

## Check your pad

Run these separately in PowerShell with the controller closed.

| Command | Function |
| --- | --- |
| `.\touchdeck.exe --list` | Show pad indices, HID report IDs, slots per packet and detected physical size |
| `.\touchdeck.exe --monitor` | Print live contacts, coordinates, confidence, predicted mouse buttons and movement. Windows retains normal mouse control. Press Ctrl+C to end |
| `.\touchdeck.exe --check` | Validate configuration and start the independent recovery process without touching the pad or sending clicks |
| `.\touchdeck.exe --release` | Emergency mouse and configured key releases only. Lift all fingers and release physical keys first |

In monitor mode, look for `L=true R=true` and changing deltas when moving the first right finger with the other two resting. A report with one slot can still carry a three-contact frame across three packets. A persistent `palm` means the driver reports low confidence. Try a lighter fingertip contact. If several pads appear, choose the one whose contact output follows the built-in surface using the `device` setting.

### Emergency recovery

Press **F9** or focus the PowerShell window and press **Ctrl+C**. If both processes have stopped but a button still appears held, release all physical inputs, then run `.\touchdeck.exe --release`. This sends up events for left, right, middle and the keys in the current configuration. It refuses to compete with a live controller or recovery process. If a game keeps its own stale button state, switch away and back or restart that game.

## Tune the controls

The first normal launch creates `touchdeck.ini` beside the executable. Edit it in a text editor, save as UTF-8 and restart. The example includes optional rectangles. No extra zones are enabled by default.

| Setting | Default | Range and effect |
| --- | --- | --- |
| `split` | 50 | 1–99, percentage occupied by the left side |
| `speed` | 12 | 0.01–200 relative mouse counts per mm, before Windows and game scaling |
| `acceleration` | 0 | 0–5. Gain increases linearly with finger speed up to 300 mm/s. A setting of 1 doubles gain at that speed |
| `right_multiplier` | 1 | 0.01–5 while right mouse is held |
| `slow_multiplier` | 0.35 | 0.01–1 while a slow zone is held |
| `invert_y` | false | Set to true to reverse vertical movement |
| `width_mm`, `height_mm` | 0 | Automatic per axis. Enter a measured dimension of 10–600 mm to override it. If unavailable, estimates are 105 and 65 mm |
| `timeout_ms` | 500 | 100–3000. Release after this many ms without a complete frame. Longer values prolong a missed release |
| `device` | 0 | Zero-based index from --list. Recheck after hardware changes |

For consistent desktop speed, turn off **Enhance pointer precision** in Mouse Properties and keep pointer speed at the middle setting. In-game sensitivity can also scale motion.

### Extra zones

Use up to 32 lines of `zone = left,top,right,bottom,action`. Coordinates run from 0 to 100, starting at the top left. Left and top edges are included. Right and bottom edges are excluded except at 100. The first matching line wins. The rest of the pad keeps the normal split.

```ini
zone = 0,0,15,18,middle
zone = 15,0,30,18,key:r
zone = 30,0,50,18,slow
zone = 92,0,100,20,wheel_up
zone = 92,80,100,100,wheel_down
```

Actions include `aim`, `left`, `right`, `middle`, `slow`, `ignore`, `wheel_up`, `wheel_down`, `key:a` through `key:z`, `key:0` through `key:9`, `key:space`, `key:shift` and `key:ctrl`. Keyboard positions follow physical US QWERTY scan codes. Wheel zones send one detent per new touch. Two zones can own the same button without an early release. Avoid pressing a physical key while its virtual equivalent is held.

## GitHub Actions

1. Extract the source ZIP. Commit its contents to the root of a GitHub repository, including `.github/workflows/windows.yml`, `Cargo.toml` and `Cargo.lock`. Preserve the folder structure.
2. Push the commit. Select **Actions → Windows release** and open the run. You can also select **Run workflow** on the default branch.
3. Download **TouchDeck-windows-x64** under **Artifacts** and extract it.

The job uses a Windows runner and Rust 1.90.0 MSVC. It checks formatting, lints the code, runs tests, builds the release executable and starts the helper with `--check` before uploading the ZIP. The manually supplied cross-build uses the x64 GNU target. Different toolchains produce different hashes. The release ZIP contains the SHA-256 digest of its own executable in `SHA256.txt`.

## How the controller works

- `src/hid.rs` maps report IDs, HID data indices and finger link collections to typed contact frames. It respects the RAWHID stride and packet count, includes lift records, and waits for all contacts in hybrid reports. It discards unfinished frames on a new count, a mismatched scan time or a late continuation.
- `src/engine.rs` assigns actions by contact ID, keeps the primary aim finger stable and converts motion into millimetres independently per axis. It carries fractional mouse counts across frames. It rebases on handoff, a jump over 30 mm, or a long sample gap.
- `src/output.rs` computes edges once per frame. It publishes possible down states before insertion, retains a conservative mask on a partial write and clears ownership only on confirmed release.
- `src/windows/` receives background digitizer page 0x0D, usage 0x05 via Raw Input. It parses cached HID capabilities using hid.dll. Complete frames go directly to one SendInput batch when output changes. The 16 ms idle wait wakes immediately for messages. A dedicated mouse hook thread passes the program's tagged events while playing. No registry settings are modified.
- The controller drops its mouse filter and requests releases on deactivation, focus loss, device removal, shutdown and error. It stops on an input queue over 150 ms behind. The hook stops blocking if its one-second lease lapses. A second copy of the same EXE runs without a console, watches the owner process handle and checks a shared heartbeat. After a 1.5-second stall it requests a stop and attempts releases. After owner death it retries blocked releases for about 30 seconds. An absolute guarantee requires cooperation from Windows and the receiving game.

## Verification

The portable tests exercise gesture combinations, handoffs, signed axes, differing units, scan-time wrap, packet slicing and assembly, stale frames, invalid configurations and interrupted output transactions. A deterministic 20,000-frame test varies contact order and lifetimes. Windows-only tests cover HID range expansion, input encoding and a separate test process exiting without destructors. The guard test records simulated releases and exercises a retry without sending mouse events.

For a physical test, use monitor mode first. Then in an offline practice window try both button orders, cross the split, lift the primary finger, hold still for several seconds and try F8, focus loss, Ctrl+C and closing the console. Check normal mouse movement and button state after each exit. Test each game's handling separately.

## API references

- Microsoft [Windows Precision Touchpad collection](https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/touchpad-windows-precision-touchpad-collection) and [hybrid reports](https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/selecting-packet-reporting-modes-in-multitouch-devices)
- Microsoft [Raw Input registration flags](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-rawinputdevice), [RAWINPUTHEADER](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-rawinputheader) and [HidP_GetData](https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/hidpi/nf-hidpi-hidp_getdata)
- Microsoft [LowLevelMouseProc](https://learn.microsoft.com/en-us/windows/win32/winmsg/lowlevelmouseproc), [MSLLHOOKSTRUCT](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-msllhookstruct), [SendInput](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-sendinput) and [MOUSEINPUT](https://learn.microsoft.com/en-us/windows/win32/api/winuser/ns-winuser-mouseinput)
- Microsoft [Touchpad settings](https://support.microsoft.com/en-us/windows/hardware/input-devices/touch-gestures-for-windows), [touchpad sensitivity](https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/touchpad-tuning-guidelines) and [console control events](https://learn.microsoft.com/en-us/windows/console/handlerroutine)
