# Harmonic DPSK "pseudo-speech" modem. gen: write a wav of random data. dec: recover it, report BER/throughput.
# usage: pseudo.py gen out.wav seconds  |  pseudo.py dec in.wav seconds
import sys,numpy as np,soundfile as sf
F0,NH,SYM_MS,BITS,SR=150.0,8,24.0,3,48000          # 8 harmonics of 150 Hz, 24 ms symbols, 3 bits/carrier
N=int(SYM_MS*SR/1000); CP=N//6; L=N-CP; df=SR/L
k0=int(round(F0/df)); car=np.arange(1,NH+1)*k0; f=car*df; M=2**BITS
def gray(v): return v^(v>>1)
def bits_per_sym(): return NH*BITS
def data(seconds,seed=1):
    S=int(seconds*SR/N); return np.random.default_rng(seed).integers(0,M,(S,NH)),S
if sys.argv[1]=='gen':
    out,sec=sys.argv[2],float(sys.argv[3]); d,S=data(sec)
    ph=(np.cumsum(gray(d),0)*2*np.pi/M+np.random.default_rng(9).uniform(0,6.28,NH))
    t=(np.arange(N)-CP)/SR
    x=np.concatenate([(np.cos(2*np.pi*f[:,None]*t+ph[s][:,None])).sum(0) for s in range(S)])
    T=np.arange(len(x))/SR; x*=1-0.5*(0.5+0.5*np.cos(2*np.pi*4*T))      # 4 Hz syllabic envelope
    x*=0.5/np.abs(x).max(); x=np.concatenate([np.zeros(4800),x,np.zeros(4800)])
    sf.write(out,x.astype(np.float32),SR,subtype='PCM_16'); print('raw_bps',bits_per_sym()*SR/N,'symbols',S)
else:
    inp,sec=sys.argv[2],float(sys.argv[3]); d,S=data(sec); z,_=sf.read(inp,dtype='float32')
    # Rebuild the exact transmitted signal and cross-correlate to find the true sample offset.
    ph=(np.cumsum(gray(d),0)*2*np.pi/M+np.random.default_rng(9).uniform(0,6.28,NH)); t=(np.arange(N)-CP)/SR
    xt=np.concatenate([(np.cos(2*np.pi*f[:,None]*t+ph[s][:,None])).sum(0) for s in range(S)])
    n=len(z); Lx=min(len(xt),n)
    corr=np.fft.irfft(np.fft.rfft(z[:Lx],2*Lx)*np.conj(np.fft.rfft(xt[:Lx],2*Lx)))
    bo=int(np.argmax(corr[:8000]))
    S2=min(S,(n-bo-N)//N); C=np.stack([np.fft.rfft(z[bo+s*N+CP//2:bo+s*N+CP//2+L])[car] for s in range(S2)])
    dph=np.angle(C[1:]*np.conj(C[:-1])); est=np.round(dph/(2*np.pi/M)).astype(int)%M
    dd=gray(d[1:S2]); ee=est; 
    skip=int(2*SR/N) # drop first ~2 s (envelope ramp)
    we=(dd^ee)[skip:]; errbits=np.stack([(we>>i)&1 for i in range(BITS)]); ber=errbits.mean()
    good=np.all(we==0,axis=1).mean()
    print('offset',bo,'symbols',S2,'BER %.4f'%ber,'sym_ok %.3f'%good,'net_bps~%.0f'%(good*bits_per_sym()*SR/N))
