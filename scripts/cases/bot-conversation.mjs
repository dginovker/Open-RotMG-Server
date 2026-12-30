// A player stops one bot, then says "ok follow me" without repeating its name.
// EXPECT=before|after python3 scripts/qa.py native scripts/cases/bot-conversation.mjs --bot-llm
import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {randomUUID} from 'node:crypto';
import {readFile,writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const after={before:false,after:true}[process.env.EXPECT];
assert(after!==undefined,'Set EXPECT=before (names required) or EXPECT=after (follow-ups understood)');
assert(process.argv.includes('--bot-llm'),'Run this case with --bot-llm; its provider is a local stub');

const bot='Cody',wait=bot+' wait here a sec',follow='ok follow me',release='nvm go do ur thing';
// Banter needs the provider; before this feature so did the three commands.
const joke=bot+' u think a straw has 1 hole or 2',retort='so pants have 4';
const answers=new Map([[wait,['wait','k']],[follow,['follow','k coming']],[release,['leave','k cya']],[joke,['talk','2']],[retort,['talk','whered u get those pants']]]),asked=[];
const model='nvidia/nemotron-3.5-lightning-free';
const provider=createServer(async(request,response)=>{
  let body='';for await(const chunk of request)body+=chunk;
  const content=JSON.parse(body).messages.slice(1).filter(m=>m.role!=='tool')
    .map(m=>m.tool_calls?bot+': '+JSON.parse(m.tool_calls[0].function.arguments).reply:m.content).join('\n');
  // Follow-up prompts may carry earlier lines, so the newest known line is the question.
  const [line]=[...answers.keys()].filter(l=>content.includes(l)).sort((a,b)=>content.lastIndexOf(b)-content.lastIndexOf(a));
  asked.push({at:Date.now(),line:line??null,content});
  if(!line){response.writeHead(500).end();return;}
  const [intent,reply]=answers.get(line);
  response.setHeader('content-type','application/json');
  response.end(JSON.stringify({id:'stub-'+asked.length,model,choices:[{finish_reason:'tool_calls',message:{
    provider_metadata:{gateway:{cost:'0',generationId:'stub',routing:{canonicalSlug:model,finalProvider:'nvidia'}}},
    tool_calls:[{type:'function',function:{name:'reply_to_player',arguments:JSON.stringify({intent,reply})}}]}}]}));
});
await new Promise(ready=>provider.listen(0,'127.0.0.1',ready));provider.unref();
process.env.OPENROTMG_TEST_DIALOGUE_ENDPOINT=`http://127.0.0.1:${provider.address().port}`;
process.env.AI_GATEWAY_API_KEY='stub';

// Capped speed and tiered gear leave the bot no outing of its own to propose; it only wants the Realm portals up north.
const gear={class:0x30e,level:20,equipment:[0xa9f,0xa2e,0xadc,-1],backpack:Array(8).fill(-1),stats:[670,385,50,25,50,50,40,60]};
export const fixture={...gear,seed:1901,world:-2,position:{x:78.5,y:61.5}};
export async function run(game){
  const root=join(process.env.QA_RESULTS_DIR,'native'),config=JSON.parse(await readFile(join(root,'native.json'),'utf8'));
  const token=(await readFile(join(config.state,'control.token'),'utf8')).trim();
  const bystander=await game.join({...gear,seed:1902,world:-2,position:{x:80.5,y:61.5}});
  const playerName=(await game.inspect()).diagnostic.character.name,stray=playerName+' follow me';
  // A stub that would obey the bystander proves the server never asked, not that a model declined.
  answers.set(stray,['follow','omw']);
  const spawned=await fetch(config.origin+'/dev/testing',{method:'POST',headers:{Authorization:'Bearer '+token,'Content-Type':'application/json'},body:JSON.stringify({id:randomUUID(),command:{op:'spawn',spec:{...gear,seed:1903,world:-2,guid:'conversation-bot',position:{x:76.5,y:61.5},controller:'game_bot',profile:bot}}})});
  assert(spawned.ok,await spawned.clone().text());

  const trace={expect:process.env.EXPECT,bot,player:playerName,typed:[],said:[],positions:[],asked,server:[]};
  let step='meet',sampling=true,sampleError;
  const save=()=>writeFile(join(root,'bot-conversation.json'),JSON.stringify(trace,null,1));
  const stream=new AbortController();
  const sampler=(async()=>{
    let pending='',tick;
    for await(const bytes of (await fetch(`${config.origin}/api/bots/${bot}/stream`,{signal:stream.signal})).body){
      pending+=Buffer.from(bytes).toString();
      const events=pending.split('\n\n');pending=events.pop();
      for(const event of events){
        const data=event.split('\n').find(l=>l.startsWith('data:'));if(!data)continue;
        const {thoughts,frame}=JSON.parse(data.slice(5));
        for(const t of thoughts)if(t.text.startsWith('said: '))trace.said.push({step,at:t.at,text:t.text.slice(6)});
        if(!frame||frame.tick===tick)continue;
        tick=frame.tick;
        const [player,other]=(await Promise.all([game.observe(),bystander.observe()])).map(v=>v.position);
        trace.positions.push({step,at:Date.now(),tick,world:frame.world,goal:frame.goal,bot:{x:frame.x,y:frame.y},player,bystander:other});
      }
    }
  })().catch(error=>{if(sampling)sampleError=error;});
  let logged=(await readFile(join(root,'server.log'),'utf8')).length;
  async function act(name,client,inputs){
    step=name;
    const start=(await client.observe()).game_ms,length=inputs.reduce((sum,i)=>sum+i.duration_ms,0);
    for(const i of inputs)if(i.chat)trace.typed.push({step,at:Date.now(),by:client===game?playerName:'bystander',text:i.chat});
    await client.act(inputs.map(input=>({actor:client.actor,input})),{name,when:v=>v.game_ms>=start+length*.85});
    assert.ifError(sampleError);
    const log=(await readFile(join(root,'server.log'),'utf8')).slice(logged);logged+=log.lastIndexOf('\n')+1;
    for(const line of log.slice(0,log.lastIndexOf('\n')+1).split('\n').filter(l=>l.startsWith('{'))){
      const {timestamp,fields:{message,...fields}}=JSON.parse(line);
      if(/^bot dialogue|^public chat delivered/.test(message))trace.server.push({step,timestamp,message,...fields});
    }
    await save();
    const rows=trace.positions.filter(p=>p.step===name);assert(rows.length>1,'Too few position samples in '+name);
    return rows;
  }
  const idle=duration_ms=>({keys:[],duration_ms}),say=chat=>({keys:[],duration_ms:700,chat});
  const apart=(a,b)=>Math.hypot(a.x-b.x,a.y-b.y),moved=rows=>Math.max(...rows.map(r=>apart(r.bot,rows[0].bot)));
  const requests=line=>asked.filter(a=>a.line===line).length;
  try{
    let meeting=(await act('0-meet',game,[idle(1500)])).at(-1);
    // The middle lane is clear all the way south.
    for(let i=0;i<10&&apart(meeting.player,{x:78.5,y:meeting.bot.y+1})>1;i++){
      const dx=78.5-meeting.player.x,dy=meeting.bot.y+1-meeting.player.y,x=dx-dy,y=dx+dy;
      const keys=[...Math.abs(x)>.5?[x>0?'d':'a']:[],...Math.abs(y)>.5?[y>0?'s':'w']:[]];
      meeting=(await act('0-approach-'+i,game,[{keys,duration_ms:Math.round(Math.hypot(dx,dy)*95)},idle(400)])).at(-1);
    }
    game.check('the player walks up to the bot',apart(meeting.bot,meeting.player)<8);
    await act('0-joke',game,[say(joke),idle(9000)]);await act('0-joke-on',game,[idle(4000)]);
    await act('0-retort',game,[say(retort),idle(9000)]);await act('0-retort-on',game,[idle(4000)]);
    if(after)game.check('the second line reaches the provider with the whole exchange',asked.some(a=>a.line===retort&&a.content.includes(`: ${joke}\n${bot}: 2\n`)&&a.content.includes(`: ${retort}`))&&trace.said.some(s=>s.text.toLowerCase()==='whered u get those pants'));
    else game.check('BEFORE: the retort gets no answer',requests(retort)===0);
    await act('1-wait',game,[say(wait),idle(9000)]);await act('1-wait-on',game,[idle(4000)]);
    const held=await act('1-holds',game,[idle(6000)]);
    game.check('the bot answers the request to wait',requests(wait)===(after?0:1)&&trace.said.some(s=>s.step.startsWith('1-')));
    game.check('the bot stands still for six seconds after agreeing to wait',moved(held)<.5);

    // Pure south on the default 45 degree camera; past 12 tiles the bot drops a reply it is still typing.
    const followed=await act('2-follow',game,[say(follow),{keys:['a','s'],duration_ms:800},idle(6700)]),end=followed.at(-1);
    trace.follow={requested:requests(follow),playerWalked:apart(end.player,followed[0].player),botWalked:moved(followed),finalGap:apart(end.bot,end.player)};await save();
    game.check('the player walks about ten tiles away',trace.follow.playerWalked>7&&trace.follow.playerWalked<11);
    if(after)game.check('without its name repeated, the bot comes along',trace.follow.requested===0&&trace.follow.botWalked>4&&trace.follow.finalGap<5);
    else game.check('BEFORE: the unnamed follow-up is ignored and the bot stays put, still in earshot',trace.follow.requested===0&&trace.follow.botWalked<.5&&trace.follow.finalGap>7&&trace.follow.finalGap<12);

    // Said while the bot still has its agreement: afterwards it leaves for the Realm by itself.
    const crowd=await act('3-bystander',bystander,[say(stray),{keys:['a','s'],duration_ms:700},idle(4500)]);
    game.check('a bystander talking to somebody else never moves the bot',requests(stray)===0&&moved(crowd)<1&&!trace.server.some(e=>e.step==='3-bystander'&&e.message.startsWith('bot dialogue')));

    const freed=await act('4-release',game,[say(release),idle(4300)]),left=trace.server.some(e=>e.step==='4-release'&&e.intent==='Leave');
    if(after)game.check('nvm releases the bot',requests(release)===0&&left&&!/^(Follow|Gather)/.test(freed.at(-1).goal));
    else game.check('BEFORE: the bot never hears nvm and keeps holding',requests(release)===0&&!left&&moved(freed)<.5);
    game.check('the provider was asked nothing unexpected',asked.every(a=>a.line));
  }finally{
    sampling=false;stream.abort();await sampler;await save();provider.close();
  }
}
