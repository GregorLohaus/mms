# Building and releasing

`cargo run` builds and starts mms, `cargo test` tests it. Both use the `ffmpeg` and `ffprobe` that are installed: mms looks for them beside its own executable first, then in the PATH, then where Homebrew has them.

On Linux it takes the headers of what it is linked to. On Ubuntu:

```sh
sudo apt install pkg-config libclang-dev libasound2-dev libpipewire-0.3-dev libdbus-1-dev
```

`cargo xtask` lists what else there is to make: the packages for each system, the `ffmpeg` that goes into `mms.app`, the Reverb's impulse responses.

## Windows and ASIO

With Rust and the C++ tools of Visual Studio installed, `cargo xtask exe` makes `target/exe/mms.exe`, which has ASIO beside WASAPI (Settings → Audio → Driver). It starts on a 64-bit Windows 10 or 11 with a processor that has AVX2 (Intel's since 2013, AMD's since 2015). `cargo xtask asio run` (or `test`, `check`…) is `cargo run` with ASIO; plain `cargo run` has WASAPI alone.

The first time either fetches Steinberg's ASIO SDK and libclang into `target/asio`. The SDK is under the GPL 3 or a licence that Steinberg signs, so handing out an `mms.exe` with it takes one of the two.

An ASIO driver is used alone: its inputs are what tracks record, and no other can be used beside it. All that are installed are listed, whether what they are for is connected or not. The driver, device and buffer chosen are kept for the next time mms starts. A driver is opened on a thread of its own, so mms goes on drawing while one takes its time, and a song that plays goes on once it is there. Driver Settings opens its own window, where one such as ASIO4ALL or FL Studio ASIO is told which devices to play on and record; when its buffer or rate is changed there, mms opens it again. ASIO4ALL takes its devices from every other program, so System Audio is silent on those; FL Studio ASIO and WASAPI share theirs. Plugins can't have a process of their own on Windows yet.

## Releasing

Pushing a tag releases the version it names:

```sh
git tag v0.2.0 && git push origin v0.2.0
```

The tag goes on to GitHub with the push mirror. There the tests run on macOS and Windows, and `mms.app`, `mms.exe`, which has ASIO in it, and an AppImage for Linux are built. Once all of that has gone well they are put on a release, `mms-macos-arm64.zip`, `mms-windows-x64.zip` and `mms-linux-x86_64.AppImage`, and the cask in [the tap](https://github.com/GregorLohaus/homebrew-tap) is pointed at it. `source-of-the-bundled-ffmpeg.zip` beside them is for the licence of the ffmpeg in `mms.app`: what that was built from. Started by hand from the Actions tab, the pipeline builds all three and keeps them with the run, and releases nothing. The version in `Cargo.toml` is only that of builds made by hand. Releases are signed ad hoc, not notarized, so the cask takes the quarantine flag off the app; a zip downloaded by hand has to be approved in System Settings.

`cargo xtask bundle` builds the same `mms.app` here, in `target/bundle`. It draws the icon from [assets/mms.svg](../assets/mms.svg) with `resvg` (`brew install resvg`).

`cargo xtask pkg` makes a trial of what the App Store would take: `target/pkg/mms-sandbox-<version>.pkg`, which installs `mms Sandbox.app` beside the real one, with settings of its own, running in macOS's App Sandbox. [entitlements.csv](../packaging/macos/entitlements.csv) lists what it asks macOS for and why. In the sandbox mms can open what one picks in a dialog or drops on it, the Music, Movies and Downloads folders, and what the plugins need; it remembers the picked files and folders. `cargo xtask test-sandboxed` runs the tests in there. The package isn't signed for others to install.

`cargo xtask download` makes what a website can link to: `target/download/mms-macos-<arch>.dmg`, always called the same, with `mms.app` to drag into Applications. It isn't in the App Sandbox, which only the App Store requires, but has the hardened runtime that Apple's notary requires, and [asks](../packaging/macos/download.entitlements) there to load plugins others have signed, let them write machine code, and record.

For macOS to open it on other Macs without a detour through System Settings, it takes a *Developer ID Application* certificate in the keychain, which comes with the Apple Developer Program, and once `xcrun notarytool store-credentials mms`. With those, `cargo xtask download` also has Apple notarize the app and the image; without, it says so and signs ad hoc.

Sources: [the pipeline](../.github/workflows/release.yml), [the bundle](../xtask/src/bundle.rs), [its ffmpeg](../xtask/src/ffmpeg.rs), [the package](../xtask/src/pkg.rs), [the download](../xtask/src/download.rs), [the cask](../xtask/src/cask.rs), [Windows](../xtask/src/windows.rs).
