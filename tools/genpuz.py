import chess, chess.engine, random, json, time, sys, os
budget=float(sys.argv[1]) if len(sys.argv)>1 else 240
seed=int(sys.argv[2]) if len(sys.argv)>2 else int(time.time())
random.seed(seed)
OUT='/home/claude/puzzles.jsonl'
seen=set()
if os.path.exists(OUT):
    for l in open(OUT):
        try: seen.add(json.loads(l)['fen'].split(' ')[0]+json.loads(l)['fen'].split(' ')[1])
        except: pass
eng=chess.engine.SimpleEngine.popen_uci('/usr/games/stockfish')
eng.configure({'Threads':1,'Hash':64})
t0=time.time(); found=0; pos_n=0
def sc(s,color):
    p=s.pov(color)
    if p.is_mate(): return (30000-abs(p.mate())*100) if p.mate()>0 else (-30000+abs(p.mate())*100), p.mate()
    return p.score(), None
while time.time()-t0<budget:
    b=chess.Board()
    plies=random.randint(8,60)
    for ply in range(plies):
        if b.is_game_over(): break
        try: info=eng.analyse(b,chess.engine.Limit(depth=9),multipv=2)
        except Exception: break
        if not info: break
        pos_n+=1
        turn=b.turn
        s0,m0=sc(info[0]['score'],turn)
        s1=None
        if len(info)>1: s1,_=sc(info[1]['score'],turn)
        key=b.board_fen()+('w' if turn else 'b')
        if ply>=6 and key not in seen and not b.is_check() or (ply>=6 and key not in seen):
            gap=(s0-s1) if s1 is not None else 9999
            mate_ok = m0 is not None and 0<m0<=4 and (s1 is None or s1<20000)
            tac_ok = m0 is None and s0>=220 and gap>=200 and s0<1500
            if mate_ok or tac_ok:
                # deeper verification of the line
                try: d=eng.analyse(b,chess.engine.Limit(depth=13),multipv=2)
                except Exception: d=info
                a0,am=sc(d[0]['score'],turn); a1=sc(d[1]['score'],turn)[0] if len(d)>1 else None
                still=(am is not None and 0<am<=4 and (a1 is None or a1<20000)) or (am is None and a0>=200 and (a1 is None or a0-a1>=180) and a0<1500)
                pv=d[0].get('pv',[])
                if still and pv:
                    L=len(pv) if am is not None else min(len(pv),3)
                    if L%2==0: L-=1
                    L=max(1,min(L,7))
                    mv=[m.uci() for m in pv[:L]]
                    # make sure the line is legal and ends with the user's move
                    theme=f'mate{am}' if am is not None else 'tactic'
                    rating=(700+250*am) if am is not None else 1000+int(min(a0,800)/2)+ (len(mv)//2)*150
                    rec={'fen':b.fen(),'moves':mv,'theme':theme,'rating':rating}
                    open(OUT,'a').write(json.dumps(rec)+'\n'); seen.add(key); found+=1
        # choose the next move: mostly good, sometimes weaker / random to create tactics
        r=random.random()
        if r<0.10: mv=random.choice(list(b.legal_moves))
        elif r<0.35 and len(info)>1: mv=info[1]['pv'][0]
        else: mv=info[0]['pv'][0]
        b.push(mv)
eng.quit()
print('positions',pos_n,'new puzzles',found,'total',sum(1 for _ in open(OUT)))
