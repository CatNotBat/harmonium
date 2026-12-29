# MacBook runbook — picking up the Android work

What to run on your Mac, **in priority order**. The red-team review's top advice (adopted here):
do the two kill-switch experiments *first* — either can end the approach, and everything else is
wasted if one fails. Full reasoning: `harmonium-on-android.md`; honest limits: `red-team-review.md`.

## 0. Get what the cloud session did
```sh
git fetch origin && git checkout claude/funny-keller-fd422o
git log --oneline -6
cargo test --workspace --release      # green here; confirm on your machine
```
Landed this round: the handshake fix (`call.rs`), the **pseudo-speech PHY**
(`crates/harmonium-modem/src/pseudospeech.rs`), a pure-Rust RNNoise `--denoise` stage in
`channel-sim`, the `denoiser_kills_ofdm_but_not_mfsk` regression test, and
`docs/android/prototypes/` (four routes).

---

## KILL-SWITCH TEST 1 — Shizuku injection on a real phone (~1 day). Do this first.
The whole platform-wide route rests on one unknown: **does an injector AudioMix registered by a
shell-uid process actually land in a third-party app's microphone?** (Report §4; architecture
constraint = must run inside a Shizuku UserService, not a proxied binder call — red-team B2.)

1. New app, `minSdk 33`, add `dev.rikka.shizuku:api` + `:provider`.
2. Build the pure crates for `aarch64-linux-android` with `cargo-ndk`; JNI/uniffi to Kotlin.
   `harmonium-voice/-link/-modem/-keys/-text` cross-compile as-is.
3. **Capture first (lowest risk, 11+):** port scrcpy's `AudioPlaybackCapture.java` pattern inside
   a Shizuku UserService; confirm you can read another app's rendered audio. If scrcpy's
   `--audio-source=playback` works on your phone, this will.
4. **Injection:** use `prototypes/shizuku-audio/AudioInjector.kt` (runs in the shell-uid service).
   `injectAsMicrophone(am, uidOf("com.whatsapp"))`, write a 1 kHz tone, call a second device,
   listen. Try, in order: UID match → capture-preset(VOICE_COMMUNICATION) match → the
   call-redirection uplink track (`MODE_IN_COMMUNICATION` + `getCallUplinkInjectionAudioTrack`).
5. If none feed a given app's mic, that app is a hold-out → fall back to Route B/C for it. Capture
   (step 3) should work regardless. Gotchas (preset vs UID, voice-comm silencing, playback-capture
   opt-out) are in `prototypes/shizuku-audio/README.md`.

## KILL-SWITCH TEST 2 — pseudo-speech on a live full-duplex call (~1 day). Do this second.
The modem story is proven against the denoiser and the jitter buffer *separately and composed
offline*, never on a live call with two denoisers + echo + AGC + DTX + clock drift (red-team B1).

1. Two laptops (independent sound cards) or two phones, both running the Harmonium call engine
   with the **pseudo-speech PHY**, in a Discord/WhatsApp call with noise suppression **ON**.
2. Full-duplex (both transmitting), real preamble-based sync (the PHY has chirp sync — don't use
   the old `pseudo.py` oracle-sync demod).
3. Report **post-FEC FER** and whether audio is intelligible. This is the number that decides the
   whole hostile-channel approach.

---

## 1. Reproduce the cloud measurements (10 min, no phone) — now one command each
```sh
# OFDM dies through the ML denoiser; pseudo-speech survives (pure Rust, reproducible):
cargo run --release -p channel-sim -- bench --phy ofdm          --seconds 60 --bitrate 64000 --denoise
cargo run --release -p channel-sim -- bench --phy pseudo-speech --seconds 60 --bitrate 24000 --denoise
cargo run --release -p channel-sim -- bench --phy mfsk          --seconds 60 --bitrate 24000 --denoise
cargo test -p channel-sim denoiser_kills_ofdm_but_not_mfsk       # pinned regression
cd tools/lab && cargo run --release && cd ../..                  # handshake simulation

# Through the REAL Chromium WebRTC jitter buffer (NetEq) + APM (node + playwright):
cd docs/android/lab && npm i playwright && npx playwright install chromium
cd ../../.. && cargo build --release -p channel-sim --examples
./target/release/examples/encode_wav /tmp/ps.wav pseudo 30
cd docs/android/lab && node chrome_channel.js /tmp/ps.wav /tmp/ps24.wav 30 1 24
cd ../../.. && ./target/release/examples/decode_wav /tmp/ps24.wav pseudo   # expect ~28/28 frames
```
Expected numbers: `docs/android/lab/bench-results.txt`.

## 2. The highest-value modem experiment — a non-coherent pseudo-speech variant (~1 day)
Low-bitrate Opus mangles *phase* but preserves *tone energy* — that's why MFSK beat DPSK on the
no-NetEq bench. Replace pseudo-speech's DPSK with a **non-coherent** scheme (harmonic on/off,
pitch-shift keying, or harmonic-count keying) in `pseudospeech.rs`, keep the chirp sync + CP
tracking that make it NetEq-robust, and bench with `channel-sim --denoise`. Target: beat both
MFSK (rate/robustness) and DPSK (NetEq) at 24 kbps. Then wire **Codec 2 700C** as its voice mode
and add a **channel probe** at call start to auto-pick OFDM (friendly) vs pseudo-speech (hostile).

## 3. Handshake, the structural wins (~half a day)
The landed idle-repeat fix helps, but the real wins (brainstorm-extra.md §A):
- **Cached sessions + out-of-band first contact** → near-zero handshake for repeat peers. Persist
  the WireGuard static keys from the existing fingerprint exchange.
- **A tiny DTMF-class handshake PHY** (almost indestructible) just for the two handshake packets,
  then switch to the voice PHY. Re-run `tools/lab` with the pseudo-speech frame length.

## 4. In parallel — Route B (WebView) on a real app (~half a day)
`prototypes/webrtc-e2e/` already *runs* (150/149 frames). The device step is the hard part:
load WhatsApp Web / Discord web in a WebView with `prototypes/webview-inject/` and verify you can
intercept **the real app's** sender frames (not a self-made PeerConnection) through CSP/Trusted
Types/DAVE. See that folder's README.

## 5. Route C (hardware) and iOS
`prototypes/hardware-endpoint/README.md`: flash a Pi Zero 2 W as a USB-audio gadget running the
call engine (swap `harmonium-audio`'s PipeWire backend for ALSA), plug into a phone, call a second
rig. This is the only iOS-capable route; build it once if iOS matters.

## 6. Arming Shizuku with no router (within a boot session)
`prototypes/shizuku-audio/ShizukuArm.kt`. **Correction (red-team M5):** `adb tcpip 5555` is
non-persistent, so without root you re-arm once over USB after each reboot; loopback-no-network
holds for the rest of the boot session. Test: `adb tcpip 5555` over USB, **reboot**, then
`adb connect 127.0.0.1:5555` with no cable — expect it to fail without root (confirming you re-arm
per boot).

---

### The two numbers that decide everything
1. Does shell-uid injection land in Discord/WhatsApp's mic? (Test 1)
2. Does pseudo-speech clear a live full-duplex Krisp call? (Test 2)
Everything else is polish on top of those two yes/no answers.
