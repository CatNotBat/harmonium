# Measurement lab (throwaway scripts)

Not part of the build. These are the harnesses the cloud session used to measure the modem
against real channels. See `../macbook-runbook.md` §1 for setup and how to run them.

- `wfsearch.py` — parameter search for a "pseudo-speech" waveform that survives RNNoise + Opus.
- `pseudo.py` — generate/decode the chosen harmonic DPSK waveform; reports BER and throughput.
- `ns.py` — run a wav through a noise suppressor (RNNoise, or WebRTC NS levels 0–4).
- `chrome_channel.js` — push a wav through a REAL Chromium WebRTC graph (NS/AEC/AGC + Opus + NetEq).
- `webrtc_probe.js` — proves a synthetic getUserMedia mic + AES-GCM Opus encoded-transforms in Chromium.

Python deps: numpy scipy soundfile pyrnnoise webrtc-noise-gain. Node: playwright (+ chromium).
