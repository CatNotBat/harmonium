# Route B — "be your own web client" (WebView + WebRTC Encoded Transform)

No modem, no Shizuku, no root. Host a browser-based call app (WhatsApp Web, Discord web) in a
WebView, feed it Harmonium audio through a swapped `getUserMedia`, and AES-GCM-encrypt the app's
own encoded Opus frames so the platform carries ciphertext at full call quality. Report §6b.

## What's proven vs. what's a skeleton
- **Proven, in a real browser** (`../webrtc-e2e/`, headless Chromium): the `getUserMedia` swap and
  the encrypted encoded-transform round-trip. Result: 150 frames encrypted / 149 decrypted / 0
  failures. Run it yourself: `cd ../webrtc-e2e && node run.js`.
- **Skeleton, untested on a device**: `MainActivity.kt` (WebView host + JS bridge) and `inject.js`
  (document-start injection against the live app).

## The three device unknowns to test on the Mac/phone
1. Does the target app call `getUserMedia` (so the swap feeds it), or a native path? (WhatsApp
   Web / Discord web: yes, they're WebRTC pages.)
2. Does the app create its `RTCPeerConnection` audio sender *after* our `RTCPeerConnection` patch
   runs? `addDocumentStartJavaScript` runs before page scripts, so yes — but verify.
3. Does the app pin its own frame transform or SFrame/DAVE? Discord's DAVE already uses encoded
   transforms; layering ours is possible but needs care (encrypt the plaintext before DAVE, or
   accept DAVE alone). WhatsApp Web is simpler.

## Caveats
- Per-app and brittle across app updates; this is the *secondary* route. The Shizuku modem route
  (`../shizuku-audio/`) is platform-wide. Keep both.
- Respect each app's terms; this is for your own calls with a consenting peer.
