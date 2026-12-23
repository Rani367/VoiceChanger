"""Second implementation of the live path, written from docs/engines/chatterbox.md alone. Replays the golden vectors through the graphs."""
import numpy as np, onnxruntime as ort, math
R=__import__('pathlib').Path(__file__).resolve().parents[3].as_posix()+'/'; G=R+'testdata/golden/chatterbox/'
def S(n):
    o=ort.SessionOptions(); o.intra_op_num_threads=1; s=ort.InferenceSession(R+f'models/onnx/chatterbox/{n}.onnx',o,providers=['CPUExecutionProvider']); return lambda **k: s.run(None,k)
tokenizer,encoder,prompt,cached,vocoder,pmel,speaker=map(S,('tokenizer','encoder_mf','prompt_mf','cached_mf','vocoder','prompt_mel','speaker'))
f=lambda *a:np.array(a,np.float32)
def bank(src,dst,H=24):
    g=math.gcd(src,dst); up,down=dst//g,src//g; c=.94*min(1,up/down); half=math.ceil(H/c); k=np.arange(-half,half+1); h=[]
    for r in range(up):
        d=k-((r*down)%up)/up; w=np.sinc(c*d)*np.cos(np.pi*d*c/(2*H))**2; w[np.abs(d*c/H)>=1]=0; h.append(w/w.sum())
    return np.array(h,np.float32),up,down,half
def resample(x,a,b):
    h,up,down,half=bank(a,b); y=np.zeros(-(-len(x)*up//down),np.float32); X=np.concatenate([np.zeros(half),x,np.zeros(half+down)])
    for m in range(len(y)): q=m*down//up; y[m]=np.dot(h[m%up],X[q:q+2*half+1])
    return y
z=np.load(G+'resample.npz'); print('resample',max(np.abs(resample(z['in_48k'],48000,16000)-z['out_16k']).max(),np.abs(resample(z['in_48k'],48000,24000)-z['out_24k']).max(),np.abs(resample(z['out_24k'],24000,48000)-z['back_48k']).max(),np.abs(resample(z['out_24k'],24000,16000)-z['from24_16k']).max()))
def gate(l,hist):
    fl=min(np.mean(hist[i:i+5]) for i in range(len(hist)-4)) if len(hist)>=5 else min(hist)
    thr=max(-65,min(fl+9,max(max(hist),-28)-22)); sp=[v>thr for v in l]
    return np.array([not any(sp[j] for j in range(max(0,i-2),min(len(l),i+3))) for i in range(len(l))])
z=np.load(G+'quiet.npz'); L=[10*np.log10(np.mean(z['in_wav16'][i*640:(i+1)*640].astype(np.float64)**2)+1e-18) for i in range(250)]
print('levels',np.abs(L-z['in_levels']).max(),'gate',(gate(L,L)!=z['out_file']).sum(),(gate(L[10:60],L[:60])!=z['out_live_60']).sum())
v=np.load(G+'voice_p276.npz'); w16,w24=v['in_wav16'],v['in_wav24']; n=min(250,len(w24)//960,len(w16)//640)
tok=tokenizer(wav16=w16[None,:n*640],peak=f(-10))[0]; mel=pmel(wav24=w24[None,:n*960])[0]; xv=speaker(wav16=w16[None])[0]
print('voice tokens',(tok!=v['tokens']).sum(),'mel',np.abs(mel-v['mel']).max(),'xv',np.abs(xv-v['xvector']).max())
mu,spk=encoder(tokens=tok,xvector=xv); x=np.load(R+'models/onnx/chatterbox/prompt_noise.npy')[...,:2*n]; steps=[(0,.5),(.5,1)]; st=[]
for t,r in steps: q,K,V,C=prompt(x=x,mu=mu,spk=spk,cond=mel,t=f(t),r=f(r)); x=x+f(r-t)*q; st.append((t,r,K,V,C))
g=np.load(G+'stream.npz'); B,L_,C_,W,X,Vv=8,5,12,32,480,10; N=g['noise'][None]; used=0
wav=np.zeros(W*640,np.float32); lev=[]; peak=1.5; m=np.zeros((1,80,0),np.float32); noise=m; tail=None; c=0; out=[]; terr=0
for b in range(10):
    new=g['in_wav16'][b*B*640:(b+1)*B*640]; wav=np.concatenate([wav,new])[-W*640:]
    tk,top=tokenizer(wav16=wav[None],peak=f(peak)); peak=max(peak,float(top[0]))
    lev=(lev+[10*np.log10(np.mean(new[i*640:(i+1)*640].astype(np.float64)**2)+1e-18) for i in range(B)])[-250:]; k=min(W,len(lev))
    tk=tk.copy(); tk[0,:W-k]=4299; q=gate(lev[-k:],lev); tk[0,W-k:][q]=4299
    tk=tk[:,W-(c+B+L_):]; terr+=(tk[0,c:]!=g['tokens'][b]).sum()
    mu,spk=encoder(tokens=np.concatenate([tok[:,-25:],tk],1),xvector=xv); mu=mu[...,50:-6]; F=2*(c+B+L_-3); assert mu.shape[2]==F
    need=F-noise.shape[2]; noise=np.concatenate([noise,N[...,used:used+need]],2); used+=need
    cond=np.zeros_like(mu); cond[...,:2*c]=m[...,m.shape[2]-2*c:]; x=noise
    for t,r,K,V,Cv in st: x=x+f(r-t)*cached(x=x,mu=mu,spk=spk,cond=cond,t=f(t),r=f(r),keys=K,values=V,conv=Cv)[0]
    y=x[...,2*c:]; h=min(Vv,m.shape[2]); a=vocoder(mel=np.concatenate([m[...,m.shape[2]-h:],y],2))[0][0,h*480:]
    o=a[:B*960].copy()
    if tail is not None: fd=np.float32(.5-.5*np.cos(np.pi*(np.arange(X)+.5)/X)); o[:X]=tail*(1-fd)+o[:X]*fd
    out.append(o); tail=a[B*960:B*960+X]; m=np.concatenate([m,y[...,:2*B]],2)[...,-max(2*C_,Vv):]
    c2=min(C_,c+B); noise=noise[...,2*(c+B-c2):]; c=c2
o=np.concatenate(out); print('stream: token mismatches',terr,'noise used',used,'of',N.shape[2],'max audio error',np.abs(o-g['out_wav24']).max(),'level',np.abs(o).max())
