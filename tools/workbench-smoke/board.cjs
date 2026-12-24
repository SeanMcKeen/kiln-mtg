/* Deterministic board presentation checks; no layout/paint claims. */
const fs=require('node:fs'),path=require('node:path'),assert=require('node:assert/strict');
const {JSDOM}=require('jsdom'),esbuild=require('esbuild');
const root=process.cwd(),{compile}=require(path.join(root,'ui/node_modules/svelte/compiler'));
async function main(){
 const card={name:'Combat fixture',object_ref:'object-17',owner:0,controller:1,power:4,toughness:5,tapped:true,damage:2,attacking:0,blocking:null,counters:[{kind:'+1/+1',count:1}],commander:true,token:false,zone:'Battlefield'};
 const source=`import {mount,unmount} from 'svelte';import Card from './ui/src/workbench/components/BoardCard.svelte';import Zones from './ui/src/workbench/components/BoardZones.svelte';
 const card=${JSON.stringify(card)};window.inspected=[];const onInspect=name=>window.inspected.push(name);
 const apps=[mount(Card,{target:document.querySelector('#cards'),props:{card,onInspect}}),mount(Card,{target:document.querySelector('#cards'),props:{card:{...card,name:'Blocker',power:null,toughness:null,attacking:null,blocking:'object-17'},onInspect}}),mount(Zones,{target:document.querySelector('#zones'),props:{stack:[{name:'Ability',object_ref:'stack-1',controller:1,ability:0,targets:['object-17']}],graveyards:[[card],[]],exile:[card],command:[card],onInspect}})];window.cleanup=()=>Promise.all(apps.map(app=>unmount(app)));`;
 const build=await esbuild.build({stdin:{contents:source,resolveDir:root,sourcefile:'board-entry.js'},bundle:true,write:false,format:'iife',platform:'browser',conditions:['browser'],nodePaths:[path.join(root,'ui/node_modules')],define:{'process.env.NODE_ENV':'"production"'},plugins:[{name:'svelte',setup(build){build.onLoad({filter:/\.svelte$/},args=>({contents:compile(fs.readFileSync(args.path,'utf8'),{filename:args.path,generate:'client',dev:false}).js.code,resolveDir:path.dirname(args.path)}));}}]});
 const dom=new JSDOM('<div id="cards"></div><div id="zones"></div>',{runScripts:'outside-only'});
 try{
  dom.window.eval(build.outputFiles[0].text);await new Promise(resolve=>setTimeout(resolve,0));
  const document=dom.window.document,first=document.querySelector('#cards article'),second=document.querySelectorAll('#cards article')[1];
  for(const text of ['4/5','2 damage marked','Attacking seat 1','Owned by seat 1','1 +1/+1','Commander','object-17'])assert(first.textContent.includes(text),text);
  assert(first.classList.contains('tapped'));assert(second.textContent.includes('Blocking object-17'));assert(!second.textContent.includes('null'));assert(!second.textContent.includes('Attacking'));
  first.querySelector('button').click();assert.deepEqual([...dom.window.inspected],['Combat fixture']);
  assert(document.querySelector('.stack-list').textContent.includes('Targets: object-17'));assert(document.querySelector('.stack-list').textContent.includes('ability 0'));
  const zones=[...document.querySelectorAll('#zones details')];assert.equal(zones.length,4);assert(zones[1].textContent.includes('No cards in this zone.'));
  for(const zone of [zones[0],zones[2],zones[3]]){zone.open=true;zone.querySelector('button').click();}
  assert.equal(dom.window.inspected.length,4);
  console.log('Board presentation passed: combat, resources on objects, distinct IDs, stack targets, zones and inspection. No graphics measured.');
 }finally{await dom.window.cleanup?.();dom.window.close();}
}
main().catch(error=>{console.error(error);process.exitCode=1;});
