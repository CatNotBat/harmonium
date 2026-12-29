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
   In a 400‑call simulation driving the *real* GotaTun state machines, this turns the baseline
   (tens of seconds, with a fat tail and occasional calls that **never** connect — 17/400 on a
   bad channel) into **consistently <6–8 s with zero failures**. (Honest caveat from the
   red‑team review, §red‑team M3: the exact baseline seconds are a high‑variance single sample
   because the lab seeds only its loss RNG; the *fix's* result is bit‑stable across runs, and the
   WireGuard edge cases were verified safe in GotaTun source. The timing is measured on OFDM;
   the hostile‑channel PHY has different frames — M4.) Implemented in
   `crates/harmonium-cli/src/call.rs`, with a regression test. A real, shipped change.

2. **The modem vs. mobile noise suppression.** On a phone you often *cannot* turn off noise
   suppression. I ran today's OFDM modem through a real RNNoise denoiser (the open cousin of
   Discord's Krisp): it is **annihilated** — 0 frames decode, signal pushed 23 dB down, the
   denoiser rates it 0.63 "speech". That is the whole problem in one measurement.

3. **The idea that cracks it: pseudo‑speech.** Instead of fighting the denoiser, feed it
   something it *likes* — a waveform shaped like voiced speech (150 Hz pitch, 8 harmonics, data
   in differential phase per harmonic). This is now **a real PHY in the tree**
   (`crates/harmonium-modem/src/pseudospeech.rs`) with unit tests, wired into the `channel-sim`
   bake-off alongside a new pure‑Rust **RNNoise stage** (`--denoise`) so the result is
   reproducible with one `cargo` command. Measured (see §3 and `docs/android/lab/bench-results.txt`):
   through RNNoise + Opus, **OFDM is destroyed (FER 1.00, 0 of 240 packets); pseudo‑speech clears
   it (FER 0 at 24 kbps)**. And through the **real Chromium WebRTC jitter buffer (NetEq) + APM**,
   pseudo‑speech decodes **28 of 28 frames at 24 kbps** where MFSK's long frames lose sync. That
   is enough for an encrypted Codec 2 voice link **through a channel that both denoises and
   time‑warps** — exactly the mobile channel. This is the most important finding here.

4. **Shizuku exposes the audio mechanism, on Android 13+ (OS verified; architecture + match
   still to test on a phone).** The adb shell UID holds `MODIFY_AUDIO_ROUTING` (13+) and
   `CAPTURE_VOICE_COMMUNICATION_OUTPUT` (14+), the exact set the injector/call‑redirection
   `AudioPolicy` path needs, and the red‑team review confirmed in actual AOSP/LineageOS source
   that the native router really does route an injector mix into another app's recording. So a
   **virtual microphone into the call app + capture of its output is reachable without root on
   13+** — but with a crucial design constraint (red‑team B2): it must run **inside a shell‑uid
   Shizuku UserService** (as scrcpy does), not by proxying one binder call from a normal‑uid app.
   The one phone test that settles it: does the injected mix land in Discord/WhatsApp's mic?
   Details and the exact gates in §4.

5. **Shizuku without a router/hotspot — yes, within a boot session.** Once adb's TCP port is
   set, `adbd` listens on **loopback 127.0.0.1** and Shizuku reconnects there with no network at
   all. Important correction (thanks to the red‑team review, §red‑team M5): `adb tcpip` sets the
   *non‑persistent* port, so after a **reboot** a non‑root phone needs USB once (or Wi‑Fi once) to
   re‑arm; only root makes it survive reboots (`persist.adb.tcp.port`). So: no router ever (USB
   once is enough), loopback for the rest of the boot session, re‑arm after each reboot without
   root. Details and the `thedjchi/Shizuku` mechanism in §5. (Caveat: Google floated restricting
   loopback adb in mid‑2026; not shipped as of now — §5.)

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

**Caveat (red‑team M3), read the numbers as a direction, not to 0.1 s:** the `repeat‑when‑idle`
rows are **bit‑stable across runs**; the `today` baseline rows are **not** — they swing (live max
~15–20 s, bad max ~47–85 s, "never" 2–4 / 14–22) because `tools/lab` seeds only its loss RNG,
while WireGuard's ephemerals and the 5 s‑retry jitter come from the OS RNG, and the baseline is a
rare‑event tail. So the honest claim is "tens of seconds with occasional total failures →
consistently <6–8 s, zero failures," not "19.7→5.7." Also, lab loss is iid; real loss is bursty,
which would *reduce* the fix's absolute benefit (a Gilbert‑Elliott model is a good lab follow‑up,
and `channel-sim` already has one to borrow). And all of these numbers are **OFDM** (M4): the
hostile‑channel PHY has different frames, so re‑run the lab with the pseudo‑speech frame length
once it is the voice carrier. The structural fixes — cached sessions and a tiny ultra‑robust
handshake PHY — matter more than the exact seconds (`brainstorm-extra.md` §A).

Regression test added: `call::tests::handshake_survives_losing_its_first_packets` blackholes
the first 2 s of audio both ways and asserts the link still comes up < 6 s. All suites pass
(`cargo test` green across every crate). The WireGuard edge cases (replayed initiation rejected
by timestamp; duplicate response dropped without desync; fail‑closed preserved) were verified in
GotaTun 0.10.2 source by the red‑team review (§red‑team mN1).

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

This is now **a real PHY** (`crates/harmonium-modem/src/pseudospeech.rs`), not a Python sketch:
150 Hz / 8 harmonics / 3‑bit DPSK, with the same chirp sync, reference symbol and cyclic‑prefix
timing tracking as OFDM, and unit tests (clean loopback bit‑exact, amplitude‑invariance, Gray
round‑trip). It is wired into the `channel-sim` bake‑off, which now carries a pure‑Rust RNNoise
stage (`--denoise`) so the hostile channel is reproducible with one command and runs the **real
demod** (no oracle sync — the red‑team review's B1 caveat on the old Python is addressed).

**Measured in‑tree** (`channel-sim bench`, RNNoise→Opus, 60 s; `docs/android/lab/bench-results.txt`):

```
PHY            denoise  opus   net_bps  FER    pre-FEC BER   packets
ofdm           ON       64k    3298     1.00   —            0/240   <- DESTROYED by the denoiser
mfsk           ON       24k     975     0.00   0.000        56/59   survives (energy-detected)
pseudo-speech  ON       24k     535     0.00   0.007        58/60   survives
pseudo-speech  ON       16k     535     1.00   —            0/60    floor: 16 kbps kills everything
```

**And through the real Chromium WebRTC jitter buffer (NetEq) + APM** (`lab/chrome_channel.js`,
30 s) — the part `channel-sim` can't model, because NetEq *time‑warps* audio:

```
PHY            opus   frames ok/fail   note
pseudo-speech  24k    28 / 0           robust at the mobile bitrate through real NetEq
mfsk           24k     1 / 3           BROKEN — long single-sync frames lose NetEq time-warp
mfsk           32k     8 / 1           ok at 32k
```

**The verdict changed when I tested through the real path, and this is the key result.** Two
things attack the modem on a phone: the **ML denoiser** (Krisp/RNNoise) and the **jitter buffer**
(NetEq, always present on a VoIP call). The denoiser kills OFDM but is survived by both MFSK and
pseudo‑speech. The jitter buffer's time‑warp then favors **short frames with per‑symbol timing
tracking** — pseudo‑speech decodes 28/28 at 24 kbps, while MFSK's long single‑sync frames lose
sync and need 32 kbps. So for the real hostile mobile channel (denoiser **and** jitter buffer
**and** low bitrate), **pseudo‑speech is the lead candidate** — building it was the right call —
with MFSK as a fallback if given shorter frames. RNNoise rates the pseudo‑speech waveform 0.98
"speech" and passes it at −0.9 dB; the design reframes the modem from "hide in Opus's gaps" to
"**be a voice**," which is also the right answer to VAD/DTX and neural codecs. It is close in
spirit to the Krasnowski/Lebrun/Martin pseudo‑speech work (Université Côte d'Azur, 2020‑2022),
which reaches ~6.4 kbps over real voice channels — a sign the ceiling is far above today's rate.

**What is still unproven (red‑team B1, honestly):** each bench isolates part of the channel. A
live call adds *two* independent denoiser instances (both ends), full‑duplex echo + AEC
adaptation, AGC pumping, DTX gating, and two‑phone clock drift — none measured. "Survives the
denoiser and the jitter buffer, separately and composed offline" is proven; "survives Krisp on a
live two‑phone call" is not. That is the first Mac/phone test.

### Recommended modem track (prototype landed; tune next on the Mac)
1. **Keep OFDM for the "friendly" channel** (Discord with NS off, ≥48 kbps) — ~3.3 kbps, done.
2. **Lead the "hostile" channel with pseudo‑speech** — now built, measured, and the best survivor
   of denoiser + jitter buffer at 24 kbps. Next: a **non‑coherent variant** (harmonic on/off,
   pitch‑shift keying, or harmonic‑count keying) to replace DPSK, since low‑bitrate Opus mangles
   *phase* but preserves *tone energy* — this is why MFSK beat pseudo‑speech on the no‑NetEq
   bench, and a non‑coherent pseudo‑speech should get the best of both. Measure it with the same
   `channel-sim --denoise` harness.
3. **Shorten MFSK's frame** so it keeps NetEq sync; then it's a fine fallback (it already carries
   ~975 bps through the denoiser).
4. **Probe the channel at call start** and pick the PHY (a few hundred ms of known symbols tells
   you the denoiser/bitrate regime). This also gives the handshake its fast path.
5. Longer shot: a **learned** pseudo‑speech modem (train a small encoder/decoder with
   libopus+RNNoise in the loop as a non‑differentiable channel, straight‑through estimator) to
   push toward the kbps range.

Reproduce everything above:
```
cargo run --release -p channel-sim -- bench --phy pseudo-speech --seconds 60 --bitrate 24000 --denoise
cargo run --release -p channel-sim -- bench --phy ofdm          --seconds 60 --bitrate 64000 --denoise
cargo test -p channel-sim denoiser_kills_ofdm_but_not_mfsk   # the pinned regression
```
The real‑WebRTC harness and the original search scripts are in `docs/android/lab/`.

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

**Critical architecture point (red‑team B2), or this does not work:** the register gate checks
the **binder caller's uid**. It passes for scrcpy because scrcpy runs its *whole* audio stack —
the `AudioPolicy`, its callback, and the `AudioRecord`/`AudioTrack` — inside a shell‑uid process
(`app_process` launched from `adb shell`). You **cannot** get this by proxying one `IAudioService`
call through the Shizuku API from a normal‑uid app: the policy is stateful and callback‑based, and
`createAudioTrackSource` returns a track bound to the *registrant* process, so your app can't
write PCM into it. The working design is scrcpy's: **run `AudioInjector` inside a Shizuku
UserService (a shell‑uid process) and shuttle PCM over IPC to your app.** The review verified the
native routing against actual AOSP/LineageOS source, so the OS mechanism is real; the open
question is this architecture plus the match (below), not whether the permission exists. The
skeleton in `prototypes/shizuku-audio/AudioInjector.kt` is written to run in that shell‑uid
service.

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

**The injection and the modem are the same path (red‑team mN5).** Injected audio enters the call
app's **mic uplink**, which is exactly where its Krisp/AGC/VAD sit. So §3 (survive the denoiser)
and §4 (inject) are not independent — they must hold **together** on one live call. That is the
strongest reason the injected payload must be the denoiser‑surviving PHY (pseudo‑speech), and the
reason the decisive test is a live call, not a bench.

**Bottom line (calibrated):** both platform pieces Harmonium needs on desktop have a non‑root
Android **mechanism** through Shizuku's shell uid, on **Android 13+ for the full duplex** (capture
11+, injection needs the 13+ `MODIFY_AUDIO_ROUTING`/`CALL_AUDIO_INTERCEPTION`), **verified in AOSP
source**. What is *not* yet de‑risked: (a) the shell‑uid user‑service architecture above, and
(b) whether a given app's record actually matches the mix on a real device. Those are a ~1‑day
phone experiment and the first thing to run (runbook §3).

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

For Harmonium this means: do the one‑time `adb tcpip` setup (USB once, or any Wi‑Fi once), and
within that boot session the app connects Shizuku over loopback with no network. **Correction
(red‑team M5):** `adb tcpip 5555` sets the *non‑persistent* `service.adb.tcp.port`, cleared on
reboot; `persist.adb.tcp.port` survives but setting it needs root. So without root, after each
**reboot** you re‑arm once over USB (or Wi‑Fi) — not "every boot with no network." Flipping
`adb_wifi_enabled` via `WRITE_SECURE_SETTINGS` (granted once) hits the same Wi‑Fi‑BSSID gate as
the first enable, so USB is the reliable re‑arm. No hotspot or router is ever required; a cable
(or one Wi‑Fi association) at each boot is, unless rooted.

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

I built a self‑contained PoC and ran it in **real Chromium** (`prototypes/webrtc-e2e/`, runs
headless via `node run.js`): the `getUserMedia` swap feeds a synthetic track into a live
`RTCPeerConnection`, and an AES‑GCM **encoded transform** encrypts every outbound frame and
decrypts it on the far peer — **150 frames encrypted / 149 decrypted / 0 failures**. The Android
host + document‑start injection are skeletoned in `prototypes/webview-inject/`.

**Honest scope (red‑team M6):** this proves the *mechanism*, on a page I wrote. Doing it to the
*real* WhatsApp Web / Discord client is categorically harder — you must hook *their*
`RTCPeerConnection` and transform pipeline through CSP, Trusted Types, anti‑tamper, and (Discord)
**DAVE**'s own mandatory encoded transform. So "ride WhatsApp's Opus" is a per‑app device test,
not a settled result. It is still a *lower‑latency, higher‑quality* path than a modem wherever it
holds (you skip "sound → Opus → sound"), and DAVE being built on the same encoded‑transform API
proves the mechanism is production‑real. On Discord you'd be encrypting inside an already‑E2EE
channel — defensible: you still remove trust in Discord's client and key distribution, exactly
Harmonium's thesis. **Strong secondary; the first device test is "can we intercept the real app's
sender frames in a WebView," not a self‑made PeerConnection.**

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
- `crates/harmonium-modem/src/pseudospeech.rs` — **the pseudo‑speech PHY** (new), wired into
  `PhyKind`, with unit tests (loopback bit‑exact, amplitude‑invariance, Gray round‑trip).
- `tools/channel-sim/` — a pure‑Rust RNNoise stage (`--denoise`, via `nnnoiseless`) and the
  `pseudo-speech` PHY in the bake‑off, the `encode_wav`/`decode_wav` examples taught `--phy`, and
  a pinned regression test `denoiser_kills_ofdm_but_not_mfsk`.
- `tools/lab/` — the throwaway GotaTun handshake simulator (separate workspace, like `fuzz/`).
- `docs/android/` — this report, the runbook, `brainstorm-extra.md`, `red-team-review.md`, the
  measurement lab (`lab/`, incl. `bench-results.txt`), and `prototypes/` for all four routes
  (webrtc-e2e — *runs*; webview-inject, shizuku-audio, hardware-endpoint — code skeletons).

Nothing here touches crypto or the `deny.toml` rules. The new PHY and `--denoise` are behind the
existing `Phy`/channel‑sim seams; `cargo test --workspace` is green. Turning pseudo‑speech into
the shipped hostile‑channel voice carrier (non‑coherent variant, Codec 2 700C, channel probe) is
the measured follow‑up in the runbook.

### Red‑team review
A fresh‑eyes reviewer tried to break every claim here; its findings and how each was addressed
(corrections to §2, §4, §5, §6b; the architecture constraint; what's proven vs. still open) are
in `red-team-review.md`. Read it alongside this report — the honest limits are there.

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
