import assert from 'node:assert/strict';
import {readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const seed=12351,samples=110;
export const fixture={class:0x310,level:20,seed:751,world:'kitchen',position:{x:12.6,y:4.5},equipment:[0xaf6,-1,-1,-1],backpack:Array(8).fill(-1),stats:[670,385,50,25,50,50,40,75]};
// Level 20 Warrior: T8 sword, Mithril Armor, Ring of Paramount Attack, six Health Potions.
const gear={class:0x31d,level:20,seed,equipment:[0xa82,-1,0xa12,0xabf],backpack:[...Array(6).fill(0xa22),-1,-1],stats:[600,252,50,25,50,50,40,50]};
export async function run(game){
  const root=process.env.QA_RESULTS_DIR,config=JSON.parse(await readFile(join(root,'native','native.json'),'utf8'));
  const token=(await readFile(join(config.state,'control.token'),'utf8')).trim();
  let serial=0;
  const api=async command=>{
    const response=await fetch(config.origin+'/dev/testing',{method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:JSON.stringify({id:'pit-'+(++serial),command}),signal:AbortSignal.timeout(10000)});
    const result=await response.json();assert(response.ok&&result.status!=='failed',JSON.stringify(result));return result;
  };
  // The pit starts without a human in it: a bot regroups with players, and the observer joins later for the shot.
  const world=(await api({op:'world',template:'snake-pit',seed})).result.world,[x,y]=(await api({op:'world_info',world})).spawn_points[0],start={x,y};
  const created=await api({op:'spawn',spec:{...gear,world,guid:'pit-bot',position:start,controller:'game_bot',profile:'Divalence'}});
  const response=await fetch(config.origin+'/dev/map?player='+(await api({op:'inspect',actor:created.result.actor})).diagnostic.player,{headers:{Authorization:'Bearer '+token}});
  assert(response.ok);const map=await response.json();
  const tile=p=>Math.floor(p.x)+','+Math.floor(p.y),blocked=new Set(map.blocked.map(p=>p.join(',')));
  // Tiles of route to Stheno over open ground and Destructible Brown Walls (0x172).
  const open=new Set(map.entities.filter(e=>e.kind===0x172).map(e=>tile(e.pos)));
  const stheno=map.entities.find(e=>e.kind===0x917),field=new Map([[tile(stheno.pos),0]]);
  for(const at of field.keys()){
    const [x,y]=at.split(',').map(Number);
    for(const next of [[x-1,y],[x+1,y],[x,y-1],[x,y+1]].map(p=>p.join(',')))if(!field.has(next)&&(!blocked.has(next)||open.has(next)))field.set(next,field.get(at)+1);
  }
  const route=p=>field.get(tile(p))??Infinity,begin=route(start);
  assert(Number.isFinite(begin),'Stheno is reachable through breakable walls');
  const actor=created.result.actor,log=[];
  let best=begin,shot=false;
  // A second client joins at the bot for the shot; the bot keeps working.
  const shoot=async position=>{
    const watcher=await game.join({...fixture,world,position});
    await api({op:'cheat',actor:watcher.actor,change:{kind:'protection',condition:'invincible',duration_ms:20000}});
    await watcher.act({keys:[],duration_ms:4000});
    await watcher.act({keys:[],duration_ms:1000},{name:'bot-route-break',when:v=>v.lifecycle.alive});
  };
  for(let i=0;i<samples;i++){
    await game.act({keys:[],duration_ms:2000});
    const view=await api({op:'observe',actor}),feeds=await (await fetch(config.origin+'/api/bots')).json();
    const goal=feeds.bots.find(b=>b.name==='Divalence')?.frame?.goal??'';
    best=Math.min(best,route(view.position));
    log.push({s:(i+1)*2,x:view.position.x,y:view.position.y,route:route(view.position),goal,alive:view.lifecycle.alive});
    if(!view.lifecycle.alive)break;
    if(!shot&&i>=15&&goal.startsWith('Break')){shot=true;await shoot(view.position);}
  }
  const last=await api({op:'observe',actor});
  if(!shot&&last.lifecycle.alive)await shoot(last.position);
  await writeFile(join(root,'snake-pit-bot-route.json'),JSON.stringify({seed,begin,best,stheno:stheno.pos,log},null,1));
  game.check('bot is alive and ordinary',last.lifecycle.alive&&last.character.conditions===0);
  game.check('bot cut the route to Stheno by at least 40%',best<=begin*.6);
  game.check('native observer remains alive',(await game.observe()).lifecycle.alive);
}
