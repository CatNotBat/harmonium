# Red-team review (fresh-eyes critique) and how it was addressed

A separate reviewer with no stake in the plan went through the committed work (`e8bbed9`) —
docs, the handshake code, the lab, the modem, and the fetched AOSP sources — and tried to break
every claim. Its verdict and my responses are below. The review ran *before* the pseudo-speech
PHY / `--denoise` / real-WebRTC work in this round was finished, so some of its blockers are
already answered by that work; where so, it's marked **CLOSED**, otherwise **OPEN (Mac/phone)**.

## Reviewer's bottom line
The handshake fix is **correct and safe** (it verified the WireGuard edge cases in GotaTun
0.10.2 source). The two load-bearing Android claims (§3 pseudo-speech survives Krisp on a live
call; §4 Shizuku can inject a mic) were **stitched from partial evidence** and overstated. The
lab's headline baseline seconds are a **noisy single sample**.

## Blockers and responses

**B1 — pseudo-speech was never measured end-to-end; RNNoise and Opus were tested separately, and
the decoder had oracle sync (rebuilt the transmitted waveform from the known data to find the
offset).**
→ **Largely CLOSED this round.** `channel-sim` now has a pure-Rust RNNoise `--denoise` stage that
composes RNNoise→Opus in one pipeline, and it runs the **real** `pseudospeech.rs` demod (chirp
sync + reference symbol + cyclic-prefix timing tracking — *no* oracle sync). Result: OFDM FER
1.00 (dead), pseudo-speech FER 0 at 24 kbps. Pseudo-speech also ran through the **real Chromium
WebRTC NetEq + APM** path (28/28 frames at 24 kbps). **Still OPEN (Mac/phone):** a single
composed bench and a one-way NetEq run are not a live call. Two independent denoiser instances
(send+receive), full-duplex echo + AEC adaptation, AGC pumping the envelope, DTX/VAD gating, and
two-phone clock drift are **unmeasured**. The headline is downgraded from "cracks it" to "the
lead candidate, proven against the denoiser and the jitter buffer separately and in composition
offline, not yet on a live two-phone call."

**B2 — §4 conflates "shell has the permission" with "an app proxying one binder call through
Shizuku gets it for this stateful API." The only architecture that works is scrcpy's: run the
AudioPolicy + AudioRecord/AudioTrack *inside a shell-uid process* (a Shizuku user-service /
`app_process`) and shuttle PCM over IPC.** The reviewer verified in AOSP/LineageOS source that
the native routing really does consult an injector mix against another app's record, and that
the register gate checks the binder caller's uid.
→ **Acknowledged; design fixed.** `AudioInjector.kt` already states it must run inside a Shizuku
UserService (shell-uid). The report §4 now says this explicitly and stops reading as in-app.
Still the **one gate to test on a real phone** (unchanged): does the injector mix land in a
third-party app's mic?

## Major

**M3 — the lab's baseline seconds (19.7 live / 63.1 bad) are one high-variance draw; only the
*loss* RNG is seeded, while WireGuard ephemerals/indices/jitter come from `OsRng`. The "repeat
when idle" result is bit-stable across runs; the baseline tail swings (live max 14.6–20.3, bad
47–85).**
→ **Report reworded** to present the result as a direction — "tens of seconds with occasional
total failures → consistently <6–8 s, zero failures" — and to flag the baseline as a noisy
single sample. The fix's correctness doesn't depend on the exact baseline number. Also noted: lab
loss is iid; real loss is bursty, which would *reduce* the fix's absolute benefit (a burst-loss
model is a good lab follow-up).

**M4 — the handshake fix is validated on OFDM, but the whole document's premise is the hostile
channel where OFDM gets 0 frames. The two deliverables (fast handshake, survive-Krisp modem) are
validated on different channels, never together.**
→ **Acknowledged in the report.** The fix itself is PHY-agnostic (it resends in idle frames at
the link layer), but the *timing numbers* are OFDM-specific; pseudo-speech's frame length changes
them. The real answers are cached sessions (near-zero handshake for repeat peers) and a dedicated
ultra-robust handshake PHY — see `brainstorm-extra.md` §A. Re-run the handshake lab/test with the
pseudo-speech frame once that PHY is the voice carrier.

**M5 — "no router on every boot" is wrong for non-root. `adb tcpip 5555` sets the
*non-persistent* `service.adb.tcp.port`, cleared on reboot; `persist.adb.tcp.port` needs
root/privileged setprop. So after a reboot you need USB or Wi-Fi to re-arm. Loopback-forever
holds within a boot session, not across reboots, without root.**
→ **Factual correction applied** to §0 and §5. Within a boot session: loopback, no router. Across
reboots without root: re-arm once over USB (or Wi-Fi once). Root is the only boot-persistent
path. Also noted: flipping `adb_wifi_enabled` hits the same BSSID gate as the first enable, and
`WRITE_SECURE_SETTINGS` must be granted once.

**M6 — §6b "I verified both halves work" is a self-authored toy page. Hooking the *real*
WhatsApp Web / Discord client means defeating their CSP, Trusted Types, anti-tamper, and (Discord)
DAVE's own mandatory encoded transform — categorically harder.**
→ **Softened.** The browser PoC proves the *mechanism* (getUserMedia swap + AES-GCM encoded
transform: 150/149 frames). Riding a real app's Opus is a per-app device test; the prototype
README lists the three unknowns incl. DAVE. Report §6b reworded to match.

## Minor (verified-fine, plus small fixes)

- **mN1 — handshake code is correct and safe.** Verified in GotaTun source: a replayed
  initiation is rejected by timestamp (`WrongTai64nTimestamp`); a duplicate response finds no
  `InitSent` and is dropped (`UnexpectedPacket`) with no desync; fail-closed is preserved
  (`next_frame` only ever queues a public handshake packet, never mic audio); `is_handshake`
  (first byte 1/2) is correct. Two benign doc imprecisions fixed: the resend guard is `!is_up()`,
  which *also* fires during the 120 s rekey window on a healthy call (safe — the resent packet is
  either the fresh rekey init, which helps, or a stale one the peer rejects); and a ≤250 ms
  post-reset window can resend a stale handshake (peer rejects by timestamp; just wasteful). The
  code comment was corrected from "while the link is down."
- **mN2/mN3 — capture-side gates:** VOICE_COMMUNICATION capture may be *silenced* for UID-match
  rules; prefer the capture-preset path + the 14+ permission. Target apps can set
  `allowAudioPlaybackCapture=false`, blocking capture (not injection). Injection match: UID is
  more robust than capture-preset but leans on version-fragile reflection; all positive rule
  dimensions must match or it routes nothing. Folded into the shizuku-audio README test plan.
- **mN5 — the key simultaneity point:** injected modem audio enters Discord's *mic uplink*, which
  is exactly where Krisp/AGC/VAD run. So §3 (survive NS) and §4 (inject) are the **same path** and
  must hold **together** on one call — nothing has tested that yet. This is now stated in the
  report and is the strongest reason the injected payload must be the denoiser-surviving PHY.
- **mN6 — build state:** the WIP tree briefly failed to compile (`selftest.rs` missing
  `denoise`); that is **fixed** and `cargo test --workspace` is green again.

## Reviewer's re-ordering (adopted into the runbook)
Do the two kill-switch experiments **first**, before porting crates or polishing the PHY:
1. Does injection via a Shizuku **shell-uid user-service** land in Discord/WhatsApp's mic on a
   real 13+ phone?
2. Does the surviving PHY decode on a **live full-duplex call between two devices** with Krisp/NS
   on? Both are ~1-day tests and either can end the approach.
