# Fresh-eyes brainstorm — ideas and risks not in the main report

Written after the prototypes, deliberately widening the aperture. Ranked within each group by
how much I'd bet on them. Measured items point at `lab/bench-results.txt`.

## A. Handshake — a bigger idea than "resend in idle frames"
The landed fix (resend the handshake in idle frames) attacks the *symptom*. Two structural moves
attack the cause:

1. **Cached sessions + out-of-band first contact (biggest win).** Harmonium's two endpoints are
   cooperating peers who both run the app. They can exchange a key *once* out of band (QR code,
   Signal-style safety number, a pasted code) and then **cache the WireGuard static keys**. Repeat
   calls skip discovery entirely and need only a 1-RTT handshake — or, with a pre-shared symmetric
   key and a cached session, **near-zero** handshake. This turns "19 s" into "instant for anyone
   you've called before," which is the real-world case. The desktop build already has fingerprint
   verification; persist the session from it. **Do this.**

2. **A dedicated ultra-robust handshake PHY (DTMF-class).** The handshake is tiny (two ~100-byte
   packets) and *must* get through; voice is large and can tolerate loss. Use different PHYs for
   the two. A DTMF-like tone-pair alphabet is almost indestructible on any voice channel (it was
   designed to survive the phone network and every denoiser passes it as "a tone"). Send the
   handshake as ~8–12 robust symbols/s; it's slow but it lands on the first try. Then switch to
   OFDM/MFSK for voice. This removes handshake-loss as a failure mode entirely. Pairs well with the
   landed idle-repeat fix. **Strong, cheap to prototype (it's a tiny PHY).**

## B. Modem — what the measurements changed my mind about
- **MFSK, already in the tree, is the denoiser workhorse** — not the new pseudo-speech PHY. Through
  RNNoise+Opus it clears at ~975 bps, FER 0 down to 24 kbps, and tolerates 5–10% loss
  (`bench-results.txt`). It wins because it's **non-coherent / energy-detected**: low-bitrate Opus
  mangles *phase* (which pseudo-speech's DPSK needs) but preserves *tone energy*. I would lead the
  Android hostile-channel PHY with MFSK and treat pseudo-speech as research.
- **Better pseudo-speech = non-coherent.** If pseudo-speech is to beat MFSK, drop DPSK for a
  non-coherent scheme: harmonic on/off keying, pitch-shift keying (f0 ∈ a set), or number-of-
  harmonics keying — all energy-detected, all still "speech-shaped" for the denoiser/VAD. This is
  the single most promising modem experiment left. Measure it with the same `--denoise` harness.
- **Steganographic real-speech (long shot).** Hide bits in actual spoken audio (you really talk;
  data rides in sub-perceptual pitch/formant tweaks). Ultimate denoiser/VAD/neural-codec survival
  because it *is* speech, but low rate and hard. Park it.

## C. Audio-injection — a possible clean non-root path I under-weighted
- **CompanionDeviceManager role → VirtualDeviceManager.** The clean mic-injection API
  (`VirtualDeviceManager` / `VirtualAudioDevice`) needs `CREATE_VIRTUAL_DEVICE` (`internal|role`),
  which I wrote off as root-only. But that role can be granted to a **companion device manager**
  app paired with a BLE/BT device. If Harmonium ships the hardware endpoint (Route C) anyway, the
  app could pair with it, hold the companion role, and potentially reach VDM audio injection
  **without root and without reflection** — cleaner and more update-stable than the AudioPolicy
  reflection. Worth a focused test: does a CDM-role app get `CREATE_VIRTUAL_DEVICE` on stock
  Android 14/15, and can a VDM virtual mic feed a *third-party* call app? If yes, this may beat the
  Shizuku reflection route for rooted-averse users with the gadget.
- **AudioPlaybackCapture opt-out is a capture-only risk, not injection.** An app can set
  `allowAudioPlaybackCapture=false`, blocking capture of *its* output. Injection is unaffected.
  Capture fallback: the voice-comm RX stream (14+) or call-redirection downlink extraction.

## D. Scope sharpening (a non-goal worth stating)
"Just use a Matrix/SIP client you control" is **not** a competing solution — it throws away
Harmonium's whole premise (layer encryption over an app you and your peer already use and do *not*
control). State this in the report so the idea stops coming up: Harmonium's value is precisely the
untrusted-carrier model; a trusted client is a different product.

## E. Modeling gaps to close on the Mac (what my cloud tests cannot cover)
`channel-sim --denoise` uses nnnoiseless + libopus. It does **not** model: NetEq's
accelerate/expand *time-warping*, two independent denoiser instances (send+receive), AGC pumping,
VAD/DTX gating, or full-duplex echo. The real-Chromium harness (`lab/chrome_channel.js`) covers
NetEq + a real APM and I validated **pseudo-speech** through it (BER 1.6% @24k). I did **not** yet
run **MFSK** through that real path, nor anything through VAD/DTX or two-ended denoise. Those are
the first Mac validations (see runbook). Until then, "MFSK survives the denoiser" is proven for
nnnoiseless+Opus and must be reconfirmed through real WebRTC NetEq and on a live call.
