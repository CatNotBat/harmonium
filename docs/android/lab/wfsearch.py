# Search for a data waveform that an ML denoiser (RNNoise) believes is speech, then Opus at low rate.
import numpy as np, ctypes, ctypes.util, itertools, sys, time
from multiprocessing import Pool
from pyrnnoise import RNNoise
O=ctypes.CDLL(ctypes.util.find_library('opus')); 
for f in('opus_encoder_create','opus_decoder_create'): getattr(O,f).restype=ctypes.c_void_p
def opus(x,br):
    e=ctypes.c_int(); E=ctypes.c_void_p(O.opus_encoder_create(48000,1,2048,ctypes.byref(e))); D=ctypes.c_void_p(O.opus_decoder_create(48000,1,ctypes.byref(e)))
    O.opus_encoder_ctl(E,4002,ctypes.c_int(br)); b=(ctypes.c_ubyte*4000)(); o=[]
    for i in range(0,len(x)-959,960):
        f=x[i:i+960].astype(np.float32); y=np.zeros(960,np.float32); P=ctypes.POINTER(ctypes.c_float)
        n=O.opus_encode_float(E,f.ctypes.data_as(P),960,b,4000); O.opus_decode_float(D,b,n,y.ctypes.data_as(P),960,0); o.append(y)
    return np.concatenate(o)
def rnn(x):
    r=RNNoise(48000); q=(np.clip(x,-1,1)*32767).astype(np.int16); o=[];p=[]
    for a,f in r.denoise_chunk(q[None,:]): o.append(np.asarray(f).reshape(-1)); p.append(float(np.mean(a)))
    return np.concatenate(o).astype(np.float32)/32768, np.mean(p)
SEC=8
def one(c):
    f0,nh,sym,tilt,am,bits=c; rng=np.random.default_rng(1); N=int(sym*48); cp=N//6; L=N-cp; df=48000/L
    if abs(f0/df-round(f0/df))>1e-6: return None
    k0=int(round(f0/df)); car=np.arange(1,nh+1)*k0; f=car*df
    S=int(SEC*48000/N); d=rng.integers(0,2**bits,(S,nh)); ph=np.cumsum(d,0)*2*np.pi/2**bits+rng.uniform(0,6.28,nh)
    A=10**(-tilt*np.log2(np.maximum(f,300)/300)/20); t=(np.arange(N)-cp)/48000
    X=np.concatenate([(A[:,None]*np.cos(2*np.pi*f[:,None]*t+ph[s][:,None])).sum(0) for s in range(S)])
    T=np.arange(len(X))/48000; X*=1-am*(0.5+0.5*np.cos(2*np.pi*4*T)); X*=0.5/np.abs(X).max()
    X=np.concatenate([np.zeros(4800),X,np.zeros(4800)]); r=[]
    Y,p=rnn(X); g=20*np.log10(np.sqrt(np.mean(Y**2)/np.mean(X**2))+1e-9)
    for br in(24000,64000):
        Z=opus(Y,br); n=min(len(Z),len(X)); F=np.fft.rfft(Z[:n],2*n); lag=int(np.argmax(np.fft.irfft(F*np.conj(np.fft.rfft(X[:n],2*n)))[:4000]))
        Z=Z[lag+4800:]; m=min(S,(len(Z)-N)//N); C=np.stack([np.fft.rfft(Z[s*N+cp//2:s*N+cp//2+L])[car] for s in range(m)])
        e=np.round(np.angle(C[1:]*np.conj(C[:-1]))/(2*np.pi/2**bits)).astype(int)%2**bits; z=d[1:m]
        gray=lambda v:v^(v>>1); w=(gray(e)^gray(z))[int(1.5*48000/N):]; ber=np.stack([(w>>i)&1 for i in range(bits)]).mean((0,1)); ber=np.clip(ber,1e-4,.5)
        cap=(1+ber*np.log2(ber)+(1-ber)*np.log2(1-ber)).sum()*bits*48000/N; r+=[ber.mean(),cap]
    return c,p,g,r
if __name__=='__main__':
    t0=time.time(); G=[c for c in itertools.product((100,150,200,250,300),(8,14,24),(12,24,48),(0,3,6),(0,.6),(1,2))]
    with Pool(4) as P: R=[]; 
    P=Pool(4)
    for r in P.imap_unordered(one,G):
        if r: R.append(r)
        if time.time()-t0>70: break
    P.terminate(); print(len(R),'layouts tried of',len(G),'in %.0fs'%(time.time()-t0)); print('f0 nh sym_ms tilt am bits | voiceprob gain | BER24k cap24k | BER64k cap64k')
    for c,p,g,r in sorted(R,key=lambda r:-r[3][1])[:12]: print(c,'| %.2f %5.1f | %.3f %5.0f | %.3f %5.0f'%(p,g,*r))
