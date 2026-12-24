import zipfile, json, io, re, wave, struct, math, random
import numpy as np
OUT='/home/claude/packs'
def zw(path, files):
    with zipfile.ZipFile(path,'w',zipfile.ZIP_DEFLATED) as z:
        for n,b in files.items(): z.writestr(n,b)

# ---------------- boards: more flat colour themes ----------------
flat={
'sky':('Sky','#e6f0fa','#6f9fd8'),'teal':('Teal','#e0f2f1','#3b8f8a'),'lavender':('Lavender','#efe8f7','#8e7bb5'),
'lemon':('Lemon','#fff9d6','#c9b458'),'peach':('Peach','#ffe9dc','#e39a73'),'pistachio':('Pistachio','#eef6d9','#8aa65a'),
'steel':('Steel','#d9dee6','#6a7a90'),'sand':('Sand','#f1e4c8','#b99c68'),'cherry':('Cherry','#f7e1e1','#b34a4a'),
'mocha':('Mocha','#e7d6c4','#7a5a45'),'graphite':('Graphite','#b8bcc4','#3e444e'),'forest':('Forest','#dcebd6','#3e6b45'),
'navy':('Navy','#cfd8ec','#2c3f6b'),'plum':('Plum','#eadcf0','#6e3f7d'),'orange':('Orange','#ffe6cc','#e07b2c'),
'mint':('Mint','#e0f7ec','#46a67c'),'classic-green':('Classic green','#eeeed2','#769656'),'night':('Night','#8d93a6','#2b3040'),
'gold':('Gold','#f6e7b4','#c79a2e'),'ocean':('Ocean','#cfe8f3','#2d7d9a'),'carbon':('Carbon','#9aa0a6','#2b2f33'),
'paper':('Paper','#f5f0e1','#9b8f73'),'candy':('Candy','#ffe0f0','#ff7fb0'),'olive-grove':('Olive grove','#e8ecd0','#7f8a45'),
'tournament-blue':('Tournament blue','#e8eef4','#4f79a8'),'brick':('Brick','#f0dcd0','#a8553d'),'ink':('Ink','#c9ccd6','#1f2233'),
'sunrise':('Sunrise','#fff1d0','#e8864a'),'glacier':('Glacier','#eaf6fb','#7ab6cf'),'espresso':('Espresso','#d9c3ad','#4a3326'),
}
for k,(n,l,d) in flat.items():
    zw(f'{OUT}/Boards/{k}.zip',{'board.json':json.dumps({'name':n,'light':l,'dark':d})})

# ---------------- piece colour variants of Cburnett ----------------
src=zipfile.ZipFile(f'{OUT}/Pieces/cburnett.zip')
variants={'cburnett-gold':('Cburnett Gold','#f6d77a','#33405e'),'cburnett-ice':('Cburnett Ice','#e3f1ff','#2c3e57'),
 'cburnett-rose':('Cburnett Rose','#ffd9e3','#5b2a4a'),'cburnett-mint':('Cburnett Mint','#dff7e6','#1f5a45'),
 'cburnett-sunset':('Cburnett Sunset','#ffd9a8','#7a2a2a'),'cburnett-slate':('Cburnett Slate','#f2f2f2','#5b6573')}
for k,(n,lc,dc) in variants.items():
    files={}
    for name in src.namelist():
        if not name.endswith('.svg'): continue
        t=src.read(name).decode()
        if name[0]=='w': t=t.replace('fill="#fff"',f'fill="{lc}"')
        else: t=t.replace('fill="#000"',f'fill="{dc}"')
        files[name]=t.encode()
    files['pack.json']=json.dumps({'name':n,'source':'recoloured Cburnett (lichess-org/lila)'}).encode()
    zw(f'{OUT}/Pieces/{k}.zip',files)

# ---------------- synthesised sound sets (original, royalty-free) ----------------
SR=44100
def env(n, a=0.004, d=0.12):
    t=np.arange(n)/SR; e=np.minimum(1,t/a)*np.exp(-t/d); return e
def tone(f,dur,d=0.12,a=0.004,harm=((1,1.0),),noise=0.0):
    n=int(SR*dur); t=np.arange(n)/SR; y=np.zeros(n)
    for m,g in harm: y+=g*np.sin(2*np.pi*f*m*t)
    if noise: y+=noise*np.random.randn(n)
    return y*env(n,a,d)
def lp(y,k):  # simple moving-average low-pass
    if k<=1: return y
    return np.convolve(y,np.ones(k)/k,mode='same')
def norm(y,peak=0.8):
    m=np.max(np.abs(y))+1e-9; return y/m*peak
def seq(parts,total=None):
    total=total or max(o+len(p) for o,p in parts)
    y=np.zeros(int(total))
    for o,p in parts:
        o=int(o); y[o:o+len(p)]+=p[:len(y)-o]
    return y
def wav(y):
    b=io.BytesIO(); w=wave.open(b,'wb'); w.setnchannels(1); w.setsampwidth(2); w.setframerate(SR)
    w.writeframes((np.clip(norm(y),-1,1)*32767).astype('<i2').tobytes()); w.close(); return b.getvalue()
random.seed(3); np.random.seed(3)
def wood(f=170,d=0.045,vol=1.0):
    n=int(SR*0.16); t=np.arange(n)/SR
    click=lp(np.random.randn(n),6)*np.exp(-t/0.006)
    body=np.sin(2*np.pi*f*t)*np.exp(-t/d)+0.5*np.sin(2*np.pi*f*2.3*t)*np.exp(-t/(d*0.7))
    return vol*(0.7*click+body)
def S(ms): return int(SR*ms/1000)
sets={}
# wood
sets['wood']=('Wood',{'move':wood(),'capture':seq([(0,wood(150,0.05)),(S(55),wood(210,0.04,0.8))]),
 'check':seq([(0,wood(190)),(S(90),tone(880,0.25,0.12,harm=((1,1),(2,.3))) *0.4)]),
 'castle':seq([(0,wood(200)),(S(110),wood(150))]),
 'promote':seq([(0,tone(523,0.18,0.1)),(S(90),tone(659,0.18,0.1)),(S(180),tone(784,0.3,0.2))]),
 'game-start':seq([(0,wood(160)),(S(120),wood(200)),(S(240),tone(392,0.35,0.2)*0.5)]),
 'game-end':seq([(0,tone(392,0.3,0.18)),(S(180),tone(294,0.5,0.3))]),
 'illegal':tone(110,0.22,0.1,harm=((1,1),(3,.5)),noise=0.15)})
# soft
def soft(f,dur=0.22,d=0.09): return tone(f,dur,d,a=0.012,harm=((1,1),(2,.25)))
sets['soft']=('Soft',{'move':soft(440),'capture':seq([(0,soft(330)),(S(60),soft(262))]),
 'check':seq([(0,soft(523)),(S(100),soft(659))]),'castle':seq([(0,soft(392)),(S(90),soft(494))]),
 'promote':seq([(0,soft(523)),(S(80),soft(659)),(S(160),soft(784,0.35,0.2))]),
 'game-start':seq([(0,soft(392,0.3,0.15)),(S(130),soft(523,0.4,0.2))]),
 'game-end':seq([(0,soft(523,0.3,0.15)),(S(160),soft(392,0.3,0.15)),(S(320),soft(330,0.5,0.3))]),
 'illegal':soft(180,0.25,0.12)})
# glass
def glass(f,dur=0.45,d=0.18): return tone(f,dur,d,a=0.002,harm=((1,1),(2.76,.5),(5.4,.25)))
sets['glass']=('Glass',{'move':glass(1320,0.25,0.07),'capture':seq([(0,glass(1100,0.3,0.09)),(S(50),glass(1480,0.3,0.09))]),
 'check':seq([(0,glass(1568,0.4,0.15)),(S(100),glass(1568,0.4,0.15))]),'castle':seq([(0,glass(1175,0.3,0.1)),(S(80),glass(1397,0.3,0.1))]),
 'promote':seq([(0,glass(1047)),(S(90),glass(1319)),(S(180),glass(1568,0.6,0.25))]),
 'game-start':seq([(0,glass(988,0.5,0.2)),(S(150),glass(1319,0.6,0.25))]),
 'game-end':seq([(0,glass(1319,0.5,0.2)),(S(200),glass(988,0.5,0.2)),(S(400),glass(740,0.8,0.35))]),
 'illegal':tone(220,0.2,0.08,harm=((1,1),(2,.6)),noise=0.1)})
# arcade
def sq(f,dur=0.1,d=0.06):
    n=int(SR*dur); t=np.arange(n)/SR; y=np.sign(np.sin(2*np.pi*f*t)); return y*np.exp(-t/d)*0.6
sets['arcade']=('Arcade',{'move':sq(660,0.07,0.04),'capture':seq([(0,sq(440,0.06,0.04)),(S(50),sq(220,0.1,0.06))]),
 'check':seq([(0,sq(880,0.07,0.05)),(S(80),sq(1175,0.12,0.07))]),'castle':seq([(0,sq(523,0.06)),(S(60),sq(659,0.06)),(S(120),sq(784,0.08))]),
 'promote':seq([(0,sq(523,0.07)),(S(70),sq(659,0.07)),(S(140),sq(784,0.07)),(S(210),sq(1047,0.15,0.09))]),
 'game-start':seq([(0,sq(392,0.08)),(S(90),sq(523,0.08)),(S(180),sq(659,0.16,0.1))]),
 'game-end':seq([(0,sq(523,0.1)),(S(110),sq(415,0.1)),(S(220),sq(330,0.1)),(S(330),sq(262,0.3,0.15))]),
 'illegal':sq(120,0.18,0.1)})
# click
def clk(f=2200,vol=1.0):
    n=int(SR*0.05); t=np.arange(n)/SR; return vol*(np.random.randn(n)*0.5+np.sin(2*np.pi*f*t))*np.exp(-t/0.004)
sets['click']=('Click',{'move':clk(),'capture':seq([(0,clk(1600)),(S(35),clk(2600))]),'check':seq([(0,clk(2200)),(S(70),clk(3200))]),
 'castle':seq([(0,clk(1800)),(S(60),clk(2400))]),'promote':seq([(0,clk(2000)),(S(50),clk(2600)),(S(100),clk(3200))]),
 'game-start':seq([(0,clk(1500)),(S(90),clk(2200))]),'game-end':seq([(0,clk(2600)),(S(100),clk(1900)),(S(200),clk(1300))]),
 'illegal':tone(140,0.15,0.06,harm=((1,1),(2,.4)),noise=0.1)})
for k,(n,d) in sets.items():
    files={f'{e}.wav':wav(y) for e,y in d.items()}
    files['pack.json']=json.dumps({'name':n,'source':'synthesised for CFP (original)'}).encode()
    zw(f'{OUT}/Sounds/{k}.zip',files)

# ---------------- robot (Lichess) with fallbacks ----------------
import urllib.request, subprocess, tempfile, os, shutil
B='https://raw.githubusercontent.com/lichess-org/lila/master/public/sound/robot/'
def get(n):
    for e in ('ogg','mp3'):
        try:
            b=urllib.request.urlopen(B+f'{n}.{e}',timeout=30).read()
            if len(b)>200: return b,e
        except Exception: pass
    return None,None
tmp=tempfile.mkdtemp(); cache={}
def conv(n):
    if n in cache: return cache[n]
    b,e=get(n)
    if not b: cache[n]=None; return None
    p=f'{tmp}/{n}.{e}'; open(p,'wb').write(b)
    r=subprocess.run(['ffmpeg','-y','-loglevel','error','-err_detect','ignore_err','-i',p,'-ar','44100','-ac','1','-sample_fmt','s16',f'{tmp}/{n}.wav'],capture_output=True)
    cache[n]=open(f'{tmp}/{n}.wav','rb').read() if r.returncode==0 else None; return cache[n]
MAP={'move':['Move','Capture','GenericNotify','Select'],'capture':['Capture','Move'],'check':['Check','Capture','Move'],'castle':['Castle','Move','Capture'],
     'promote':['GenericNotify','Select','Check'],'game-start':['GenericNotify','Select','Move'],'game-end':['Checkmate','Victory','GenericNotify','Check'],'illegal':['Error','GenericNotify']}
files={}
for dst,c in MAP.items():
    for n in c:
        w=conv(n)
        if w: files[dst+'.wav']=w; break
if len(files)==len(MAP):
    files['pack.json']=json.dumps({'name':'Robot','source':'lichess-org/lila public/sound/robot'}).encode(); zw(f'{OUT}/Sounds/robot.zip',files); print('robot ok')
else: print('robot incomplete',sorted(files))
shutil.rmtree(tmp)
print('done')
