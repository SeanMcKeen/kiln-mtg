/** Hash routes work from packaged assets without a web server. Only view state
 * belongs here; credentials, live choices, hands and draft source never do. */
export type WorkbenchPage='runs'|'new'|'decks'|'play'|'tools'|'agents'|'settings';
export type ViewRoute={page:WorkbenchPage;runId?:string;game?:{configId:string;index:string};sessionId?:string;workspace?:string;query:Record<string,string>};
type View={key:string;data:Record<string,unknown>};
export type ViewEntry={format:'kiln-view/1';id:string;index:number;base:number;hash:string;views:Record<string,View>;scroll:number};
const uuid=/^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
const u64=/^(0|[1-9][0-9]*)$/;
export const runTabs=['summary','games','activity','cards','pilots','inputs'];
const chartIds=['outcome_counts','deck_win_rate','seat_win_rate','win_turn_histogram','mulligans','opening_features','paired_delta','loss_destinations'];
const outcomes=['win','draw','lost','capped','not_played'];
const states=['queued','running','pause_requested','paused','complete','cancelled','failed','interrupted','cancelling'];
function id(value:string){if(!uuid.test(value))throw new Error('View link has an invalid identifier.');return value;}
function integer(value:string,max=18446744073709551615n){if(!u64.test(value)||BigInt(value)>max)throw new Error('View link has an invalid integer.');return value;}
function one(value:string,values:string[]){if(!values.includes(value))throw new Error('View link has an unsupported filter.');return value;}
export function pageRoute(page:WorkbenchPage):ViewRoute{return {page,query:{}};}
export function runRoute(runId:string,tab='summary'):ViewRoute{return {page:'runs',runId:id(runId),query:{tab:one(tab,runTabs)}};}
export function gameRoute(key:{run_id:string;config_id:string;game_index:string},choice='0'):ViewRoute{return {...runRoute(key.run_id,'games'),game:{configId:id(key.config_id),index:integer(key.game_index)},query:{choice:integer(choice)}};}
export function sessionRoute(sessionId:string):ViewRoute{return {page:'play',sessionId:id(sessionId),query:{}};}
export function parseViewRoute(hash:string):ViewRoute {
  if(!hash||hash==='#')return pageRoute('runs');
  if(hash.length>8192||!hash.startsWith('#/'))throw new Error('Use a Kiln view link beginning with #/.');
  const fragment=hash.slice(1),separator=fragment.indexOf('?');
  const path=separator<0?fragment:fragment.slice(0,separator),query=separator<0?'':fragment.slice(separator+1);
  if(path.includes('//')||path.endsWith('/')||query.includes('?')||query.includes('#'))throw new Error('View link has an invalid path or query.');
  const parts=path.split('/').filter(Boolean).map(part=>decodeURIComponent(part));
  let route:ViewRoute;
  if(parts[0]==='runs'&&parts.length===2)route=runRoute(parts[1]);
  else if(parts[0]==='runs'&&parts.length===5&&parts[2]==='games')route=gameRoute({run_id:parts[1],config_id:parts[3],game_index:parts[4]});
  else if(parts[0]==='sessions'&&parts.length===2)route=sessionRoute(parts[1]);
  else if(parts.join('/')==='experiments/draft')route=pageRoute('new');
  else if(parts.length===1&&['runs','decks','play','tools','agents','settings'].includes(parts[0]))route=pageRoute(parts[0] as WorkbenchPage);
  else throw new Error('Unknown Kiln view link.');
  route.query={};
  const params=new URLSearchParams(query);
  const allowed=route.game?['choice','search','category','step','speed','turn','jump_step']:route.runId?['tab','config','outcome','chart']:route.page==='runs'?['state']:route.page==='tools'?['tab']:route.page==='decks'?['search']:[];
  for(const [name,value] of params){
    if(params.getAll(name).length!==1)throw new Error('View link repeats a parameter.');
    if(name==='w'){route.workspace=id(value);continue;}
    if(!allowed.includes(name))throw new Error('View link has an unsupported parameter.');
    if(new TextEncoder().encode(value).length>256)throw new Error('View filter exceeds 256 UTF-8 bytes.');
    if(name==='choice')integer(value);
    else if(name==='turn')integer(value,4294967295n);
    else if(name==='config')id(value);
    else if(name==='outcome'&&value)one(value,outcomes);
    else if(name==='state'&&value)one(value,states);
    else if(name==='chart')one(value,chartIds);
    else if(name==='category'&&value)one(value,['engine','decision']);
    else if(name==='speed')one(value,['250','500','1000']);
    else if(name==='tab')one(value,route.page==='tools'?['card','scenario','policy','reference','data']:runTabs);
    route.query[name]=value;
  }
  return route;
}
export function viewHash(route:ViewRoute):string {
  const path=route.game?`runs/${route.runId}/games/${route.game.configId}/${route.game.index}`:route.runId?`runs/${route.runId}`:route.sessionId?`sessions/${route.sessionId}`:route.page==='new'?'experiments/draft':route.page;
  const query=new URLSearchParams();if(route.workspace)query.set('w',route.workspace);
  for(const name of Object.keys(route.query).sort())if(route.query[name]!=='')query.set(name,route.query[name]);
  return `#/${path}${query.size?'?'+query.toString():''}`;
}
export function gameViewKey(route:ViewRoute):string{return `${route.runId}/${route.game?.configId}/${route.game?.index}`;}
function stored(value:unknown,hash:string):value is ViewEntry {
  if(!value||typeof value!=='object')return false;const entry=value as ViewEntry;
  return entry.format==='kiln-view/1'&&uuid.test(entry.id)&&Number.isSafeInteger(entry.index)&&entry.index>=0&&Number.isSafeInteger(entry.base)&&entry.base>=0&&entry.hash===hash&&typeof entry.views==='object'&&entry.views!==null&&Number.isFinite(entry.scroll)&&entry.scroll>=0;
}
let active:ViewNavigation|null=null;
export function viewNavigation(){return active;}
export function navigationGeneration(){return active?.generation??0;}
export function savedView<T>(scope:string,key:string):Partial<T>{const view=active?.entry.views[scope];return view?.key===key&&view.data&&typeof view.data==='object'&&!Array.isArray(view.data)?view.data as Partial<T>:{};}
export function restorePager(cursors:unknown,position:unknown):{history:Array<string|null>;position:number}{
  if(!Array.isArray(cursors)||!cursors.length||cursors.length>2048||cursors.some(value=>value!==null&&(typeof value!=='string'||value.length>4096))||!Number.isSafeInteger(position)||Number(position)<0||Number(position)>=cursors.length)return {history:[null],position:0};
  return {history:cursors,position:Number(position)};
}
export function restoreViewScroll(generation:number){if(active?.generation===generation)active.restoreScroll(active.restoreTarget);}
export function currentViewRoute(){return active?.route??pageRoute('runs');}
export function saveView(scope:string,key:string,data:Record<string,unknown>,generation:number,query:Record<string,string>={},pushOnChange?:string){active?.save(scope,key,data,generation,query,pushOnChange);}
export class ViewNavigation {
  route:ViewRoute;entry:ViewEntry;generation=0;restoreTarget=0;workspace:string|undefined;
  private cache=new Map<string,ViewEntry>();private scrollTimer:ReturnType<typeof setTimeout>|undefined;
  constructor(private browser:Window,private change:(route:ViewRoute,entry:ViewEntry)=>void,private status:(back:boolean,forward:boolean)=>void,private warning:(message:string)=>void){
    let route:ViewRoute;try{route=parseViewRoute(browser.location.hash);}catch{route=pageRoute('runs');warning('The saved view link is invalid. Choose a destination to continue.');}
    this.route=route;const hash=viewHash(route);
    this.entry=stored(browser.history.state,hash)?browser.history.state:this.fresh(hash,0,browser.history.length-1);
    active=this;this.write();browser.addEventListener('popstate',this.pop);browser.addEventListener('hashchange',this.hashChanged);browser.addEventListener('scroll',this.scroll,{passive:true});
    this.emit();
  }
  private fresh(hash:string,index:number,base:number):ViewEntry{return {format:'kiln-view/1',id:this.browser.crypto.randomUUID(),index,base,hash,views:{},scroll:0};}
  private remember(){this.cache.delete(this.entry.id);this.cache.set(this.entry.id,this.entry);while(this.cache.size>64)this.cache.delete(this.cache.keys().next().value!);}
  private flags(){this.status(this.entry.index>0,this.entry.base+this.entry.index+1<this.browser.history.length);}
  private write(){
    this.entry.hash=viewHash(this.route);this.remember();
    try{this.browser.history.replaceState(JSON.parse(JSON.stringify(this.entry)),'',this.entry.hash);}catch{this.warning('View history could not be saved. Current work and service jobs remain available.');}
    this.flags();
  }
  private emit(){this.restoreTarget=this.entry.scroll;++this.generation;this.flags();this.change(this.route,this.entry);}
  private scroll=()=>{this.entry.scroll=Math.max(0,this.browser.scrollY);this.remember();clearTimeout(this.scrollTimer);this.scrollTimer=setTimeout(()=>this.write(),100);};
  private pop=()=>{
    clearTimeout(this.scrollTimer);
    try{
      const route=parseViewRoute(this.browser.location.hash),hash=viewHash(route),state=this.browser.history.state;
      this.route=route;this.entry=stored(state,hash)?this.cache.get(state.id)??state:this.fresh(hash,this.entry.index+1,this.entry.base);
      this.write();this.emit();
    }catch{this.warning('The saved view link is invalid. Choose a destination to continue.');}
  };
  private hashChanged=()=>{if(this.browser.location.hash!==this.entry.hash)this.pop();};
  setWorkspace(workspace:string){this.workspace=workspace;if(!this.route.workspace){this.route={...this.route,workspace};this.write();}this.emit();}
  go(route:ViewRoute,{replace=false,notify=true}:{replace?:boolean;notify?:boolean}={}){
    clearTimeout(this.scrollTimer);this.entry.scroll=Math.max(0,this.browser.scrollY);this.write();
    const target={...route,workspace:route.workspace??this.workspace,query:{...route.query}},hash=viewHash(target);
    if(hash===this.entry.hash){if(notify)this.emit();return;}
    if(!replace){for(const [key,value] of this.cache)if(value.index>this.entry.index)this.cache.delete(key);this.entry=this.fresh(hash,this.entry.index+1,this.entry.base);this.browser.history.pushState(this.entry,'',hash);}
    else this.entry={...this.entry,hash,views:{},scroll:0};
    this.route=target;this.write();if(notify)this.emit();
  }
  save(scope:string,key:string,data:Record<string,unknown>,generation:number,query:Record<string,string>,pushOnChange?:string){
    if(generation!==this.generation)return;
    const matches=scope==='queue'?this.route.page==='runs'&&!this.route.runId:scope==='run'?this.route.runId===key&&!this.route.game:scope==='game'?!!this.route.game&&gameViewKey(this.route)===key:scope==='tools'?this.route.page==='tools':scope==='decks'?this.route.page==='decks':false;
    if(!matches)return;
    const encoded=JSON.stringify(data);if(encoded.length>256*1024){this.warning('This view has too much page history to save. Its filters remain in the view link.');return;}
    const route={...this.route,query:{...this.route.query,...query}};
    try{parseViewRoute(viewHash(route));}catch{this.warning('Some edited filters cannot be saved in a view link. Repair those filters before sharing the view.');return;}
    if(pushOnChange&&this.route.query[pushOnChange]!==undefined&&this.route.query[pushOnChange]!==query[pushOnChange])this.go(route,{notify:false});
    else this.route=route;
    this.entry.views[scope]={key,data:JSON.parse(encoded)};this.write();
  }
  back(){if(this.entry.index>0){this.browser.history.back();return true;}return false;}
  forward(){this.browser.history.forward();}
  backOr(route:ViewRoute){
    const previous=[...this.cache.values()].find(entry=>entry.index===this.entry.index-1&&entry.base===this.entry.base);
    if(previous){const target=parseViewRoute(previous.hash);if(target.page===route.page&&target.runId===route.runId&&!target.game&&!target.sessionId&&this.back())return;}
    this.go(route);
  }
  restoreScroll(scroll:number){const generation=this.generation;this.browser.requestAnimationFrame(()=>this.browser.requestAnimationFrame(()=>{if(generation===this.generation)this.browser.scrollTo(0,scroll);}));}
  dispose(){clearTimeout(this.scrollTimer);this.browser.removeEventListener('popstate',this.pop);this.browser.removeEventListener('hashchange',this.hashChanged);this.browser.removeEventListener('scroll',this.scroll);if(active===this)active=null;}
}
