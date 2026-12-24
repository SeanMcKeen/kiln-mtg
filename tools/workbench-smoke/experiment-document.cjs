/* Pure editor round-trip checks. No engine, provider or browser is started. */
const assert=require('node:assert/strict'),fs=require('node:fs'),path=require('node:path');
const esbuild=require('esbuild');
const root=process.cwd(),output=path.resolve(process.argv[2]||'/private/tmp/kiln-editor-check');
fs.mkdirSync(output,{mode:0o700});
async function main(){
 const bundle=path.join(output,'document.cjs');
 await esbuild.build({entryPoints:[path.join(root,'ui/src/workbench/experiment-document.ts')],outfile:bundle,bundle:true,platform:'node',format:'cjs'});
 const {readExperimentForm:read,patchExperimentForm:patch}=require(bundle);
 const {parse}=require(path.join(root,'ui/node_modules/yaml'));
 const decode=text=>parse(text,{intAsBigInt:true,maxAliasCount:0});
 const checks=[];function check(name,fn){fn();checks.push(name);}
 const value={spec:'kiln-spec/1',name:'source',mode:'pod',games:54,seed:'EXACT',seating:'balanced_rotation',decks:[{id:'pilot',source:{text:'Commander\nDeck A'}},{id:'field',source:{moxfield_export:'Commander\nDeck B'}}],policies:{default:{kind:'search',budget:{iterations:32,rollout_depth:60},guide:{kind:'playbook',playbook:'guide.rhai'}},field:{kind:'passive'}},limits:{max_turns:3,max_decisions:200000,coverage:'warn'},metrics:{decision_stats:false},outputs:{dir:'saved-output'}};
 const source=JSON.stringify(value,null,2).replace('"EXACT"','18446744073709551615');
 check('unchanged JSON is retained byte for byte',()=>assert.equal(patch(source,read(source)),source));
 check('max-u64 seed survives decoding',()=>assert.equal(read(source).seed,'18446744073709551615'));
 check('form edits retain advanced inputs and unknown diagnostics',()=>{
  const custom=source.replace('"outputs":', '"future_unknown_key": {"keep": true}, "outputs":');
  const edited=decode(patch(custom,{...read(custom),name:'edited'})),before=decode(custom);
  before.name='edited';assert.deepEqual(edited,before);
 });
 check('seed edits remain exact integers',()=>{const x=decode(patch(source,{...read(source),seed:'9007199254740993'}));assert.equal(x.seed,9007199254740993n);});
 check('default pilot changes retain per-deck overrides',()=>{const x=decode(patch(source,{...read(source),policy:'greedy'}));assert.deepEqual(x.policies,{default:{kind:'greedy'},field:{kind:'passive'}});});
 check('turn limit does not overwrite other limits',()=>{const x=decode(patch(source,{...read(source),maxTurns:8}));assert.deepEqual(x.limits,{max_turns:8n,max_decisions:200000n,coverage:'warn'});});
 check('deck edits retain source kind and original IDs',()=>{const x=decode(patch(source,{...read(source),deckB:'updated export'}));assert.equal(x.decks[1].source.moxfield_export,'updated export');assert.equal(x.decks[1].id,'field');assert.equal(x.decks[0].id,'pilot');});
 const yaml='# source note\nspec: kiln-spec/1\nname: yaml-source # name note\ndecks:\n  - id: custom\n    source: {text: deck}\n';
 check('omitted fields retain engine defaults and stay omitted',()=>{const form=read(yaml);assert.equal(form.games,'1000');assert.equal(form.seed,'0');assert.equal(form.maxTurns,100);const x=decode(patch(yaml,{...form,name:'renamed'}));assert(!('seed' in x));assert(!('games' in x));assert(!('limits' in x));});
 check('YAML comments survive an unrelated form edit',()=>{const result=patch(yaml,{...read(yaml),name:'renamed'});assert(result.includes('# source note'));assert(result.includes('# name note'));});
 check('unchanged YAML is retained byte for byte',()=>assert.equal(patch(yaml,read(yaml)),yaml));
 check('additional deck receives a distinct ID',()=>{const input=yaml.replace('id: custom','id: b');const x=decode(patch(input,{...read(input),deckB:'second deck'}));assert.deepEqual(x.decks.map(row=>row.id),['b','bb']);});
 check('named variant edits retain name and unrelated fields',()=>{const input=source.replace('"outputs":','"variants":{"upgrade":{"base":"pilot","swap":{"out":["Old"],"in":["New"]},"policy":{"kind":"passive"}}},"outputs":');const x=decode(patch(input,{...read(input),swapIn:'Replacement'}));assert.deepEqual(x.variants.upgrade.swap,{out:['Old'],in:['Replacement']});assert.deepEqual(x.variants.upgrade.policy,{kind:'passive'});});
 check('changing mode preserves unrepresented settings',()=>{const x=decode(patch(source,{...read(source),mode:'goldfish'}));assert.equal(x.decks.length,2);assert.equal(x.outputs.dir,'saved-output');});
 check('malformed input fails without conversion',()=>assert.throws(()=>read('spec: [broken')));
 check('duplicate keys are rejected',()=>assert.throws(()=>read(yaml+'name: duplicate\n'),/unique|duplicate/i));
 check('aliases remain in raw rather than modifying shared nodes',()=>assert.throws(()=>read(yaml+'extra: &a [1]\ncopy: *a\n')));
 check('file-backed decks remain raw',()=>assert.throws(()=>read(yaml.replace('{text: deck}','{file: deck.txt}')),/File-backed/));
 check('additional seats remain raw rather than being dropped',()=>{const x={...value,decks:[...value.decks,...value.decks]};assert.throws(()=>read(JSON.stringify(x).replace('"EXACT"','1')),/Additional seats/);});
 check('multiple variants remain raw rather than being collapsed',()=>{const x={...value,variants:{one:{base:'pilot'},two:{base:'pilot'}}};assert.throws(()=>read(JSON.stringify(x).replace('"EXACT"','1')),/Multiple named/);});
 check('oversized raw document is rejected before parsing',()=>assert.throws(()=>read(' '.repeat(8*1024*1024+1)),/8 MiB/));
 const summary={passed:true,scope:'pure YAML/JSON experiment form round trips; backend validation remains authoritative',checks};fs.writeFileSync(path.join(output,'summary.json'),JSON.stringify(summary,null,2)+'\n');console.log(JSON.stringify(summary,null,2));
}
main().catch(error=>{console.error(error);process.exitCode=1;});
