import urllib.request, zipfile, io, os, json, subprocess, concurrent.futures as cf, tempfile, shutil
B='https://raw.githubusercontent.com/lichess-org/lila/master/'
OUT='/home/claude/packs'
def get(path, tries=3):
    for _ in range(tries):
        try: return urllib.request.urlopen(B+path,timeout=40).read()
        except Exception as e: err=e
    return None
def zw(path, files):
    with zipfile.ZipFile(path,'w',zipfile.ZIP_DEFLATED) as z:
        for n,b in files.items(): z.writestr(n,b)

# ---------- default packs from the current app ----------
SRC='/home/claude/CFP-src'
zw(f'{OUT}/Pieces/default.zip',{**{f:open(f'{SRC}/Pieces/{f}','rb').read() for f in os.listdir(f'{SRC}/Pieces') if f.endswith('.svg')},
   'pack.json':json.dumps({'name':'Default'})})
zw(f'{OUT}/Sounds/default.zip',{**{f:open(f'{SRC}/Sounds/{f}','rb').read() for f in os.listdir(f'{SRC}/Sounds') if f.endswith('.wav')},
   'pack.json':json.dumps({'name':'Default'})})

# ---------- piece sets from Lichess ----------
pieces={'alpha':'Alpha','anarcandy':'Anarcandy','caliente':'Caliente','california':'California','cardinal':'Cardinal','cburnett':'Cburnett (Lichess)',
 'celtic':'Celtic','chess7':'Chess7','chessnut':'Chessnut','companion':'Companion','cooke':'Cooke','disguised':'Disguised','dubrovny':'Dubrovny',
 'fantasy':'Fantasy','fresca':'Fresca','gioco':'Gioco','governor':'Governor','horsey':'Horsey','icpieces':'IC Pieces','kiwen-suwi':'Kiwen-Suwi',
 'kosal':'Kosal','leipzig':'Leipzig','letter':'Letter','maestro':'Maestro','merida':'Merida','mpchess':'MP Chess','pirouetti':'Pirouetti',
 'pixel':'Pixel','reillycraig':'Reilly Craig','rhosgfx':'Rhosgfx','riohacha':'Riohacha','shapes':'Shapes','spatial':'Spatial','staunty':'Staunty',
 'tatiana':'Tatiana','xkcd':'XKCD'}
def mk_piece(k):
    files={}
    for c in 'wb':
        for r in 'KQRBNP':
            b=get(f'public/piece/{k}/{c}{r}.svg')
            if b is None: return k,False
            files[f'{c}{r.lower()}.svg']=b
    files['pack.json']=json.dumps({'name':pieces[k],'source':'lichess-org/lila public/piece/'+k}).encode()
    zw(f'{OUT}/Pieces/{k}.zip',files); return k,True
with cf.ThreadPoolExecutor(12) as ex: print('pieces',[x for x in ex.map(mk_piece,pieces)if not x[1]] or 'all ok')

# ---------- sound sets from Lichess ----------
sounds={'standard':'Standard (Lichess)','sfx':'SFX','nes':'NES (8-bit)','piano':'Piano','futuristic':'Futuristic','robot':'Robot','lisp':'Lisp','woodland':'Woodland'}
MAP={'move':'Move','capture':'Capture','check':'Check','castle':'Move','promote':'GenericNotify','game-start':'GenericNotify','game-end':'Checkmate','illegal':'Error'}
def mk_sound(k):
    tmp=tempfile.mkdtemp(); files={}; cache={}
    for dst,src in MAP.items():
        if src not in cache:
            b=None; ext=None
            for e in ('mp3','ogg'):
                b=get(f'public/sound/{k}/{src}.{e}'); ext=e
                if b: break
            if not b: return k,False
            p=f'{tmp}/{src}.{ext}'; open(p,'wb').write(b)
            subprocess.run(['ffmpeg','-y','-loglevel','error','-i',p,'-ar','44100','-ac','1','-sample_fmt','s16',f'{tmp}/{src}.wav'],check=True)
            cache[src]=open(f'{tmp}/{src}.wav','rb').read()
        files[dst+'.wav']=cache[src]
    files['pack.json']=json.dumps({'name':sounds[k],'source':'lichess-org/lila public/sound/'+k}).encode()
    zw(f'{OUT}/Sounds/{k}.zip',files); shutil.rmtree(tmp); return k,True
with cf.ThreadPoolExecutor(4) as ex: print('sounds',[x for x in ex.map(mk_sound,sounds)if not x[1]] or 'all ok')
