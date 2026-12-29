import sys, numpy as np, soundfile as sf
# usage: ns.py in.wav out.wav rnnoise|webrtc0..webrtc4 ; offline noise suppressors, 48k mono in/out
inp,out,kind=sys.argv[1:4]; x,_=sf.read(inp,dtype='float32')
if kind=='rnnoise':
    from pyrnnoise import RNNoise
    r=RNNoise(48000); pcm=(np.clip(x,-1,1)*32767).astype(np.int16); o=[];p=[]
    for prob,fr in r.denoise_chunk(pcm[None,:]): o.append(np.asarray(fr).reshape(-1)); p.append(float(np.mean(prob)))
    y=np.concatenate(o).astype(np.float32); y=y/32768 if np.abs(y).max()>2 else y
    print('mean voice prob %.2f'%np.mean(p),end=' ')
else:
    from webrtc_noise_gain import AudioProcessor
    from scipy.signal import resample_poly
    z=resample_poly(x,1,3); pcm=(np.clip(z,-1,1)*32767).astype(np.int16); a=AudioProcessor(0,int(kind[-1])); o=[]
    for i in range(0,len(pcm)-159,160): o.append(np.frombuffer(a.Process10ms(pcm[i:i+160].tobytes()).audio,dtype=np.int16))
    y=resample_poly(np.concatenate(o).astype(np.float32)/32768,3,1).astype(np.float32)
n=min(len(x),len(y)); print('gain %.1f dB'%(20*np.log10(np.sqrt(np.mean(y[:n]**2))/np.sqrt(np.mean(x[:n]**2))+1e-9)))
sf.write(out,y,48000,subtype='FLOAT')
