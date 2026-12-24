import {isMap,parseDocument,type Document} from 'yaml';

export type ExperimentForm={
  mode:'pod'|'goldfish'|'ab'|'opening_hands';name:string;games:string;seed:string;
  deckA:string;deckB:string;policy:string;maxTurns:number;swapOut:string;swapIn:string;
};
type Mapping=Record<string,unknown>;
function mapping(value:unknown,label:string):Mapping {
  if(!value||typeof value!=='object'||Array.isArray(value))throw new Error(`${label} must be a mapping. Keep this document in the raw editor.`);
  return value as Mapping;
}
function string(value:unknown,label:string,fallback?:string):string {
  if(value===undefined&&fallback!==undefined)return fallback;
  if(typeof value!=='string')throw new Error(`${label} must be text. Repair it in the raw editor.`);
  return value;
}
function integer(value:unknown,label:string,fallback:bigint,min:bigint,max:bigint):string {
  const number=value===undefined?fallback:value;
  if(typeof number!=='bigint'||number<min||number>max)throw new Error(`${label} is outside the form's supported integer range. Keep it in the raw editor.`);
  return number.toString();
}
function parse(source:string):{document:Document;value:Mapping} {
  if(new TextEncoder().encode(source).length>8*1024*1024)throw new Error('The form editor supports documents up to 8 MiB.');
  const document=parseDocument(source,{intAsBigInt:true,uniqueKeys:true,stringKeys:true,strict:true});
  if(document.errors.length)throw new Error(document.errors[0].message);
  if(document.warnings.length)throw new Error(document.warnings[0].message);
  if(!isMap(document.contents))throw new Error('Experiment must be a YAML or JSON mapping.');
  return {document,value:mapping(document.toJS({maxAliasCount:0}),'Experiment')};
}
function decks(value:Mapping):Mapping[] {
  if(!Array.isArray(value.decks)||value.decks.length<1||value.decks.length>2)throw new Error('This form supports one or two deck rows. Additional seats remain available in the raw editor.');
  return value.decks.map((deck,index)=>mapping(deck,`Deck ${index+1}`));
}
function deckText(deck:Mapping):string {
  const source=mapping(deck.source,'Deck source');
  if(typeof source.text==='string')return source.text;
  if(typeof source.moxfield_export==='string')return source.moxfield_export;
  throw new Error('File-backed deck sources remain in the raw editor; converting them must not replace the file reference.');
}
function variant(value:Mapping):[string,Mapping]|null {
  if(value.variants===undefined)return null;
  const entries=Object.entries(mapping(value.variants,'Variants'));
  if(entries.length>1)throw new Error('Multiple named variants remain in the raw editor. They will not be collapsed into one comparison.');
  if(!entries.length)return null;
  return [entries[0][0],mapping(entries[0][1],'Variant')];
}
function cards(value:unknown):string {
  if(value===undefined)return '';
  if(!Array.isArray(value)||value.some(item=>typeof item!=='string'))throw new Error('Variant swaps must be lists of card names.');
  return value.join('\n');
}
function form(value:Mapping):ExperimentForm {
  if(value.spec!=='kiln-spec/1')throw new Error('This form edits kiln-spec/1 documents.');
  const mode=string(value.mode,'Mode','pod');
  if(!['pod','goldfish','ab','opening_hands'].includes(mode))throw new Error('Unsupported mode. Keep this document in the raw editor.');
  const rows=decks(value),comparison=variant(value);
  if(comparison&&comparison[1].base!==rows[0].id)throw new Error('This form edits variants of the first deck. Other comparison layouts remain in the raw editor.');
  const swap=comparison?mapping(comparison[1].swap??{},'Variant swap'):{};
  const limits=mapping(value.limits??{},'Limits'),policies=mapping(value.policies??{},'Policies');
  const pilot=mapping(policies.default??{kind:'greedy'},'Default pilot');
  return {name:string(value.name,'Name'),mode:mode as ExperimentForm['mode'],
    games:integer(value.games,'Games',1000n,1n,10000000n),seed:integer(value.seed,'Seed',0n,0n,18446744073709551615n),
    deckA:deckText(rows[0]),deckB:rows[1]?deckText(rows[1]):'',policy:string(pilot.kind,'Pilot kind'),
    maxTurns:Number(integer(limits.max_turns,'Turn limit',100n,1n,4294967295n)),swapOut:cards(swap.out),swapIn:cards(swap.in)};
}
export function readExperimentForm(source:string):ExperimentForm {return form(parse(source).value);}

/** Patch only edited controls. Unrepresented fields and defaults stay in the
 * original document; backend validation remains authoritative for its schema. */
export function patchExperimentForm(source:string,next:ExperimentForm):string {
  const {document,value}=parse(source),previous=form(value);
  const changed=<K extends keyof ExperimentForm>(key:K)=>next[key]!==previous[key];
  if(!(Object.keys(next) as Array<keyof ExperimentForm>).some(changed))return source;
  for(const key of ['name','mode'] as const)if(changed(key))document.set(key,next[key]);
  for(const key of ['games','seed'] as const)if(changed(key))document.set(key,BigInt(next[key]));
  if(changed('maxTurns'))document.setIn(['limits','max_turns'],next.maxTurns);
  if(changed('policy'))document.setIn(['policies','default'],document.createNode({kind:next.policy}));
  const rows=decks(value);
  for(const [index,key] of ['deckA','deckB'].entries()){
    const field=key as 'deckA'|'deckB';if(!changed(field))continue;
    if(rows[index]){
      const original=mapping(rows[index].source,'Deck source');
      document.setIn(['decks',index,'source',typeof original.moxfield_export==='string'?'moxfield_export':'text'],next[field]);
    }else if(next[field].trim()){
      let id='b';const ids=new Set(rows.map(row=>row.id));while(ids.has(id))id+='b';
      document.addIn(['decks'],document.createNode({id,source:{text:next[field]}}));
    }
  }
  if(changed('swapOut')||changed('swapIn')){
    const existing=variant(value),id=existing?.[0]??'variant';
    if(!existing)document.setIn(['variants',id],document.createNode({base:rows[0].id,swap:{}}));
    for(const [field,key] of [['swapOut','out'],['swapIn','in']] as const)if(changed(field))document.setIn(['variants',id,'swap',key],document.createNode(next[field].split('\n').filter(line=>line.trim())));
  }
  return document.toString({lineWidth:0});
}
