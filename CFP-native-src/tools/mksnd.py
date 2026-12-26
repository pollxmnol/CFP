
import urllib.request, zipfile, os, json, subprocess, tempfile, shutil, concurrent.futures as cf
B='https://raw.githubusercontent.com/lichess-org/lila/master/'
OUT='/home/claude/packs'
def get(path):
    try:
        b=urllib.request.urlopen(B+path,timeout=40).read()
        return b if len(b)>200 else None
    except Exception: return None
sounds={'standard':'Standard (Lichess)','sfx':'SFX','nes':'NES (8-bit)','piano':'Piano','futuristic':'Futuristic','robot':'Robot','lisp':'Lisp','woodland':'Woodland'}
MAP={'move':['Move'],'capture':['Capture'],'check':['Check','Move'],'castle':['Move'],'promote':['GenericNotify','Select','Move'],
     'game-start':['GenericNotify','Select','Move'],'game-end':['Checkmate','Victory','GenericNotify','Draw'],'illegal':['Error','GenericNotify']}
def conv(k,name,tmp):
    for e in ('ogg','mp3'):
        b=get(f'public/sound/{k}/{name}.{e}')
        if not b: continue
        p=f'{tmp}/{name}.{e}'; open(p,'wb').write(b)
        r=subprocess.run(['ffmpeg','-y','-loglevel','error','-err_detect','ignore_err','-i',p,'-ar','44100','-ac','1','-sample_fmt','s16',f'{tmp}/{name}.wav'],capture_output=True)
        if r.returncode==0: return open(f'{tmp}/{name}.wav','rb').read()
    return None
def mk(k):
    tmp=tempfile.mkdtemp(); files={}; cache={}
    for dst,cands in MAP.items():
        for c in cands:
            if c not in cache: cache[c]=conv(k,c,tmp)
            if cache[c]: files[dst+'.wav']=cache[c]; break
        else:
            print(k,'missing',dst); 
    ok=len(files)==len(MAP)
    if ok:
        files['pack.json']=json.dumps({'name':sounds[k],'source':'lichess-org/lila public/sound/'+k}).encode()
        with zipfile.ZipFile(f'{OUT}/Sounds/{k}.zip','w',zipfile.ZIP_DEFLATED) as z:
            for n,b in files.items(): z.writestr(n,b)
    shutil.rmtree(tmp); return k,ok
with cf.ThreadPoolExecutor(4) as ex: print(list(ex.map(mk,sounds)))
