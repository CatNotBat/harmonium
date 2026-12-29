# Route C — external hardware endpoint (the "works everywhere, incl. iOS" fallback)

No Android permissions, no Shizuku, no root — and the only route that works on **iOS**, where
nothing can inject into another app's mic. A small USB-C/Bluetooth gadget *is* the Harmonium
endpoint: the phone sees an ordinary headset; the gadget runs Codec 2 + WireGuard + the modem.
This is the JackPair lineage. Report §6c.

## Shape
```
  your voice ──mic──▶ [ gadget ] ──USB-C Audio Class / BT HFP──▶ phone ──▶ call app ──▶ network
  far end  ◀─speaker─ [ gadget ] ◀──────────────────────────── phone ◀── call app ◀── network
                         │
                 Codec2 + WireGuard + Harmonium modem  (the pure-Rust crates on an MCU/SBC)
```
The phone and the call app are untrusted transport. Two gadgets (you + peer) hold the keys.

## Hardware options, easiest first
1. **Raspberry Pi Zero 2 W as a USB gadget** (fastest to prototype): Linux `g_audio` /
   ConfigFS UAC2 makes it a USB audio device to the phone. The Harmonium crates cross-compile to
   aarch64 and run as-is. Build this first — it's a few hours and reuses all existing Rust.
2. **ESP32-S3** (`tinyusb` UAC2): cheap, battery-friendly, but you'd need Codec 2 + a modem
   in C/Rust-no_std on the MCU. More work; good for a product, not a first test.
3. **RP2040** (`TinyUSB` UAC2): similar to ESP32-S3, no Wi-Fi needed (keys exchanged over the
   audio link itself, as Harmonium already does).

## The one extra channel to survive
Over **USB Audio Class** the phone gets raw PCM — same as the desktop virtual mic, so the modem
behaves exactly as in `channel-sim` (and the app may still run noise suppression → use the MFSK
or pseudo-speech PHY, see `../../lab/bench-results.txt`).

Over **Bluetooth HFP** there is a *second* codec (CVSD 64 kbps, or mSBC ~wideband) and the phone
treats it as a headset mic. Test the modem through mSBC specifically — it's narrower than Opus.
Prefer USB-C Audio for the first prototype to avoid the BT codec unknown.

## Why keep it even though Route A exists
- It's the iOS answer.
- It needs zero OS cooperation, so no app update or OEM quirk can break it.
- It's the most clearly-defensible route (a headset you own, doing math).

## First test on the Mac/bench
Flash a Pi Zero 2 W as a UAC2 gadget, run the Harmonium CLI's call engine on it reading/writing
the USB audio device instead of PipeWire, plug into a phone, place a Discord call to a second
setup, and confirm the link comes up and audio is intelligible. All the Rust already exists; only
the audio I/O backend changes (swap `harmonium-audio`'s PipeWire backend for ALSA on the gadget).
