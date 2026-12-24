import urllib.request, zipfile, io, json, concurrent.futures as cf
from PIL import Image
B='https://raw.githubusercontent.com/lichess-org/lila/master/public/images/board/'
OUT='/home/claude/packs/Boards'
def zw(name, files):
    with zipfile.ZipFile(f'{OUT}/{name}.zip','w',zipfile.ZIP_DEFLATED) as z:
        for n,b in files.items(): z.writestr(n,b)
# flat colour boards (light, dark)
flat={'default':('Default (Sage)','#e8e2d6','#7d9b7a'),
 'chesscom-green':('Chess.com Green','#ebecd0','#739552'),
 'lichess-brown':('Lichess Brown','#f0d9b5','#b58863'),
 'lichess-blue':('Lichess Blue','#dee3e6','#8ca2ad'),
 'lichess-green':('Lichess Green','#ffffdd','#86a666'),
 'lichess-purple':('Lichess Purple','#9f90b0','#7d4a8d'),
 'tournament':('Tournament','#eeeed2','#6a9b41'),
 'walnut':('Walnut','#e8c9a0','#9c6b43'),
 'ice':('Ice','#e8f0f4','#7fa6c9'),
 'coral':('Coral','#fbe9dc','#e08a6d'),
 'midnight':('Midnight','#7a8499','#3d4455'),
 'sandstone':('Sandstone','#efe0c0','#c2a36b'),
 'rose':('Rose','#f6e3e6','#c9808f'),
 'slate':('Slate','#c9cdd3','#5d6773'),
 'emerald':('Emerald','#e3efe3','#2f7d5b'),
 'ocean':('Ocean','#d6ecf5','#2b6f94'),
 'highcontrast':('High contrast','#ffffff','#4a4a4a')}
for k,(n,l,d) in flat.items():
    zw(k,{'board.json':json.dumps({'name':n,'light':l,'dark':d})})
# photographic boards from Lichess (whole 8x8 board image)
img={'wood.jpg':'Wood','wood2.jpg':'Wood 2','wood3.jpg':'Wood 3','wood4.jpg':'Wood 4','maple.jpg':'Maple','maple2.jpg':'Maple 2',
 'blue-marble.jpg':'Blue marble','blue2.jpg':'Blue 2','blue3.jpg':'Blue 3','canvas2.jpg':'Canvas','leather.jpg':'Leather','metal.jpg':'Metal',
 'marble.jpg':'Marble','olive.jpg':'Olive','grey.jpg':'Grey','horsey.jpg':'Horsey','green-plastic.png':'Green plastic','pink-pyramid.png':'Pink pyramid',
 'brown.png':'Brown (image)','green.png':'Green (image)','blue.png':'Blue (image)','purple.png':'Purple (image)'}
def mk(f):
    try:
        b=urllib.request.urlopen(B+f,timeout=60).read()
        im=Image.open(io.BytesIO(b)).convert('RGB')
        s=min(im.size); im=im.crop((0,0,s,s))          # square
        im=im.resize((min(s,960),min(s,960)),Image.LANCZOS)
        # average light/dark square colours (used for coordinate labels)
        w=im.size[0]//8
        def avg(x,y): return im.crop((x*w+w//4,y*w+w//4,x*w+3*w//4,y*w+3*w//4)).resize((1,1)).getpixel((0,0))
        l,d=avg(0,0),avg(1,0)   # a8 is light, b8 is dark
        hx=lambda c:'#%02x%02x%02x'%c
        buf=io.BytesIO(); im.save(buf,'JPEG',quality=86)
        k=f.rsplit('.',1)[0]
        zw('li-'+k,{'board.jpg':buf.getvalue(),'board.json':json.dumps({'name':img[f],'light':hx(l),'dark':hx(d),'image':'board.jpg'})})
        return f,True
    except Exception as e: return f,str(e)
with cf.ThreadPoolExecutor(6) as ex: print([r for r in ex.map(mk,img) if r[1]!=True] or 'boards ok')
