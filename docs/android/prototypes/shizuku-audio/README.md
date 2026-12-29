# Route A — Shizuku audio (the platform-wide route, report §4/§5)

Virtual microphone into the call app + capture of the call app's output, no root, via the adb
shell UID that Shizuku lends. Works across *every* app and cellular calls because it sits in the
OS audio graph, below the app. This is the primary route.

Files:
- `AudioInjector.kt` — the AudioPolicy injector (mic) + capture (far-end), by reflection over the
  hidden `android.media.audiopolicy` classes, run inside a Shizuku shell-uid UserService.
- `ShizukuArm.kt` — arming Shizuku over loopback with no router/hotspot after a one-time setup.

## Verified from AOSP source (see report §4 for the exact gates)
- Shell UID permissions by version: `RECORD_AUDIO`+`CAPTURE_AUDIO_OUTPUT` (11+),
  `MODIFY_AUDIO_ROUTING`+`CALL_AUDIO_INTERCEPTION` (13+),
  `CAPTURE_VOICE_COMMUNICATION_OUTPUT`+`CAPTURE_MEDIA_OUTPUT` (14+).
- `registerAudioPolicyStatic` from a shell-uid process is exactly what scrcpy does for playback
  capture today; `AudioPolicyService::registerPolicyMixes` allows a non-loopback-render injector
  mix with `MODIFY_AUDIO_ROUTING`.
- `adbd` binds 127.0.0.1 whenever a TCP port is set (`daemon/main.cpp`), so no network is needed
  after a one-time `adb tcpip`.

## THE ONE GATE TO TEST FIRST (needs a real phone — can't be done in the cloud)
Does an **injector** mix registered via the shell UID actually land in a **third-party** app's
microphone stream? AOSP says the permissions and routing allow it, but only a device confirms a
given app records it. Test order on the Mac/phone (minSdk 33):

1. **Capture first (lowest risk, 11+):** port scrcpy's playback-capture exactly, confirm you can
   read another app's rendered audio as `AudioRecord` via `createAudioRecordSink`. If scrcpy's
   `--audio-source=playback` works on your phone, this will.
2. **Injection, UID match:** `injectAsMicrophone(am, uidOf("com.whatsapp"))`, write a 440 Hz tone,
   place a call to a second device, listen. Does the far end hear the tone?
3. **Injection, capture-preset match:** if UID match doesn't route, try `matchVoiceCommCapture()`
   (RULE_MATCH_ATTRIBUTE_CAPTURE_PRESET = VOICE_COMMUNICATION).
4. **Call-redirection route (purpose-built):** `MODE_IN_COMMUNICATION` +
   `AudioManager.getCallUplinkInjectionAudioTrack()` (needs `CALL_AUDIO_INTERCEPTION`, shell has
   it 13+). Try this if the generic mix doesn't feed the app.

If none of 2–4 feed a given app's mic, that app is a hold-out; fall back to Route B (WebView, for
its web client) or Route C (hardware). Capture (step 1) is expected to work regardless.

## Known risks / gotchas
- Hidden-API reflection is version-sensitive (works 13–16 by source; re-check field constants).
- `CREATE_VIRTUAL_DEVICE` (the clean VirtualDeviceManager mic injection) is root/role-only — not
  this route.
- A target app could mark its playback `allowAudioPlaybackCapture=false`; that blocks *capture*
  of its output (step 1) but not injection. Mitigation for capture: use the voice-comm RX stream
  (14+) or the call-redirection downlink extraction.
- Arming caveat: the adbd-loopback restriction Google floated (report §5) would break the
  no-router path if it ships; USB-tethered start or root is the backstop.
