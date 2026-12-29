// Can a page (a) replace getUserMedia with a synthetic mic and (b) put ciphertext straight into Opus RTP payloads?
const { chromium } = require('playwright');
const http = require('http');
(async () => {
  const srv = http.createServer((q, r) => { r.setHeader('content-type', 'text/html'); r.end('<title>x</title>'); }).listen(0);
  const url = `http://localhost:${srv.address().port}/`;
  const b = await chromium.launch({ args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', '--autoplay-policy=no-user-gesture-required'] });
  const p = await b.newPage(); p.on('console', m => console.log('page:', m.text()));
  await p.addInitScript(() => {            // runs before the "call app" page code, as WebView's addDocumentStartJavaScript would
    const real = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
    navigator.mediaDevices.getUserMedia = async c => {
      if (!c || !c.audio) return real(c);
      window.__asked = JSON.stringify(c);
      const ctx = new AudioContext({ sampleRate: 48000 }); await ctx.resume();
      const o = ctx.createOscillator(); o.frequency.value = 1000;
      const d = ctx.createMediaStreamDestination(); o.connect(d); o.start(); return d.stream;
    };
  });
  await p.goto(url);
  const res = await p.evaluate(async () => {
    const out = {};
    const run = async (encrypt) => {
      const s = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true } });
      const cfg = encrypt ? { encodedInsertableStreams: true } : {};
      const a = new RTCPeerConnection(cfg), c = new RTCPeerConnection(cfg);
      a.onicecandidate = e => e.candidate && c.addIceCandidate(e.candidate); c.onicecandidate = e => e.candidate && a.addIceCandidate(e.candidate);
      const snd = a.addTrack(s.getAudioTracks()[0], s);
      const key = await crypto.subtle.generateKey({ name: 'AES-GCM', length: 128 }, false, ['encrypt', 'decrypt']);
      let n = 0, ok = 0, bad = 0, wire = 0, plain = 0, lat = [];
      if (encrypt) {
        const { readable, writable } = snd.createEncodedStreams();
        readable.pipeThrough(new TransformStream({ async transform(f, k) {
          const iv = new Uint8Array(12); new DataView(iv.buffer).setUint32(0, n++); plain += f.data.byteLength;
          const ct = new Uint8Array(await crypto.subtle.encrypt({ name: 'AES-GCM', iv }, key, f.data));
          const o = new Uint8Array(12 + ct.length); o.set(iv); o.set(ct, 12); wire += o.length; f.data = o.buffer; k.enqueue(f); } })).pipeTo(writable);
      }
      const track = await new Promise(async done => {
        c.ontrack = e => {
          if (encrypt) { const { readable, writable } = e.receiver.createEncodedStreams();
            readable.pipeThrough(new TransformStream({ async transform(f, k) { try {
              const u = new Uint8Array(f.data); f.data = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: u.slice(0, 12) }, key, u.slice(12)); ok++; k.enqueue(f); } catch { bad++; } } })).pipeTo(writable); }
          done(e.streams[0]); };
        await a.setLocalDescription(await a.createOffer()); await c.setRemoteDescription(a.localDescription);
        await c.setLocalDescription(await c.createAnswer()); await a.setRemoteDescription(c.localDescription); });
      const el = new Audio(); el.srcObject = track; el.play();
      const ctx = new AudioContext(); await ctx.resume(); const an = ctx.createAnalyser(); an.fftSize = 8192; ctx.createMediaStreamSource(track).connect(an);
      await new Promise(r => setTimeout(r, 5000));
      const spec = new Float32Array(an.frequencyBinCount); an.getFloatFrequencyData(spec);
      let m = 0; for (let i = 1; i < spec.length; i++) if (spec[i] > spec[m]) m = i;
      const st = [...(await c.getStats()).values()].find(x => x.type === 'inbound-rtp');
      a.close(); c.close();
      return { heardHz: Math.round(m * ctx.sampleRate / an.fftSize), level: Math.round(spec[m]), frames: n, ok, bad, plainKbps: +(plain * 8 / 5000).toFixed(1), wireKbps: +(wire * 8 / 5000).toFixed(1), jitterMs: Math.round(1000 * st.jitterBufferDelay / st.jitterBufferEmittedCount) };
    };
    out.syntheticMic = await run(false); out.appAskedFor = window.__asked; out.encryptedFrames = await run(true); return out;
  });
  console.log(JSON.stringify(res, null, 1)); await b.close(); srv.close();
})().catch(e => { console.error(e); process.exit(1); });
