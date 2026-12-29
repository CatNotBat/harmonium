# MacBook runbook — picking up the Android work

Everything in this file is "what to run on your Mac tonight," in the order I'd do it. The
cloud session did all the parts that don't need a phone or Xcode; this is the rest. Full
reasoning is in `harmonium-on-android.md`.

## 0. Get what the cloud session did

```sh
git fetch origin
git checkout claude/funny-keller-fd422o      # the branch I pushed to
git log --oneline -3                          # you should see the handshake commit
cargo test --workspace --release              # all green here; confirm on your machine
```

The handshake fix (`crates/harmonium-cli/src/call.rs`) and its test are already in. The
measurement lab is in `tools/lab/` and `docs/android/lab/`.

## 1. Re-run the measurements (10 min, no phone needed)

Confirms the numbers in the report on your hardware.

```sh
# Handshake strategy simulation (real WireGuard state machines, mock clock, 400 calls each)
cd tools/lab && cargo run --release && cd ../..

# Modem vs. channels. Needs python + node. One-time setup:
cd docs/android/lab
python3 -m venv v && ./v/bin/pip install numpy scipy soundfile pyrnnoise webrtc-noise-gain
npm i playwright && npx playwright install chromium

# today's OFDM vs RNNoise (should be ~dead) and the pseudo-speech waveform (should survive):
cargo run --release -p channel-sim --example encode_wav -- ofdm_clean.wav   # makes a modem wav
./v/bin/python ns.py ofdm_clean.wav o_rnn.wav rnnoise                        # OFDM through RNNoise
cargo run --release -p channel-sim --example decode_wav -- o_rnn.wav         # -> ~0 frames (dead)

./v/bin/python pseudo.py gen ps.wav 10                                       # pseudo-speech, random data
./v/bin/python pseudo.py dec ps.wav 10                                       # sanity -> BER 0
node chrome_channel.js "$PWD/ps.wav" ps24.wav 13 1 24                        # real WebRTC, NS on, Opus 24k
./v/bin/python pseudo.py dec ps24.wav 10                                     # -> BER ~1.6%, ~800 bps
```

## 2. Prototype the pseudo-speech PHY into the modem (the real next step, ~1 day)

This is the highest-value coding task. The waveform is proven (§3 of the report); turn it into
a `Phy`.

1. Add `crates/harmonium-modem/src/pseudospeech.rs` implementing the `Phy` trait
   (`modulate`/`demodulate`/`frame_len`), next to `ofdm.rs`/`mfsk.rs`. Start from
   `docs/android/lab/pseudo.py`: f0 = 150 Hz, 8 harmonics, 24 ms symbols (1152 samples @ 48 k,
   CP = 1/6), DPSK 3 bits/harmonic, 4 Hz envelope. The chirp sync, RS FEC and COBS framing on
   top are unchanged — reuse `sync.rs`/`fec.rs`/`framer.rs`.
2. Add it to `PhyKind` and to `channel-sim`'s `--phy` so the bake-off can score it.
3. Gate it against RNNoise, not just libopus. Easiest: add an optional RNNoise stage to
   `channel-sim` (the `nnnoiseless` crate is pure Rust and drops in), or keep scoring through
   the python harness. Target: FER < 10% after RS through RNNoise + Opus 24 kbps.
4. Wire **Codec 2 700C** (700 bps) as the voice mode for this PHY (today it uses 1300 bps);
   `harmonium-voice` already wraps Codec 2, so it's a mode change.
5. Add a **channel-probe** at call start: send a few hundred ms of known pseudo-speech symbols,
   measure BER, pick OFDM (NS-off/high-bitrate) vs pseudo-speech (NS-on) automatically.

## 3. Android app skeleton (needs Android Studio / a phone, ~1-2 days to first sound)

1. New Android app, `minSdk 33` (Android 13 — that's where injection's `MODIFY_AUDIO_ROUTING`
   lands for shell; capture-only could be 11). Add the **Shizuku API** (`dev.rikka.shizuku:api`).
2. Build the pure crates for `aarch64-linux-android` via `cargo-ndk` and load over JNI (or
   `uniffi`). `harmonium-voice/-link/-modem/-keys/-text` are platform-free and cross-compile
   as-is; only the desktop `harmonium-audio` is replaced.
3. Receive side first (easiest, Android 11+): port scrcpy's `AudioPlaybackCapture.java` pattern
   — register an `AudioPolicy` playback-capture mix via Shizuku's shell uid, read the call
   app's output, demodulate. scrcpy's tree (cloned in the research notes) is the reference.
4. Send side (Android 13+): the injection path in report §4 — an `AudioMix` with
   `MIX_ROLE_INJECTOR` + `ROUTE_FLAG_LOOP_BACK` matching the call app
   (`RULE_MATCH_ATTRIBUTE_CAPTURE_PRESET = VOICE_COMMUNICATION`, or `RULE_MATCH_UID`), write
   modem audio into `createAudioTrackSource`. **Test which match actually feeds the target app
   on your phone** — this is the one thing I couldn't verify without hardware. Try the
   `MODE_IN_COMMUNICATION` + `getCallUplinkInjectionAudioTrack` route first; it's purpose-built.
5. Arm Shizuku with no router (report §5): one-time `adb tcpip 5555` over USB, then the app
   re-connects over `127.0.0.1:5555` on boot via `WRITE_SECURE_SETTINGS`. The `thedjchi/Shizuku`
   fork's `AdbStarter.kt` is a working reference for the loopback reconnect.

## 4. In parallel, the "be your own web client" prototype (report §6b, ~half a day)

Independent of everything above, and lower-latency where it applies:

1. A WebView hosting **WhatsApp Web** or the **Discord web** client.
2. `addDocumentStartJavaScript` (AndroidX `WebViewCompat`) to override `navigator.mediaDevices.
   getUserMedia` with a synthetic `MediaStream` fed by your decoded audio, and to install a
   **WebRTC Encoded Transform** that AES-GCM-encrypts the outbound Opus frames (key from the
   same `harmonium-keys` fingerprint exchange). I verified both halves work in real Chromium;
   the harness is `docs/android/lab/` (`webrtc_probe.js`). This needs **no modem** — you ride
   the app's Opus and just encrypt the payload.

## 5. iOS note

Only the **external-hardware** route (report §6c) works on iOS — nothing can inject into
another app's mic there. If iOS matters, the ESP32-S3/RP2040 USB-audio gadget is the common
endpoint for both platforms and is worth designing once.

---

### The one thing to test on the phone that I couldn't
**Does an injector `AudioMix` (or the call-redirection uplink track) registered via Shizuku's
shell uid actually land in a third-party app's microphone stream?** The AOSP source says the
permissions and routing allow it (report §4), but only a real device confirms a given app
(Discord/WhatsApp/Signal) records it. Start there — it's the gate the whole non-root plan
rests on.
