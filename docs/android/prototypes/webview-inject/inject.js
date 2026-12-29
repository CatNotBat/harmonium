// Harmonium WebView injection — document-start script.
//
// Loaded into a browser-based call app (Discord web, WhatsApp Web) BEFORE the page's own
// scripts, via WebViewCompat.addDocumentStartJavaScript (see MainActivity.kt). It does what
// webrtc-e2e/index.html proves in a browser, but against the real app:
//   1. replaces getUserMedia so the call carries Harmonium audio, and
//   2. AES-GCM-encrypts/decrypts the app's own WebRTC encoded audio frames.
// The key and the decoded-from-peer audio come from the native side over AndroidHarmonium
// (a @JavascriptInterface bridge). NOTHING here is hard-coded secret.
//
// Status: UNTESTED on a device (written from the working browser PoC). Validate per app:
// the app must use getUserMedia (not a native mic) and must not pin its own frame transform.

(() => {
  'use strict';
  const B = window.AndroidHarmonium; // native bridge; undefined when opened in a plain browser

  // --- key from native (hex) -> CryptoKeys ---
  let sendKey, recvKey;
  async function keys() {
    if (sendKey) return;
    const hex = B ? B.getSessionKeyHex() : '149a3f21556360739'.padEnd(64, '0');
    const raw = Uint8Array.from(hex.match(/../g).map(h => parseInt(h, 16)));
    sendKey = await crypto.subtle.importKey('raw', raw, 'AES-GCM', false, ['encrypt']);
    recvKey = await crypto.subtle.importKey('raw', raw, 'AES-GCM', false, ['decrypt']);
  }

  let ivCtr = 0n;
  const nextIv = () => { const iv = new Uint8Array(12);
    new DataView(iv.buffer).setBigUint64(4, ivCtr++); return iv; };

  async function enc(frame, c) {
    const iv = nextIv();
    const ct = await crypto.subtle.encrypt({ name: 'AES-GCM', iv }, sendKey, frame.data);
    const out = new Uint8Array(12 + ct.byteLength); out.set(iv); out.set(new Uint8Array(ct), 12);
    frame.data = out.buffer; c.enqueue(frame);
  }
  async function dec(frame, c) {
    try {
      const b = new Uint8Array(frame.data);
      if (b.byteLength <= 12) return c.enqueue(frame);
      const pt = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: b.slice(0, 12) }, recvKey, b.slice(12));
      frame.data = pt; c.enqueue(frame);
    } catch (e) { /* drop undecryptable */ }
  }
  const wire = (s, t) => s.readable.pipeThrough(new TransformStream({ transform: t })).pipeTo(s.writable);

  // --- (1) synthetic mic: audio Harmonium supplies (here: native PCM over the bridge, or a tone) ---
  function harmoniumStream() {
    const ac = new (window.AudioContext || window.webkitAudioContext)();
    const dst = ac.createMediaStreamDestination();
    if (B && B.pullPcmBase64) {
      // Pull 20 ms Int16 PCM blocks the native modem decoded, feed them in.
      const node = ac.createScriptProcessor(960, 0, 1);
      node.onaudioprocess = e => {
        const out = e.outputBuffer.getChannelData(0);
        const b64 = B.pullPcmBase64(); // "" when nothing ready
        if (!b64) { out.fill(0); return; }
        const bin = atob(b64); for (let i = 0; i < out.length && i * 2 + 1 < bin.length; i++)
          out[i] = ((bin.charCodeAt(i * 2) | (bin.charCodeAt(i * 2 + 1) << 8)) << 16 >> 16) / 32768;
      };
      node.connect(dst);
    } else {
      const osc = ac.createOscillator(); osc.connect(dst); osc.start(); // browser fallback: tone
    }
    ac.resume && ac.resume();
    return dst.stream;
  }

  const realGUM = navigator.mediaDevices && navigator.mediaDevices.getUserMedia
    && navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
  if (navigator.mediaDevices) {
    navigator.mediaDevices.getUserMedia = async (constraints) => {
      if (constraints && constraints.audio) { await keys(); return harmoniumStream(); }
      return realGUM ? realGUM(constraints) : Promise.reject('no gum');
    };
  }

  // --- (2) encrypt/decrypt the app's own encoded frames ---
  // Patch RTCPeerConnection so every sender/receiver we create gets the transform.
  const RealPC = window.RTCPeerConnection;
  if (RealPC) {
    window.RTCPeerConnection = function (...args) {
      const pc = new RealPC(...args);
      const patchSender = s => { try { if (s && s.track && s.track.kind === 'audio' && s.createEncodedStreams)
        keys().then(() => wire(s.createEncodedStreams(), enc)); } catch (e) {} };
      const addTrack = pc.addTrack.bind(pc);
      pc.addTrack = (...a) => { const s = addTrack(...a); patchSender(s); return s; };
      pc.addEventListener('track', e => { try { const r = e.receiver;
        if (r && r.createEncodedStreams) keys().then(() => wire(r.createEncodedStreams(), dec)); } catch (x) {} });
      return pc;
    };
    window.RTCPeerConnection.prototype = RealPC.prototype;
  }

  if (B && B.log) B.log('Harmonium inject.js active');
})();
