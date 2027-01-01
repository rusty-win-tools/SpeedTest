<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Speed Test: Measure internet latency and transfer speeds"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Speed Test</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/SpeedTest/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/SpeedTest/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/SpeedTest/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/SpeedTest/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>
<p align="center"><a href="#windows-downloads">Install</a> &middot; <a href="#run-a-test">Internet</a> &middot; <a href="#local-network">Local network</a> &middot; <a href="#wi-fi-coverage">Wi-Fi coverage</a> &middot; <a href="#traffic-and-privacy">Privacy</a> &middot; <a href="#build-and-test">Build</a> &middot; <a href="https://github.com/rusty-win-tools/SpeedTest/blob/main/docs/images/icon.ico?raw=true">Windows icon</a></p>

Measure your internet connection to Cloudflare, test speeds between devices on your own network, or walk through your home with a phone to compare Wi-Fi speeds room by room. Compare results or export them as CSV.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/SpeedTest/releases/latest/download/SpeedTest-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/SpeedTest/releases/latest/download/SpeedTest-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/SpeedTest/releases/latest/download/SpeedTest-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/SpeedTest/releases/latest/download/SpeedTest-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Speed Test** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `SpeedTest.exe`. Keep `rusty-speedtest-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, the optional `rusty-speedtest-peer.exe` companion, .NET and the Windows App SDK.
`SpeedTest.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\SpeedTest-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/SpeedTest/releases/latest/download/SHA256SUMS.txt) from the same release.

No administrator privileges or account are needed. Use Windows 10 or 11, a working graphics driver and current Windows certificates.

The app opens offline. Local tests, room measurements, history and CSV exports work without internet access. Only an **Internet** test needs direct HTTPS access to **`speed.cloudflare.com`**.

## Run a test

1. On **Internet**, choose **Quick**, **Standard** or **Extended**. Uncheck **Synthetic upload** to send no synthetic upload payload. Turn off **Save locally** for a session-only result.
2. Select **Review test** (`Ctrl+Enter`). Check the host, byte limits and privacy notice. Only **Connect and test** authorizes a connection, for this run only. `Esc` dismisses the review or cancels a running test.
3. Watch the progress and gauge. Hover over the graph to see individual requests. At completion, switch the gauge between download and upload. Failed or canceled runs are labeled incomplete and never saved.
4. Open **History** (`Ctrl+H`). Select a row, choose **Set as baseline**, then select another row. Signed differences are relative to the baseline. Higher rates and lower latency/jitter are generally better. Use `Ctrl+E` to export all saved tests to a **new** CSV file. `Ctrl+B` toggles the sidebar.

## Local network

1. Open **Local network** on a PC. Choose the private IPv4 adapter for your trusted network, give the PC a recognizable name, and select **Start session**. Review the sharing and storage options before confirming.
2. Start a session on a second PC, run the companion below, or select **Pair phone**. Scan the QR code with the phone camera and tap **Join local session** in the browser. No phone app, account or internet connection is needed. Keep the page open and the screen awake.
3. Select a ready device and choose **Test device** (`Ctrl+Enter`), or **Test all** to measure ready devices one at a time. **Cancel tests** (`Esc`) cancels the active test and queue, keeping completed results. **End session** stops sharing.

Only participating devices appear. The app listens for Rusty announcements, not every device on your network. A printer, router or TV cannot be benchmarked unless it runs a compatible peer or browser. If a device is missing, check the selected adapter, guest Wi-Fi isolation and whether the firewall allows private-network traffic. Discovery uses UDP port 45447; a session listens for HTTP on a temporary TCP port on the selected address.

**Reading the graph:** Six 8 MiB downloads and six 8 MiB uploads measure up to 48 MiB each way per device, plus overhead. Download is toward the initiating PC for native peers and toward the phone for browser tests. Upload is the reverse. Rates use total payload bits divided by total transfer time. Idle latency is the median of six local HTTP probes after warm-up. Jitter is the mean absolute difference between adjacent idle probes. Loaded latency is the median of probes sent during transfers. Timeouts are 20 seconds per request and 90 seconds per device.

## Wi-Fi coverage

Leave the PC connected to the router by Ethernet. On the paired phone, choose a square, enter a room name and tap **Start test**. Stand still until it finishes. Repeat in each room, or start a room test from **Wi-Fi coverage** on the PC with the test device selected.

The 3 × 3 map shows the latest download speed per square, relative to the fastest square. Select a square for upload, idle and loaded latency, jitter and the change since a previous visit with the same device and room name. Use the same device, station and positions for comparable results. This is measured performance, not a signal-strength survey or automatic location tracking.

Open **History > Local network** (`Ctrl+H` from either local page) to filter results by device or square. Pin a baseline, then select another visit. **Export CSV** (`Ctrl+E` in History) exports the displayed results, including matching session-only results. From the local test pages `Ctrl+E` exports all current LAN results. **Clear LAN history** clears all local measurements and the map after confirmation, not internet tests or existing exports.

## Companion for Linux, macOS and NAS

Use this small responder instead of the full app on the second computer. Download the [Linux x64](https://github.com/rusty-win-tools/SpeedTest/releases/latest/download/rusty-speedtest-peer-linux-x64.tar.gz), [Linux ARM64](https://github.com/rusty-win-tools/SpeedTest/releases/latest/download/rusty-speedtest-peer-linux-arm64.tar.gz) or [universal macOS](https://github.com/rusty-win-tools/SpeedTest/releases/latest/download/rusty-speedtest-peer-macos-universal.tar.gz) archive. Extract it and run these commands in its directory. A NAS needs a supported Linux CPU and permission to run a local executable.

```sh
./rusty-speedtest-peer --help
./rusty-speedtest-peer --share 192.168.1.20 "Office NAS"
```

Use the **companion's own** private IPv4 address from `--help` in place of the example. Windows includes `.\rusty-speedtest-peer.exe` beside `SpeedTest.exe` with the same options. Stop with `Ctrl+C` or let it expire after 30 minutes. The responder does not save results. To build from source on the target system, use `cargo build --release --locked -p rusty-speedtest-peer` in the `winui/engine` directory.

## Traffic and privacy

**Local network:** Opening the app does not start sharing. Confirming a session advertises your chosen name, link type and temporary test endpoint to the selected subnet, and lets other Rusty peers there initiate tests for up to 30 minutes. The phone invitation is single-use, can be revoked and expires after two minutes. Use a trusted network: local traffic is HTTP, not encrypted. Only generated test data is transferred as payload, never personal files. No LAN measurements are sent to Cloudflare.

**Save LAN history** keeps at most 100 completed results in `%LOCALAPPDATA%\Rusty\SpeedTest.WinUI\lan-history.json`, separately from internet history. This includes UTC time, the other device's name and link type, optional room label and square, and timings, not pairing links or IP addresses. Turn it off before starting to keep new results in the window only. History and exported CSV files are unencrypted.

**Internet tests:**

Maximum synthetic payloads per confirmed run, in decimal MB (1 MB = 1,000,000 bytes):

| Profile | Download | Upload if enabled |
| --- | ---: | ---: |
| Quick | 3 × 1 MB = 3 MB | 3 × 0.25 MB = 0.75 MB |
| Standard | 4 × 5 MB = 20 MB | 4 × 1.25 MB = 5 MB |
| Extended | 5 × 10 MB = 50 MB | 5 × 4 MB = 20 MB |

**These are not billing limits.** Headers, replies, DNS, TLS and retransmissions add traffic. Data charges may apply. Canceling cannot undo traffic already sent or in flight.

- Internet tests use HTTPS GETs to `/__down?bytes=N` and optional POSTs to `/__up` on `speed.cloudflare.com`. Uploads contain generated bytes, never personal files. Cloudflare sees your public IP and request timing and may log traffic. Your network and DNS provider can observe connection metadata. The app submits no account details, device identifiers, location or history to Cloudflare. There is no telemetry or automatic internet testing.
- No custom targets, redirects, app-level retries, cookies or HTTP proxy configuration. This independent utility is not affiliated with Cloudflare. The public service can change, throttle or block tests.
- **Save locally** keeps the newest 100 completed tests in `%LOCALAPPDATA%\Rusty\SpeedTest.WinUI\history.json` (UTC timestamps, settings, byte counts and timings). **Clear all** requires confirmation. A damaged history file is left untouched; use **Show folder**, repair or move the file, then **Retry**. Local history and CSV exports are unencrypted. Clearing history does not delete exports.
- Test options apply within the current session. Each launch defaults to Standard with upload and local history enabled; review them before confirming. Appearance preferences and a single-instance lock are local.

## How to interpret the results

One unscored zero-byte GET warms up the connection. **Latency** is the median time for six more zero-byte GETs. **Jitter** is the mean absolute difference between adjacent latency measurements. Both are in milliseconds and include HTTPS/server work, not ICMP ping.

Throughput uses sequential HTTP/1.1 requests with connection reuse when available, downloads first. Downloads must return the exact requested byte count without content encoding. Uploads count the generated POST payload after a successful response; acknowledgment bodies are limited to 8 KiB. Each rate is total payload bits divided by the sum of the request durations in seconds, in decimal Mbps. Timing includes round trips and server work. The graph shows per-request rates, not a time series of instantaneous link speed.

This is a single-stream estimate, not a guaranteed line rate. Wi-Fi, VPNs, server distance, traffic and small samples affect it. Pause other transfers and compare the same profile under similar conditions. Timeouts: 8 seconds to connect, 12 seconds for a stalled read, 30 seconds per request and 120 seconds overall. Try Quick with upload off on slow links.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\SpeedTest.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustySpeedTest.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `SpeedTest.exe` in the build output. Keep `rusty-speedtest-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build and test

Install stable Rust for Windows MSVC, Visual Studio C++ Build Tools and the Windows SDK including the resource compiler. For cross-builds, add the corresponding Rust target and MSVC libraries. In PowerShell:

```powershell
cargo fmt --all --check
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
.\release.ps1
# Or specify the target:
.\release.ps1 -Architecture arm64
```

Internet tests inject local byte streams, errors and a virtual clock. LAN tests use local loopback sockets for announcements, pairing and transfers. They do not broadcast to other devices or contact Cloudflare. The release script writes the self-contained WinUI ZIP to `dist`; cross-compiled tests still need to run on the target architecture.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
