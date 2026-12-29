// in.wav -> real Chromium capture processing -> Opus/RTP -> NetEq -> out.wav     usage: in out seconds ns(0/1) kbps
const { chromium } = require('playwright'); const http = require('http'); const fs = require('fs');
const [inp, outp, secs, ns, kbps] = process.argv.slice(2);
(async () => {
  const srv = http.createServer((q, r) => { r.setHeader('content-type', 'text/html'); r.end('x'); }).listen(0);
  const b = await chromium.launch({ args: ['--use-fake-ui-for-media-stream', '--use-fake-device-for-media-stream', `--use-file-for-fake-audio-capture=${inp}%noloop`, '--autoplay-policy=no-user-gesture-required'] });
  const p = await b.newPage(); await p.goto(`http://localhost:${srv.address().port}/`);
  const b64 = await p.evaluate(async ({ secs, on, kbps }) => {
    const s = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: on, noiseSuppression: on, autoGainControl: on, channelCount: 1 } });
    const a = new RTCPeerConnection(), c = new RTCPeerConnection();
    a.onicecandidate = e => e.candidate && c.addIceCandidate(e.candidate); c.onicecandidate = e => e.candidate && a.addIceCandidate(e.candidate);
    a.addTrack(s.getAudioTracks()[0], s);
    const munge = d => ({ type: d.type, sdp: d.sdp.replace(/useinbandfec=1/g, `useinbandfec=1;maxaveragebitrate=${kbps * 1000}`) });
    const st = await new Promise(async done => { c.ontrack = e => done(e.streams[0]);
      await a.setLocalDescription(await a.createOffer()); await c.setRemoteDescription(munge(a.localDescription));
      await c.setLocalDescription(await c.createAnswer()); await a.setRemoteDescription(munge(c.localDescription)); });
    const el = new Audio(); el.srcObject = st; el.muted = true; el.play();
    const ctx = new AudioContext({ sampleRate: 48000 }); await ctx.resume();
    await ctx.audioWorklet.addModule(URL.createObjectURL(new Blob([`registerProcessor('r',class extends AudioWorkletProcessor{process(i){if(i[0][0])this.port.postMessage(i[0][0].slice());return true}})`], { type: 'text/javascript' })));
    const w = new AudioWorkletNode(ctx, 'r'); const ch = []; w.port.onmessage = e => ch.push(e.data); ctx.createMediaStreamSource(st).connect(w); w.connect(ctx.destination);
    await new Promise(r => setTimeout(r, secs * 1000));
    const n = ch.reduce((x, y) => x + y.length, 0), o = new Float32Array(n); let k = 0; for (const x of ch) { o.set(x, k); k += x.length; }
    const u = new Uint8Array(o.buffer); let t = ''; for (let i = 0; i < u.length; i += 32768) t += String.fromCharCode(...u.subarray(i, i + 32768)); return btoa(t);
  }, { secs: +secs, on: ns === '1', kbps: +kbps });
  const pcm = Buffer.from(b64, 'base64'), h = Buffer.alloc(44);
  h.write('RIFF', 0); h.writeUInt32LE(36 + pcm.length, 4); h.write('WAVEfmt ', 8); h.writeUInt32LE(16, 16); h.writeUInt16LE(3, 20); h.writeUInt16LE(1, 22); h.writeUInt32LE(48000, 24); h.writeUInt32LE(192000, 28); h.writeUInt16LE(4, 32); h.writeUInt16LE(32, 34); h.write('data', 36); h.writeUInt32LE(pcm.length, 40);
  fs.writeFileSync(outp, Buffer.concat([h, pcm])); await b.close(); srv.close();
})().catch(e => { console.error(e); process.exit(1); });
