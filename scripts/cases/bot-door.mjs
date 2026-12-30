// A bot calls a Snake Pit at its portal; what a player answers decides when it goes in.
// python3 scripts/qa.py native scripts/cases/bot-door.mjs
import assert from 'node:assert/strict';
import {randomUUID} from 'node:crypto';
import {readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const KEY=0x70b,PORTAL=0x718,door={x:375.5,y:1595.5},far={x:349.5,y:1595.5};
const gear={class:0x30e,level:20,equipment:[0xa9f,0xa2e,0xadc,-1],backpack:Array(8).fill(-1),stats:[670,385,50,25,50,50,40,60]};
// Speed below its cap is why the bot wants a Snake Pit.
const wanting={...gear,backpack:[0xa22,0xa22,0xa22,0xa22,-1,-1,-1,-1],stats:[670,385,50,25,30,50,40,60]};
const names=JSON.parse(await readFile('data/bot-personas.json','utf8')).filter(p=>p.role==='grinder'&&p.stars>20).map(p=>p.name);
const apart=(a,b)=>Math.hypot(a.x-b.x,a.y-b.y);
export const realmSeed=6,nativeReceiptLimit=448;
let world;
export async function prepare(api){
  for(const id of [-3,1])if((await api({op:'world_info',world:id})).realm_layout==='classic-world-03-reconstruction')world=id;
  assert(world,'Realm seed 6 no longer opens world 03, whose beach this case stands on');
  return {...gear,seed:1911,world,position:far};
}
export async function run(game){
  const root=join(process.env.QA_RESULTS_DIR,'native'),config=JSON.parse(await readFile(join(root,'native.json'),'utf8'));
  const token=(await readFile(join(config.state,'control.token'),'utf8')).trim();
  const post=async command=>(await fetch(config.origin+'/dev/testing',{method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:JSON.stringify({id:randomUUID(),command})})).json();
  const api=async command=>{const r=await post(command);assert(r.status!=='failed'&&!r.error,JSON.stringify(r));return r;};
  const opener=await game.join({...gear,seed:1912,world,position:door});
  const trace={player:(await game.inspect()).diagnostic.character.name,scenes:[]};
  const save=()=>writeFile(join(root,'bot-door.json'),JSON.stringify(trace,null,1));
  let logged=(await readFile(join(root,'server.log'),'utf8')).length,s;

  // Between two worlds a character is briefly in neither.
  async function seen(actor){
    const view=await post({op:'observe',actor});
    if(view.session)return view;
    assert(/selected character is not connected/.test(view.error),JSON.stringify(view));
  }
  async function sample(){
    const [bot,player]=await Promise.all([seen(s.actor),seen(game.actor)]);
    if(!bot||!player)return;
    const row={ms:bot.directory_ms,world:bot.world,instance:bot.session.world,bot:bot.position,player:player.position,playerInstance:player.session.world};
    if(bot.session.world===world)row.toPortal=apart(bot.position,s.portal);
    if(row.ms!==s.samples.at(-1)?.ms)s.samples.push(row);
    const log=(await readFile(join(root,'server.log'),'utf8')).slice(logged),end=log.lastIndexOf('\n')+1;logged+=end;
    for(const line of log.slice(0,end).split('\n').filter(l=>l.startsWith('{'))){
      const {message,...fields}=JSON.parse(line).fields;
      if(fields.player!==s.id)continue;
      if(message==='autonomous public call delivered')s.said.push({ms:row.ms,text:fields.text});
      if(/^dungeon door|^autonomous dungeon call|^bot dialogue|^bot addressed/.test(message))s.server.push({ms:row.ms,message,...fields});
    }
  }
  async function act(client,inputs,capture){
    let done=false;
    for(const i of inputs)if(i.chat)s.typed.push({ms:s.samples.at(-1).ms,text:i.chat});
    const action=client.act(inputs.map(input=>({actor:client.actor,input})),capture).finally(()=>done=true);
    const sampling=(async()=>{while(!done){await sample();await new Promise(ok=>setTimeout(ok,200));}})();
    await Promise.all([action,sampling]);await sample();await save();
  }
  const idle=duration_ms=>[{keys:[],duration_ms}],say=chat=>[{keys:[],duration_ms:700,chat},...idle(300)];
  const now=()=>s.samples.at(-1),inside=()=>s.samples.find(r=>r.instance!==world);
  const until=async(done,limit)=>{const from=now().ms;while(!done()&&now().ms-from<limit)await act(opener,idle(500));};
  const called=()=>s.said.find(l=>/snake/i.test(l.text));

  // Half of the bots go straight in without a word, so fresh ones come by until one calls.
  async function scene(name){
    for(let attempt=1;attempt<=8;attempt++){
      const portals=async()=>(await opener.inspect()).diagnostic.entities.filter(e=>e.kind===PORTAL&&e.published);
      for(let i=0;(await portals()).length;i++){assert(i<8,'An old portal never closed');await opener.act({keys:[],duration_ms:10000});}
      await api({op:'cheat',actor:opener.actor,change:{kind:'item',slot:4,item:KEY}});
      // The client only learns of its new key once time runs again.
      await opener.act({keys:[],duration_ms:300});
      await opener.act({keys:['1'],duration_ms:500});
      const [portal]=await portals();assert(portal,'The key opened no portal');
      const bot=names.shift();
      const {result}=await api({op:'spawn',spec:{...wanting,seed:1913,world,guid:'door-'+bot,position:{x:door.x+4,y:door.y},controller:'game_bot',profile:bot}});
      const view=await api({op:'observe',actor:result.actor});
      s={scene:name,attempt,bot,actor:result.actor,id:view.session.player,portal:portal.pos,typed:[],said:[],server:[],samples:[]};
      trace.scenes.push(s);await sample();
      await until(()=>called()||inside(),15000);
      if(called()){s.called=called().ms;await save();return;}
    }
    assert.fail('No bot called its Snake Pit');
  }
  const waited=()=>inside().ms-s.called,after=text=>inside().ms-s.typed.find(t=>t.text===text).ms;
  const answered=()=>s.said.find(l=>s.typed.length&&l.ms>s.typed[0].ms);

  await scene('nobody answers');
  await until(inside,12000);
  game.check('a: with no answer the caller goes in within ten seconds',inside()&&waited()>=3500&&waited()<=10000);

  await scene('comes, then changes its mind');
  await act(game,say('wait im coming'));
  await until(()=>now().ms-s.called>=11000,12000);
  game.check('c: the caller answers and is still at the portal after its usual wait',answered()&&!inside()&&now().toPortal<4);
  await act(game,say('nvm'));
  await until(inside,16000);
  game.check('c: nvm sends the caller straight in',inside()&&after('nvm')<=4000);

  await scene('comes');
  game.check('b: the player is over 20 tiles away when it answers',apart(now().player,s.portal)>20);
  await act(game,say('wait im coming'));
  await act(opener,idle(4000),{name:'door-held',when:()=>Boolean(answered())});
  // The door is held for 20 seconds and closes after 30, so the walk must start well before that.
  await until(()=>now().ms-s.called>=11000,12000);
  game.check('b: eleven seconds after its call the caller is still at the portal',!inside()&&s.samples.filter(r=>r.ms>=s.called).every(r=>r.toPortal<4));
  for(let i=0;i<20&&apart(now().player,s.portal)>.7;i++){
    const dx=s.portal.x-now().player.x,dy=s.portal.y-now().player.y;
    // Two keys at once walk along one map axis on the default 45 degree camera.
    const keys=Math.abs(dx)>Math.abs(dy)?(dx>0?['d','s']:['a','w']):(dy>0?['a','s']:['d','w']);
    await act(game,[{keys,duration_ms:Math.max(50,Math.min(1500,Math.round(Math.max(Math.abs(dx),Math.abs(dy))*120)))}]);
  }
  s.arrived=s.samples.find(r=>r.instance===world&&apart(r.player,r.bot)<=4)?.ms;
  await until(inside,5000);
  game.check('b: the caller goes in once the player is there',s.arrived&&inside()&&inside().ms>=s.arrived&&inside().ms-s.arrived<=5000);
  game.check('b: it says so before it goes',s.said.some(l=>l.ms>=s.arrived&&/go/i.test(l.text)));
  for(let i=0;i<6&&now().playerInstance===world;i++)await act(game,[{keys:[],mouse:{x:700,y:575},duration_ms:700}]);
  await act(game,idle(3000));
  await act(game,idle(1000),{name:'door-followed',when:()=>true});
  game.check('b: the player follows it into the same Snake Pit',now().playerInstance===inside().instance);
}
