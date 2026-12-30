"""sim-check.py FROM TO A=B...: what bots did per bot-hour between two minutes, in pairs of runs.
A side is a directory with server.log or server.log.gz. One pair is one sample: ± is two standard errors over pairs. Prints no names, so its output may be public."""
import collections as C,gzip,json,os,re,sys,subprocess
from datetime import datetime as D
COUNT={'autonomous recovery escape selected':'escapes','permanent death committed':'deaths','autonomous inventory outcome':'items moved','player teleported':'teleports','autonomous durable transfer completed':'world changes','autonomous adventure joined':'trips joined','autonomous activity changed':'activity changes','bot chat composer closed':'chat lines','autonomous decision':'decisions'}
LATE=C.Counter()
def read(d,a,b):
    p=d+'/server.log'; f=open(p,errors='replace') if os.path.exists(p) else subprocess.Popen(['zstdcat',p+'.zst'],stdout=-1,text=True,errors='replace').stdout if os.path.exists(p+'.zst') else gzip.open(p+'.gz','rt',errors='replace')
    first=None;who={};S=C.defaultdict(C.Counter);lv={}
    for l in f:
        if l[:1]!='{' or not l.endswith('\n'): continue
        t=D.fromisoformat(l[14:41].replace('Z','+00:00')).timestamp(); first=first or t
        if t>first+60*b: break
        if '"world tick summary"' in l:
            LATE[d]+=sum(json.loads(json.loads(l)['fields']['summary'])['missed_by_cause'].values()); continue
        if '"soak sample"' not in l and '"player"' not in l and '"account"' not in l: continue
        r=json.loads(l)['fields'];m=r['message']
        if 'account' in r and 'player' in r: who[r['player']]=r['account']
        x=r.get('account',who.get(r.get('player')))
        if m=='soak sample': lv[x]=r['level']
        if x is None or t<first+60*a or x not in lv: continue
        s=S['20' if lv[x]==20 else '<20',x]
        if m=='soak sample':
            if r['map'] in('nexus','vault',''): s['in Nexus']+=1/60; continue
            s['hours']+=1/60; s['goal '+re.split(r'[({ ]',r['goal'])[0]]+=1/60; s['health']+=r['hp']/r['max_hp']/60; s['no potion']+=(r['potions']==0)/60; s['alone']+=(r['around']==0)/60; s['foes near']+=(r['foes']>2)/60; s['on a trip']+=bool(r['trip'])/60; s['godlands']+=bool(r['godlands'])/60; s['level']+=r['level']/60
        elif m in COUNT: s[COUNT[m]]+=1
    return S
a,b=float(sys.argv[1]),float(sys.argv[2]); pairs=[[read(d,a,b) for d in x.split('=')] for x in sys.argv[3:]]; n=len(pairs)
val=lambda S,g,k:sum(s[k] for (h,_),s in S.items() if h==g)/max(1e-9,sum(s['hours'] for (h,_),s in S.items() if h==g))
for g in('<20','20'):
    hours=[sum(s['hours'] for p in pairs for (h,_),s in p[i].items() if h==g) for i in(0,1)]
    dead=[sum(s['deaths'] for p in pairs for (h,_),s in p[i].items() if h==g) for i in(0,1)]
    print(f"\nlevel {g}: A {dead[0]} deaths in {hours[0]:.1f} bot-hours outside the Nexus, B {dead[1]} in {hours[1]:.1f}. Per bot-hour:")
    goals=sorted({k for p in pairs for S in p for s in S.values() for k in s if k.startswith('goal ')})
    for k in ['in Nexus','level','health','no potion','alone','foes near','on a trip','godlands',*(k for k in goals if sum(val(S,g,k) for p in pairs for S in p)>.04*n),*COUNT.values()]:
        v=[[val(S,g,k) for S in p] for p in pairs]; d=[y-x for x,y in v]; m=sum(d)/n; se=(sum((x-m)**2 for x in d)/max(1,n-1)/n)**.5
        print(f"  {k:17} A {sum(x for x,_ in v)/n:8.3f} B {sum(y for _,y in v)/n:8.3f}  difference {m:+8.3f}{f' ±{2*se:.3f}  t {m/max(1e-9,se):+5.1f}' if n>1 else ''}   {'  '.join(f'{x:.3g}/{y:.3g}' for x,y in v)}")
print('\nlate ticks', dict(LATE))
