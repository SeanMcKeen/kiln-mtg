/* Route parsing and history state checks. No engine/provider or layout claims. */
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const {JSDOM}=require('jsdom'),esbuild=require('esbuild');
const output=path.resolve(process.argv[2]||'/private/tmp/kiln-navigation-check');
fs.mkdirSync(output,{mode:0o700});
async function main(){
 const bundle=path.join(output,'navigation.cjs');
 await esbuild.build({entryPoints:['ui/src/workbench/navigation.ts'],outfile:bundle,bundle:true,platform:'node',format:'cjs'});
 const n=require(bundle),id='d86d389f-5e1a-4c62-986a-c57dd413c4dc',other='b86d389f-5e1a-4c62-986a-c57dd413c4dc';
 const checks=[];function check(name,fn){fn();checks.push(name);}
 check('all destinations round trip',()=>{for(const page of ['runs','new','decks','play','tools','agents','settings'])assert.deepEqual(n.parseViewRoute(n.viewHash(n.pageRoute(page))),n.pageRoute(page));});
 check('game keys and boundaries retain max u64 exactly',()=>{const route=n.gameRoute({run_id:id,config_id:other,game_index:'18446744073709551615'},'9007199254740993');route.workspace=id;route.query.search='cast & choose';assert.deepEqual(n.parseViewRoute(n.viewHash(route)),route);});
 check('reject unsupported, duplicate and secret parameters',()=>{for(const suffix of ['?token=secret','?state=running&state=failed','?state=made_up','?w=bad','?state=running?token=secret'])assert.throws(()=>n.parseViewRoute('#/runs'+suffix));});
 check('reject malformed paths and unsafe integers',()=>{for(const hash of ['#workbench-main','#/runs//'+id,'#/runs/'+id+'/games/'+other+'/01','#/sessions/invalid','#/runs/'+id+'/games/'+other+'/18446744073709551616','#/runs/'])assert.throws(()=>n.parseViewRoute(hash));});
 check('reject invalid game filters',()=>{const base=n.viewHash(n.gameRoute({run_id:id,config_id:other,game_index:'0'})).split('?')[0];for(const query of ['choice=-1','choice=01','speed=0','turn=4294967296','category=private','search='+('x'.repeat(257)),'step='+('龍'.repeat(86))])assert.throws(()=>n.parseViewRoute(base+'?'+query));});
 check('malformed stored pagers reset safely',()=>{for(const [cursors,position] of [[[null],NaN],[[null],-1],[[null],1],[[3],0],[[],0]])assert.deepEqual(n.restorePager(cursors,position),{history:[null],position:0});assert.deepEqual(n.restorePager([null,'cursor'],1),{history:[null,'cursor'],position:1});});
 const dom=new JSDOM('',{url:'https://kiln.invalid/#/runs',pretendToBeVisual:true}),w=dom.window;
 w.scrollTo=(_x,y)=>Object.defineProperty(w,'scrollY',{configurable:true,value:y});
 const changes=[],warnings=[];let flags;
 const nav=new n.ViewNavigation(w,(route,entry)=>changes.push({route,entry}),(...args)=>flags=args,message=>warnings.push(message));
 nav.setWorkspace(id);
 check('connected routes bind workspace without adding history',()=>{assert.equal(w.history.length,1);assert.equal(nav.route.workspace,id);});
 const queueGeneration=nav.generation;
 nav.save('queue','queue',{history:[null,'cursor'],position:1},queueGeneration,{state:'complete'});
 w.scrollTo(0,320);nav.go(n.runRoute(id,'games'));
 check('navigation adds history and leaves queue state intact',()=>{assert.equal(w.history.length,2);assert.deepEqual(flags,[true,false]);assert.equal(nav.entry.scroll,0);});
 nav.save('run',id,{page:1},nav.generation,{tab:'games'});
 nav.go(n.gameRoute({run_id:id,config_id:other,game_index:'50'}));
 nav.save('game',n.gameViewKey(nav.route),{choice:'12',position:1},nav.generation,{choice:'12',search:'Cast'});
 const gameHash=w.location.hash;
 check('stale components cannot change the current route',()=>{nav.save('queue','queue',{position:99},queueGeneration,{state:'failed'});assert.equal(w.location.hash,gameHash);});
 const settle=()=>new Promise(resolve=>setTimeout(resolve,40));
 nav.back();await settle();
 check('Back restores the run entry and pager',()=>{assert.equal(nav.route.runId,id);assert(!nav.route.game);assert.deepEqual(n.savedView('run',id),{page:1});assert.deepEqual(flags,[true,true]);});
 nav.back();await settle();
 check('Back restores queue cursor, filter and scroll',()=>{assert.equal(nav.route.query.state,'complete');assert.deepEqual(n.savedView('queue','queue'),{history:[null,'cursor'],position:1});assert.equal(nav.restoreTarget,320);});
 nav.forward();await settle();nav.forward();await settle();
 check('Forward restores exact replay boundary and filters',()=>{assert.equal(w.location.hash,gameHash);assert.equal(nav.route.query.choice,'12');assert.equal(nav.route.query.search,'Cast');assert.deepEqual(n.savedView('game',n.gameViewKey(nav.route)),{choice:'12',position:1});});
 nav.go(n.pageRoute('tools'));nav.save('tools','tools',{},nav.generation,{tab:'card'},'tab');const count=w.history.length;
 nav.save('tools','tools',{},nav.generation,{tab:'policy'},'tab');
 check('tool tab changes add an entry, filter edits replace it',()=>{assert.equal(w.history.length,count+1);nav.save('tools','tools',{},nav.generation,{tab:'policy'},'tab');assert.equal(w.history.length,count+1);});
 nav.dispose();dom.window.close();assert.deepEqual(warnings,[]);
 const summary={passed:true,scope:'route parsing and DOM history state; no native layout claim',checks};
 fs.writeFileSync(path.join(output,'summary.json'),JSON.stringify(summary,null,2)+'\n');console.log(JSON.stringify(summary,null,2));
}
main().catch(error=>{console.error(error);process.exitCode=1;});
