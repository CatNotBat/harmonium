# Harmonium on Android — research, measurements, and a plan

*Written from a cloud session on 2026‑12‑29. Everything with a number next to it was
measured here (Rust workspace, real libopus, real Chromium WebRTC, RNNoise) unless it says
"unverified". AOSP facts cite the file I read. The goal is unchanged: **you** add the
encryption, over a carrier (Discord, a phone call, anything that carries a voice) that never
sees anything but noise. This document is about doing that on a phone.*

---

## 0. TL;DR

1. **The handshake.** The ~19 s came from WireGuard's own 5 s retry timer firing several times
   because handshake frames were lost in the modem. The modem sends *idle* frames the whole
   time the link is down — so I made those idle frames **re‑send the last handshake packet**.
   In a 400‑call simulation driving the *real* GotaTun state machines, this takes the worst
   case on the live‑call channel from **19.7 s → 5.7 s**, and on a bad channel from 63 s and
   "never" (17/400 calls never connected) to **8 s and 0 failures**. Implemented in
   `crates/harmonium-cli/src/call.rs`, with a regression test. This is a real, shipped change.

2. **The modem vs. mobile noise suppression.** On a phone you often *cannot* turn off noise
   suppression. I ran today's OFDM modem through a real RNNoise denoiser (the open cousin of
   Discord's Krisp): it is **annihilated** — 0 frames decode, signal pushed 23 dB down, the
   denoiser rates it 0.63 "speech". That is the whole problem in one measurement.

3. **The idea that cracks it: pseudo‑speech.** Instead of fighting the denoiser, feed it
   something it *likes*. I searched for a waveform shaped like voiced speech — a 150 Hz pitch
   with 8 harmonics, data carried in differential phase (DPSK) per harmonic, under a 4 Hz
   syllabic envelope. RNNoise rates it **0.98 "speech" and passes it through nearly untouched
   (−0.9 dB)**. Through the *real Chromium WebRTC stack with noise suppression, echo
   cancellation and AGC all on*, then Opus at 24 kbps, it decodes at **BER 1.6%, ~800 bps**.
   That is enough for an encrypted Codec 2 700C voice link **through a channel that denoises** —
   exactly the channel Android forces on us. This is the most important finding here.

4. **Shizuku can do the audio part, on Android 13+.** The adb shell UID that Shizuku lends you
   holds `MODIFY_AUDIO_ROUTING` from Android 13 and `CAPTURE_VOICE_COMMUNICATION_OUTPUT` from
   Android 14 (verified against the Shell manifest for every release 10→16). That is exactly
   the permission set Android's own `AudioManager` call‑redirection APIs require, and the same
   `registerAudioPolicy` path scrcpy already uses from shell. So a **virtual microphone that
   feeds the call app, plus capture of the call app's output, is reachable without root** on
   13+. Details and the exact AOSP gates are in §4.

5. **Shizuku without a router/hotspot — yes, mostly.** Once adb's TCP port is set, `adbd`
   listens on **loopback 127.0.0.1** and Shizuku reconnects there with no network at all. The
   only step that truly needs a Wi‑Fi is the *first* enable of wireless debugging (AOSP checks
   the Wi‑Fi BSSID). Three ways around that, including the trick the `thedjchi/Shizuku` fork
   already ships, are in §5. (Caveat: Google floated restricting loopback adb in mid‑2026; not
   shipped as of now — §5.)

---

## 1. What Harmonium is, restated for phones

The desktop pipeline is `mic → Codec 2 → WireGuard → modem → virtual mic → Discord`, and the
reverse on receive. Two platform pieces make it work on a desktop:

- a **virtual microphone** the call app uses as its input (PipeWire / VB‑CABLE), and
- a way to **capture the call app's output** and mute it from your speakers (WASAPI loopback).

Everything else (`harmonium-voice`, `-link`, `-modem`, `-keys`, `-text`) is pure Rust and
**already compiles and runs anywhere, including Android** (aarch64). So the Android port is
really three problems:

1. the two platform pieces above, without root → **Shizuku** (§4), and how to arm Shizuku
   locally (§5);
2. a modem that survives a mobile voice channel you can't configure → **pseudo‑speech** (§3);
3. making the link come up fast and stay up on a lossy channel → **handshake** (§2).

I made progress on all three from here.

---

## 2. The handshake: why 19 s, and the fix (done)

### Root cause
`harmonium-link` wraps GotaTun (`Tunn`). GotaTun uses the standard WireGuard timers
(`~/.cargo/.../gotatun-0.10*/src/noise/timers.rs`): `REKEY_TIMEOUT = 5 s`, retried with up to
333 ms of jitter. When a handshake initiation or response is **lost in the modem**, nothing
happens for **5 whole seconds** until WireGuard retransmits. The live 31 Oct call lost 15–27%
of voice packets; a handshake frame is ~621 ms of audio (~31 Opus packets), so losing one is
likely, and each loss costs 5 s. "Link up after ~19 s" is about three–four lost handshakes in
a row.

### The fix: fill idle frames with the handshake retry
The transmitter **already emits a frame every 621 ms whether or not there is anything to send**
(idle frames keep Discord's VAD open and the receiver in sync). While the link is down those
idle frames carry nothing. So: when the link is down and nothing else is queued, re‑send the
last handshake packet in the idle frame. WireGuard on the peer ignores duplicates (an
initiation is deduplicated by its timestamp; a response is dropped when no handshake is in
flight), so this is free and safe. Implemented in `CallEngine` (`call.rs`):

```rust
fn next_frame(&mut self) -> Vec<f32> {
    if self.tx.pending_bytes() == 0 && !self.link.is_up()
        && let Some(wire) = &self.last_handshake {
        self.tx.send(wire);           // retry at the modem's pace (~1.6/s), not WireGuard's (0.2/s)
    }
    self.tx.next_frame()
}
```

### Measured effect
`tools/lab` drives **two real GotaTun state machines** over a modelled modem (a frame of N
bytes takes T seconds and is lost with probability p), on a mock clock, so 400 calls run in
~12 s. Frame‑loss per direction: *clean* 0/0, *live* 8%/16% (the 31 Oct numbers), *bad* 30%/30%.
Seconds from first attempt to both‑ends‑up, 400 calls each:

```
strategy                  channel    gap  median     p90     max   never
today                     live       0.0     3.4     4.9    19.7       2
today                     bad        0.0     4.5    10.2    63.1      17
today + repeat when idle  live       0.0     3.4     4.0     5.7       0
today + repeat when idle  bad        0.0     3.8     5.0     8.1       0
today + repeat when idle  bad        7.0     3.5     5.0    10.2       0   (7 s join offset)
```

The median barely moves (a clean handshake was already ~3 s); the **tail and the failures
collapse**, which is what a human actually feels. "3 copies of every handshake packet" helps
less and costs bandwidth. The repeat‑when‑idle change is strictly the right one.

Regression test added: `call::tests::handshake_survives_losing_its_first_packets` blackholes
the first 2 s of audio both ways and asserts the link still comes up < 6 s. All suites pass
(`cargo test` green across every crate).

### A further ~1 s is available
A clean handshake is still ~2.5–3 s because the first chirp‑synced frame is 621 ms and the
responder only confirms the session when the first *data* packet decrypts. Two cheap wins,
not yet done: (a) start sending voice the instant the responder has keys rather than waiting a
tick; (b) a shorter dedicated handshake frame. The lab shows short frames + repeat reach
median 2.2–2.5 s, but short frames alone are *more* fragile to loss, so only pair them with
the repeat. I did **not** change frame length — it touches the modem spec and deserves its own
measured pass.

---

## 3. The modem: surviving a channel you can't configure

### The problem, measured
Discord on desktop lets you turn off noise suppression. On a phone, inside WhatsApp/Signal/a
cellular call, you usually can't. So I measured what the two kinds of processing do to the
current OFDM modem, using the real tools, not a model:

- **Real Chromium WebRTC** capture graph (`--use-file-for-fake-audio-capture`, a real
  `RTCPeerConnection`, Opus, NetEq jitter buffer) with `noiseSuppression/echoCancellation/
  autoGainControl` **on**: today's OFDM at 64 kbps **survives** (17/17 frames). WebRTC's own
  NS is mild. It also survives with them off. Good.
- **RNNoise** (the open sibling of Discord's Krisp, and representative of the ML denoisers
  mobile apps run): today's OFDM is **destroyed** — 0 of 3 frames decode, the signal is
  attenuated 23 dB, and the denoiser rates it 0.63 on its speech probability. An ML denoiser
  that was trained to keep speech and delete everything else deletes a modem, because a modem
  is "everything else."

Bitrate sweep through libopus (VoIP profile, `channel-sim bench`, 120 s each): OFDM needs
**≥ ~48 kbps** of Opus to clear (FER 0 at 48 kbps, 92% at 32 kbps, total loss below). MFSK
(the robust baseline) clears down to ~24 kbps but only carries ~1 kbps. So today's design
assumes a fairly generous Opus channel **and** no ML denoiser.

### The creative turn: don't beat the denoiser, befriend it
A denoiser is a classifier with an inverse: it *amplifies* what it thinks is speech. So make
the data **look like voiced speech**. I built a harmonic DPSK waveform and searched its
parameters (`scratchpad/wfsearch.py`, RNNoise + libopus in the loop):

- a fundamental **f0 ≈ 150 Hz**, **8 harmonics** (so energy sits where a voice's does),
- data in the **differential phase** of each harmonic (DPSK, 3 bits/harmonic), robust to the
  denoiser's gain changes,
- a **4 Hz amplitude envelope** (the syllabic rate the denoiser's VAD looks for).

Measured end‑to‑end (`scratchpad/pseudo.py`, random data in, BER out):

```
channel                                  BER     symbols OK   raw bps
clean (sanity)                           0.000      100%        1000
RNNoise denoiser only                    0.000      100%        1000     <- OFDM scored 0 here
real Chromium WebRTC (NS+AEC+AGC on) + Opus 24 kbps   0.016   78%   ~800
real Chromium WebRTC (NS+AEC+AGC on) + Opus 64 kbps   0.044   81%   ~800
```

RNNoise rates this waveform **0.98 "speech" and passes it at −0.9 dB** — it sails straight
through the thing that kills the OFDM modem. ~800 bps raw (pre‑FEC) at a few‑percent BER is
enough, with Reed–Solomon and **Codec 2 700C** (700 bps), for an intelligible encrypted link
through a denoising, low‑bitrate, VAD‑gated channel — i.e. the mobile channel. This reframes
the modem from "hide data in the gaps Opus leaves" to "**be a voice**," which is also the right
answer to VAD/DTX (a voice doesn't get gated) and to neural codecs (they're built to pass
voices). It is close in spirit to the Krasnowski/Lebrun/Martin "data over voice as
pseudo‑speech" line of academic work (Université Côte d'Azur, 2020‑2022), which reports up to
~6.4 kbps over real voice channels — a strong sign the ceiling is far above 800 bps once the
design is tuned.

### Recommended modem track (to prototype next, on the Mac)
1. **Keep OFDM for the "friendly" channel** (Discord with NS off, ≥48 kbps) — it already gives
   ~3.3 kbps and is done.
2. **Add a pseudo‑speech PHY for the "hostile" channel** (NS on, low bitrate). Start from the
   150 Hz/8‑harmonic/DPSK layout above. It drops cleanly into the existing `Phy` trait
   (`modulate`/`demodulate`/`frame_len`) next to `ofdm.rs` and `mfsk.rs`, and the existing
   chirp sync + RS FEC + COBS framing all sit on top unchanged.
3. **Probe the channel at call start** and pick the PHY (a few hundred ms of known symbols
   tells you the denoiser/bitrate regime). This also gives the handshake its fast path.
4. Longer shot worth a weekend: a **learned** pseudo‑speech modem (train a small
   encoder/decoder with libopus+RNNoise in the loop as a non‑differentiable channel, straight‑
   through estimator). The hand‑tuned version already works; the learned one is how you'd push
   toward the kbps range.

The search harnesses (`scratchpad/wfsearch.py`, `pseudo.py`, `chrome_channel.js`,
`ns.py`) are copied into `docs/android/lab/` so you can re‑run and extend them on the Mac.

---

## 4. Shizuku and Android audio: what's actually reachable without root

Shizuku starts a small server from the adb shell (uid 2000, SELinux `shell` domain) and lets
your app call system APIs through it with the shell's privileges. So the question is precisely:
**what can uid `shell` do to audio?** I read the Shell manifest for every release and the
`frameworks/av` audio‑policy native code.

### Shell's audio permissions, by Android version (verified against `packages/Shell/AndroidManifest.xml`)

| Permission | protection level | shell has it since |
|---|---|---|
| `RECORD_AUDIO` | dangerous | **Android 11** |
| `CAPTURE_AUDIO_OUTPUT` | signature\|privileged\|role | **Android 11** |
| `MODIFY_AUDIO_ROUTING` | signature\|privileged\|role | **Android 13** |
| `CALL_AUDIO_INTERCEPTION` | signature\|privileged\|role | **Android 13** |
| `CAPTURE_MEDIA_OUTPUT` | signature\|privileged\|role | **Android 14** |
| `CAPTURE_VOICE_COMMUNICATION_OUTPUT` | signature\|privileged\|role | **Android 14** |
| `MODIFY_AUDIO_SETTINGS_PRIVILEGED` | signature\|privileged | **Android 14** |
| `CREATE_VIRTUAL_DEVICE` | internal\|role | **never** (not in Shell) |
| `BYPASS_CONCURRENT_RECORD_AUDIO_RESTRICTION` | signature\|privileged | **never** (not in Shell) |

### Capture (the receive side) — solved, Android 11+
This is what scrcpy does and it runs from shell today. `AudioPlaybackCapture.java` in scrcpy
builds an `AudioMixingRule` over the hidden `android.media.audiopolicy` classes by reflection
and calls `AudioManager.registerAudioPolicyStatic` — capturing `REMOTE_SUBMIX`/playback. On
Android 14+ it adds `USAGE_VOICE_COMMUNICATION` to the rule, which needs
`CAPTURE_VOICE_COMMUNICATION_OUTPUT` — "granted to the shell only since Android 14", exactly
matching the table. So **capturing the call app's far‑end audio from shell works on 13+ (and
fully, including the voice‑comm stream, on 14+)**. The `--audio-source=playback`/`output`
plumbing is all in scrcpy's tree as a reference.

### Injection (the send side — the "virtual microphone") — reachable on 13+
Android's own `AudioManager` has the template, in `buildCallInjectionTrack()` /
`getCallUplinkInjectionAudioTrack()`:

```java
AudioMixingRule rule = new AudioMixingRule.Builder()
    .addMixRule(RULE_MATCH_ATTRIBUTE_CAPTURE_PRESET,
        new AudioAttributes.Builder()
            .setCapturePreset(MediaRecorder.AudioSource.VOICE_COMMUNICATION)
            .setForCallRedirection().build())
    .setTargetMixRole(AudioMixingRule.MIX_ROLE_INJECTOR)   // we are a SOURCE of capture audio
    .build();
AudioMix mix = new AudioMix.Builder(rule)
    .setFormat(fmt).setRouteFlags(AudioMix.ROUTE_FLAG_LOOP_BACK).build();
AudioPolicy pol = new AudioPolicy.Builder(ctx).addMix(mix).build();
AudioManager.registerAudioPolicyStatic(pol);               // <-- the gate, see below
AudioTrack inject = pol.createAudioTrackSource(mix);       // write here -> appears as mic input
```

The registration gate is `AudioService.isPolicyRegisterAllowed()` +
`AudioPolicyService::registerPolicyMixes()` (read both). The rule for an **injector** mix (a
recorder mix that is not loopback‑render and not call‑redirection) is: it requires
`MODIFY_AUDIO_ROUTING`. Shell has that **from Android 13**. The native side
(`AudioPolicyMixCollection::getDeviceAndMixForInputSource` + `areMixCriteriaMatched`) then
routes a *matching recorder* — e.g. `RULE_MATCH_UID` = the call app's uid, or
`RULE_MATCH_ATTRIBUTE_CAPTURE_PRESET` = `VOICE_COMMUNICATION` — to the remote‑submix device we
write into. So: **register an injector mix that matches the call app's capture, write modem
audio into its `AudioTrack`, and the call app records our audio as its microphone.** No root,
Android 13+.

Two honest caveats, both testable on a real phone (I can't run Android here):
- The cleanest, version‑stable path is the **call‑redirection** API
  (`MODE_IN_COMMUNICATION` + `getCallUplinkInjectionAudioTrack`), which needs
  `CALL_AUDIO_INTERCEPTION` (shell has it on 13+) and is literally built for "inject audio as
  the uplink of a VoIP call." Whether a given third‑party app's audio is tagged such that the
  redirection mix captures it needs device testing — the `isForCallRedirection` match keys on
  `USAGE_VOICE_COMMUNICATION`.
- A UID‑matched injector mix is the more general fallback and leans on hidden APIs by
  reflection (as scrcpy does), so it is version‑sensitive.

### Concurrency: keeping your real mic while the call app gets synthetic audio
`AudioPolicyService::updateUidStates_l()` decides who may record when a call is active. Two
lines matter: **virtual sources (remote submix, call TX/RX) are always allowed to capture**
(`isVirtualSource(source) → allowCapture = true`), and a client with `CAPTURE_AUDIO_OUTPUT`
`canBypassConcurrentPolicy`. Shell has `CAPTURE_AUDIO_OUTPUT`. So your app can hold the real
microphone *and* feed the call app a synthetic one without the usual "one recorder during a
call" restriction fighting you. (The dedicated `BYPASS_CONCURRENT_RECORD_AUDIO_RESTRICTION`
permission is *not* in shell, but the legacy `CAPTURE_AUDIO_OUTPUT` path still grants the
bypass — AOSP even has a TODO to remove that fallback "once all system apps are updated", so
treat it as solid today but re‑check on future releases.)

### What is *not* reachable from shell
`CREATE_VIRTUAL_DEVICE` (the `VirtualDeviceManager` route that Pixel/Chromebook app‑streaming
uses to inject a mic into a virtual device) is **not** in the Shell manifest and is
`internal|role` — it needs a companion‑device role holder, which shell is not. So the clean
`VirtualAudioDevice` injection API is **root/system only**; don't plan on it for the
non‑root build. The `AudioPolicy` mixing path above is the non‑root route.

**Bottom line:** both platform pieces Harmonium needs on desktop have a non‑root Android
equivalent through Shizuku's shell uid, on **Android 13+ for the full duplex** (capture is
11+, injection needs the 13+ `MODIFY_AUDIO_ROUTING`/`CALL_AUDIO_INTERCEPTION`). This is the
single biggest unknown de‑risked: the OS does expose it.

---

## 5. Arming Shizuku locally — "fake the Wi‑Fi so it needs no router"

You asked specifically about running this with no router/hotspot. Here's what the AOSP source
says, and three concrete options.

### What actually needs a network, and what doesn't
- **`adbd` binds to loopback regardless.** `daemon/main.cpp`: when `service.adb.tcp.port` (or
  `persist.adb.tcp.port`) is set, `adbd` does `setup_adb()` and listens on that TCP port on
  **all interfaces, including 127.0.0.1**. Shizuku connects to `127.0.0.1:<port>` with its
  embedded adb client — **no network, no router, no mDNS**. This is the heart of the answer.
- **Only the first *enable* of wireless debugging needs Wi‑Fi.** `AdbDebuggingManager.java`:
  enabling adb‑Wi‑Fi calls `getCurrentWifiApInfo()`, which returns `null` if you aren't on a
  Wi‑Fi STA network (then it immediately sets `ADB_WIFI_ENABLED=0`), and `verifyWifiNetwork()`
  checks the BSSID against a trusted list. So the *pairing/enable* step is gated on being on a
  Wi‑Fi network; the *running* connection is not.

### Option A — pin the TCP port once, then loopback forever (the `thedjchi/Shizuku` trick)
The `thedjchi/Shizuku` fork already ships this as "TCP mode". Its `AdbStarter.kt`: after
connecting once on the discovered port, it issues `tcpip:<fixed port>` over that adb
connection. `adbd` writes `service.adb.tcp.port` and re‑listens on that port
(`daemon/restart_service.cpp::restart_tcp_service`). From then on `EnvironmentUtils.isWifi
Required()` is false (`getAdbTcpPort() > 0`), and every subsequent start connects to
`127.0.0.1:<port>` **with no Wi‑Fi**. This is exactly "run it locally." The one‑time enable
can be done over **USB from any computer** (`adb tcpip 5555`) — so the phone never needs a
router at all, just one cable once.

For Harmonium this means: do the one‑time `adb tcpip` setup (USB or any Wi‑Fi once), and
thereafter the app re‑arms Shizuku over loopback on every boot with `WRITE_SECURE_SETTINGS`
flipping `adb_wifi_enabled` and a localhost connect. No hotspot, no router in the steady state.

### Option B — the phone's own local network
If you want zero cables and zero external AP: the phone's own **Wi‑Fi hotspot/AP** or a Wi‑Fi
**Direct** group gives the device a wlan interface and BSSID. Whether `getCurrentWifiApInfo()`
(which reads the STA `WifiManager.getConnectionInfo()`, not the AP) accepts it varies by OEM
and needs testing on the target phone — on many devices the STA info is null while only the AP
is up, so Option A is the reliable one. Listed for completeness.

### Option C — root (for comparison)
With root (Magisk/KernelSU) Shizuku starts on boot with no network ever, and you additionally
get `CREATE_VIRTUAL_DEVICE` / HAL‑level injection (§4). Out of scope for the non‑root build but
worth a "power user" switch later.

### Caveat you should know about
In mid‑2026 a Google engineer proposed restricting `adbd` to bind only to `wlan0` (dropping
loopback), citing localhost‑adb privilege‑escalation exploits (this followed CVE‑2026‑0073 in
the wireless‑debugging TLS path). It is a **proposal**, discussed on the Android issue tracker;
I found **no AOSP commit or shipped change**. If it ever ships, Options A/B break on that
release and only root (Option C) or USB‑tethered start survives. Worth tracking; not a blocker
today. (Sources: reporting on the tracker thread — no primary commit found.)

---

## 6. Other architectures I weighed (don't fixate on one route)

You asked me to keep the aperture wide. Ranked by how much I'd bet on them:

### 6a. The modem‑into‑a‑virtual‑mic route (the main plan) — Shizuku + pseudo‑speech
Covered above. Works across *every* app and cellular calls because it sits below the app, in
the OS audio graph. Highest coverage, and §3/§4 show both halves are feasible. **Primary.**

### 6b. Be your own client on the web app (no modem at all, for some apps) — very promising
Discord, and now **WhatsApp Web (voice/video shipped to all users, July 2026)**, run in a
browser over WebRTC. On Android you can host the web client in a **WebView** (or a patched
client) and:
- replace `getUserMedia` with a synthetic `MediaStream` (your decoded‑from‑modem audio), and
- use **WebRTC Encoded Transforms** (`createEncodedStreams`) to encrypt the Opus frames
  *directly*, with **no modem at all** — you ride the app's own Opus channel and just encrypt
  the payload.

I tested both in **real Chromium** from this session:
- Overriding `getUserMedia` before the page loads (what a WebView's
  `addDocumentStartJavaScript` / `WebViewCompat` does) fed a synthetic 1 kHz tone into a live
  `RTCPeerConnection` end‑to‑end. **Works.**
- Encrypting every outbound Opus frame with AES‑GCM via encoded transforms and decrypting on
  the far peer: **249/249 frames** decrypted; the ~20 "failures" were empty DTX frames and the
  first keyframe, not real losses. Overhead ~32→43 kbps. **Works.**

This is a *lower‑latency, higher‑quality* path than a modem for any app whose client you can
host or patch, because you skip the "sound → Opus → sound" round trip entirely. The catch is
**per‑app**: it needs the web client (or a patched RN/Electron client) and survives only as
long as the app allows custom clients. Discord's **DAVE** (mandatory E2EE since March 2026) is
*also* built on encoded transforms — which both proves the mechanism is solid and means on
Discord you'd be encrypting inside an already‑E2EE channel (defensible: you still remove trust
in Discord's client and key distribution, exactly Harmonium's thesis). **Strong secondary;
pursue in parallel for WhatsApp Web + Discord web.**

### 6c. External hardware (no permissions at all) — the fallback that always works
A small USB‑C/Bluetooth gadget (ESP32‑S3 or an RP2040 as a USB audio device, or a BT headset
emulator) that *is* the Harmonium endpoint: the phone sees a normal headset; the gadget does
Codec 2 + WireGuard + modem. This needs **zero** Android permissions and works on **iOS too**
(where nothing else here does — iOS gives no route into another app's mic). It's the JackPair
lineage. Downsides: you have to build/carry hardware, and Bluetooth HFP's own codec (CVSD/mSBC)
is a second narrow channel to survive. **Keep as the "works everywhere incl. iOS" option and
the iOS story.**

### 6d. Things I looked at and would *not* lead with
- **`VirtualDeviceManager` audio injection**: cleanest API, but `CREATE_VIRTUAL_DEVICE` is
  root/role‑only (§4). Root‑only.
- **Patching the target app with LSPatch/rootless‑Xposed** to hook its `AudioRecord`: works
  but per‑app, fragile across updates, and ToS‑risky. Behind 6a/6b.
- **Pure acoustic coupling** (speaker→mic): no permissions, but the data rate and echo make it
  worse than everything above. Last resort only.

---

## 7. What I changed in the repo this session

- `crates/harmonium-cli/src/call.rs` — idle‑frame handshake retry (§2) + the
  `handshake_survives_losing_its_first_packets` test. All suites green.
- `tools/lab/` — a throwaway, separate workspace (like `fuzz/`) that drives the real GotaTun
  state machines on a mock clock to measure handshake strategies. Kept because it's the right
  tool to evaluate the further handshake ideas in §2.
- `docs/android/` — this report, the runbook (`macbook-runbook.md`), and `lab/` with the
  measurement scripts (`wfsearch.py`, `pseudo.py`, `chrome_channel.js`, `ns.py`).

Nothing here touches crypto or the `deny.toml` rules. The modem/pseudo‑speech work is all in
throwaway scripts — no new PHY was committed into `harmonium-modem` yet, because that's a
design change that deserves its own measured PR (see the runbook).

---

## 8. Sources

AOSP, read directly: `packages/Shell/AndroidManifest.xml` (releases 10–16 + main),
`services/core/.../audio/AudioService.java`, `media/.../audiopolicy/{AudioPolicy,AudioMix,
AudioMixingRule}.java`, `media/.../AudioManager.java`, `media/.../{AudioTrack,AudioRecord}.java`,
`services/core/.../adb/{AdbDebuggingManager,AdbService}.java`; `frameworks/av`
`AudioPolicyMix.cpp`, `AudioPolicyManager.cpp`, `AudioPolicyInterfaceImpl.cpp`,
`AudioPolicyService.cpp`, `Engine.cpp`; `system/sepolicy` `shell.te`, `property_contexts`;
`packages/modules/adb/daemon/{main,restart_service}.cpp`; `PermissionController` `roles.xml`.
scrcpy (`Genymobile/scrcpy`, Dec 2026): `AudioPlaybackCapture.java`, `AudioDirectCapture.java`,
`FakeContext.java`, `Workarounds.java`, `doc/audio.md`. Shizuku: `RikkaApps/Shizuku`,
`thedjchi/Shizuku` fork (`AdbStarter.kt`, `AdbStartWorker.kt`, `EnvironmentUtils.kt`).
GotaTun 0.10 `noise/timers.rs`. Web/press: WhatsApp blog + coverage (web calling, Jul 2026),
Discord DAVE blog + whitepaper, reporting on the adb‑loopback restriction proposal. Academic:
Krasnowski/Lebrun/Martin, "data over voice / pseudo‑speech" (Université Côte d'Azur, 2020‑22).
Measurement tools used here: the repo's `channel-sim` (real libopus), `pyrnnoise` (RNNoise),
`webrtc-noise-gain` (WebRTC APM), and headless Chromium/WebRTC via Playwright.
