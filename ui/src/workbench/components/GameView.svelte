<script lang="ts">
  import BoardCard from './BoardCard.svelte';
  import BoardZones from './BoardZones.svelte';

  import {onMount,onDestroy,untrack} from 'svelte';
  import type {Job,GameRowView,LogsPage,ReplaySeekView,ReplayOperation,LogCategory} from '../../lib/protocol/workspace';
  import CardInspector from './CardInspector.svelte';
  import ArtifactExport from './ArtifactExport.svelte';
  import {currentViewRoute,savedView,restorePager,navigationGeneration,saveView,gameViewKey,restoreViewScroll} from '../navigation';
  import {replaySteps} from '../replay-steps';
  import {command,errorCode,message,saveJson,supports} from '../api';
  let {game,onBack,sourceJob,workspaceId,directory}:{game:GameRowView;onBack:()=>void;sourceJob:Job;workspaceId:string;directory:string}=$props();
  const viewGeneration=untrack(navigationGeneration),route=untrack(currentViewRoute),viewKey=untrack(()=>gameViewKey(route));
  const restored=untrack(()=>savedView<{search:string;category:string;logStep:string;history:Array<string|null>;position:number;playbackDelay:string;turnTarget:string;jumpStep:string;choice:string}>('game',viewKey));
  const pager=restorePager(restored.history,restored.position);
  const initialChoice=untrack(()=>route.query.choice??restored.choice??'0');let restorePending=true;
  const stepFilters=supports('logs.page:step_filter');
  let jumpStep=$state(untrack(()=>route.query.jump_step??restored.jumpStep??'')),logStep=$state(untrack(()=>route.query.step??restored.logStep??''));
  let turnTarget=$state(untrack(()=>route.query.turn??restored.turnTarget??'1')),jumping=$state(false),jumpVersion=0;
  let inspected=$state(''),playing=$state(false),playbackDelay=$state(untrack(()=>route.query.speed??restored.playbackDelay??'500'));
  let playbackTimer:ReturnType<typeof setTimeout>|undefined,automaticSeekVersion:number|null=null,playbackVersion=0;
  let logs=$state<LogsPage|null>(null),view=$state<ReplaySeekView|null>(null),error=$state(''),loading=$state(false),seeking=$state(false);
  let search=$state(untrack(()=>route.query.search??restored.search??'')),category=$state(untrack(()=>route.query.category??restored.category??'')),offset=$state(initialChoice),history=$state<Array<string|null>>(untrack(()=>pager.history)),position=$state(untrack(()=>pager.position)),operation:string|undefined;
  const safeOffset=$derived(/^\d+$/.test(offset)?BigInt(offset):0n);
  let logVersion=0,seekVersion=0,destroyed=false,timer:ReturnType<typeof setTimeout>|undefined;
  async function load(cursor:string|null=null) {
    const version=++logVersion;loading=true;error='';
    try {const page=await command('logs.page',{game:game.key,viewer:'workspace_owner',search:search||null,...(stepFilters&&logStep?{step:logStep}:{}),category:(category||null) as LogCategory|null,kind:null,min_turn:null,max_turn:null,cursor,page_size:100});if(version===logVersion&&!destroyed)logs=page;}
    catch(cause){if(version===logVersion&&!destroyed){if(cursor&&errorCode(cause)==='CURSOR_EXPIRED'){history=[null];position=0;await load();}else error=message(cause);}}finally{if(version===logVersion)loading=false;}
  }
  function filter() {++logVersion;loading=true;clearTimeout(timer);timer=setTimeout(()=>{history=[null];position=0;void load();},200);}
  function page(next:boolean) {if(next&&logs?.next_cursor){history=[...history.slice(0,position+1),logs.next_cursor];position++;}else if(!next&&position>0)position--;void load(history[position]);}
  async function cancelSeek(id:string){await command('operations.cancel',{operation_id:id}).catch(()=>{});}
  async function seek(value:string,automatic=false):Promise<boolean> {
    if(destroyed)return false;
    const valid=/^\d+$/.test(value)&&BigInt(value)<=BigInt(game.decisions);
    if(!automatic){cancelTurnJump();pausePlayback(!valid);}
    if(!valid){error=`Choose a boundary from 0 to ${game.decisions}.`;return false;}
    const version=++seekVersion;automaticSeekVersion=automatic?version:null;seeking=true;error='';
    const obsolete=()=>version!==seekVersion||destroyed;
    try {
      const previous=operation;operation=undefined;
      if(previous)await cancelSeek(previous);
      if(obsolete())return false;
      const deadline=Date.now()+2000;
      let result:ReplayOperation;
      for(;;){
        if(obsolete())return false;
        try{result=await command('replays.seek',{game:game.key,viewer:'workspace_owner',choice_offset:BigInt(value).toString()});break;}
        catch(cause){if(errorCode(cause)!=='RESOURCE_LIMIT'||!cause||typeof cause!=='object'||!('retryable' in cause)||cause.retryable!==true||Date.now()>=deadline)throw cause;await new Promise(resolve=>setTimeout(resolve,100));}
      }
      if(obsolete()){await cancelSeek(result.operation_id);return false;}
      operation=result.operation_id;
      while(result.status==='running'){
        await new Promise(resolve=>setTimeout(resolve,100));
        if(obsolete()){await cancelSeek(result.operation_id);return false;}
        const next=await command('operations.get',{operation_id:result.operation_id});
        if(!('view'in next))throw new Error('Unexpected replay response.');result=next;
        if(obsolete()){await cancelSeek(result.operation_id);return false;}
      }
      if(operation===result.operation_id)operation=undefined;
      if(result.error)throw result.error;if(!result.view)throw new Error('Replay did not return a saved boundary.');view=result.view;offset=value;if(restorePending){restorePending=false;restoreViewScroll(viewGeneration);}return true;
    }catch(cause){if(!obsolete())error=message(cause);return false;}finally{if(!obsolete()){seeking=false;automaticSeekVersion=null;}}
  }
  function cancelTurnJump(){++jumpVersion;jumping=false;}
  function editTurn(){cancelTurnJump();pausePlayback();}
  async function jumpTurn(){
    if(destroyed||seeking)return;pausePlayback();
    if(!/^\d+$/.test(turnTarget)||BigInt(turnTarget)>4294967295n){error='Global turn must be a whole number from 0 to 4,294,967,295.';return;}
    const version=++jumpVersion,turn=Number(BigInt(turnTarget));jumping=true;error='';
    try{
      const page=await command('logs.page',{game:game.key,viewer:'workspace_owner',search:null,...(stepFilters&&jumpStep?{step:jumpStep}:{}),category:'decision',kind:null,min_turn:turn,max_turn:turn,cursor:null,page_size:1});
      if(version!==jumpVersion||destroyed)return;
      const row=page.rows[0];if(!row){error=`No original decision was recorded for global turn ${turn}${jumpStep?` / ${jumpStep}`:''}.`;return;}
      await seek(row.decision_offset);
    }catch(cause){if(version===jumpVersion&&!destroyed)error=message(cause);}
    finally{if(version===jumpVersion&&!destroyed)jumping=false;}
  }
  function pausePlayback(cancelActive=true){
    ++playbackVersion;playing=false;clearTimeout(playbackTimer);playbackTimer=undefined;
    if(cancelActive&&automaticSeekVersion!==null&&automaticSeekVersion===seekVersion){
      ++seekVersion;automaticSeekVersion=null;seeking=false;
      const previous=operation;operation=undefined;if(previous)void cancelSeek(previous);
    }
  }
  function schedulePlayback(){
    clearTimeout(playbackTimer);if(!playing||seeking||destroyed)return;
    const version=playbackVersion;
    playbackTimer=setTimeout(async()=>{
      if(version!==playbackVersion||!playing||destroyed||!view)return;
      const next=BigInt(view.choice_offset)+1n;
      if(next>BigInt(view.total_choices)){pausePlayback();return;}
      const loaded=await seek(next.toString(),true);
      if(version!==playbackVersion||!playing||destroyed)return;
      if(!loaded||!view||BigInt(view.choice_offset)>=BigInt(view.total_choices)){pausePlayback();return;}
      schedulePlayback();
    },Number(playbackDelay));
  }
  function play(){
    if(document.hidden||destroyed||seeking||!view||BigInt(view.choice_offset)>=BigInt(view.total_choices))return;
    cancelTurnJump();++playbackVersion;offset=view.choice_offset;playing=true;schedulePlayback();
  }
  function inspect(name:string){cancelTurnJump();pausePlayback();inspected=name;}
  onMount(()=>{const visibility=()=>{if(document.hidden)pausePlayback();};document.addEventListener('visibilitychange',visibility);return()=>document.removeEventListener('visibilitychange',visibility);});
  $effect(()=>{const identity=game.key;void identity;view=null;untrack(()=>{void load(history[position]);void seek(initialChoice);});});
  $effect(()=>{const choice=view?.choice_offset??initialChoice;const data={choice,search,category,logStep,history:[...history],position,playbackDelay,turnTarget,jumpStep};untrack(()=>saveView('game',viewKey,data,viewGeneration,{choice,search,category,step:logStep,speed:playbackDelay,turn:turnTarget,jump_step:jumpStep}));});
  onDestroy(()=>{cancelTurnJump();pausePlayback();destroyed=true;++logVersion;++seekVersion;clearTimeout(timer);if(operation)void cancelSeek(operation);});
</script>
<div class="page-title"><div><button class="text-button" onclick={onBack}>← Back to run</button><h1>Game {game.key.game_index}</h1><p>{game.config_name} · {game.outcome} · seed <code>{game.seed}</code></p></div><span class="badge warning-badge">Workspace owner · private hands visible</span></div>
{#if error}<div class="notice error" role="alert">{error}</div>{/if}
<section class="panel"><div class="section-heading"><h2>Original-choice replay</h2><span class="badge">{seeking?'Seeking…':view?.boundary_label??'Not loaded'}</span></div><div class="toolbar"><button disabled={seeking} onclick={()=>seek('0')}>Start</button><button disabled={seeking||offset==='0'} onclick={()=>seek((safeOffset-1n).toString())}>Previous choice</button><label>Boundary<input class="small" inputmode="numeric" bind:value={offset} oninput={()=>pausePlayback()}/></label><button disabled={seeking} onclick={()=>seek(offset)}>Seek</button><button disabled={seeking||safeOffset>=BigInt(game.decisions)} onclick={()=>seek((safeOffset+1n).toString())}>Next choice</button><button disabled={seeking} onclick={()=>seek(game.decisions)}>End</button></div><div class="toolbar"><button disabled={!playing&&(!view||seeking||BigInt(view.choice_offset)>=BigInt(view.total_choices))} onclick={()=>playing?pausePlayback():play()}>{playing?'Pause replay':'Play replay'}</button><label>Replay speed<select bind:value={playbackDelay} onchange={(event)=>{playbackDelay=event.currentTarget.value;schedulePlayback();}}><option value="1000">1 choice / second</option><option value="500">2 choices / second</option><option value="250">4 choices / second</option></select></label><span class="muted" role="status">{playing?'Playing saved choices':view&&BigInt(view.choice_offset)>=BigInt(view.total_choices)?'End of recorded choices':'Playback paused'}</span></div><div class="toolbar"><label>Global turn<input class="small" inputmode="numeric" bind:value={turnTarget} oninput={editTurn}/></label>{#if stepFilters}<label>Replay step<select bind:value={jumpStep} onchange={editTurn}><option value="">Any recorded step</option>{#each replaySteps as [value,label]}<option {value}>{label}</option>{/each}</select></label>{/if}<button disabled={seeking||jumping} aria-busy={jumping} onclick={jumpTurn}>Jump to turn</button><span class="muted">First recorded decision in that turn{jumpStep?' and step':''}.</span></div><p class="muted">Speed is the minimum delay after a boundary loads. Slow seeks reduce the playback rate; hidden windows pause playback.</p><p class="muted">0 is setup; N is after N accepted original choices. Replay never calls a policy or model.</p></section>
{#if view}<section class="panel board-view"><div class="section-heading"><h2>Turn {view.turn} · {view.step}</h2><span>Active seat {view.active_seat+1}</span></div><div class="player-grid">{#each view.players as player}<article class="player-card"><h3>Seat {player.seat+1} · {player.deck}</h3><div class="player-life">{player.life}<small>life</small></div><p>{player.poison} poison · {player.in_game?'In game':'Eliminated'}</p><p>Mana: {player.mana_pool.map((count,index)=>`${['W','U','B','R','G','C'][index]} ${count}`).join(' · ')}</p><p>{player.hand_count} in hand · {player.library_count} in library</p><details><summary>Private hand</summary>{#each player.hand as card}<div class="card-line"><button class="text-button" onclick={()=>inspect(card.name)}>{card.name}</button><small>{card.object_ref}</small></div>{/each}</details></article>{/each}</div><h3>Battlefield</h3><div class="battlefield">{#each view.battlefield as card}<BoardCard {card} onInspect={inspect}/>{:else}<p class="empty">No permanents at this boundary.</p>{/each}</div><BoardZones stack={view.stack} graveyards={view.graveyards} exile={view.exile} command={view.command} onInspect={inspect}/><p class="muted">State hash <code>{view.state_hash}</code> · {view.choice_offset}/{view.total_choices} choices</p></section>{/if}
<section class="panel"><div class="section-heading"><div><h2>Detailed original log</h2><p class="muted">{logs?`${logs.total} matching rows · ${logs.events==='stored'?'events and choices':'choices only; engine events not recorded'}`:'Loading…'}</p></div><button disabled={!logs} onclick={()=>logs&&saveJson(`game-${game.key.game_index}-log-page.json`,logs)}>Export this page</button></div><div class="toolbar"><label>Search<input bind:value={search} oninput={filter} placeholder="Text in recorded logs"/></label>{#if stepFilters}<label>Log step<select bind:value={logStep} onchange={filter}><option value="">All recorded steps</option>{#each replaySteps as [value,label]}<option {value}>{label}</option>{/each}</select></label>{/if}<label>Category<select bind:value={category} onchange={filter}><option value="">All rows</option><option value="engine">Engine</option><option value="decision">Decisions</option></select></label></div><div class="table-scroll"><table><thead><tr><th>Sequence</th><th>Turn / step</th><th>Category</th><th>Event</th><th>Rules</th><th>Replay</th></tr></thead><tbody>{#each logs?.rows??[] as row}<tr><td>{row.seq}</td><td>{row.turn} / {row.step}</td><td>{row.category}</td><td>{row.text}</td><td>{row.rule_refs.join(', ')}</td><td><button class="text-button" onclick={()=>seek(row.decision_offset)}>Open boundary</button></td></tr>{/each}</tbody></table></div>{#if logs&&!logs.rows.length}<p class="empty">No matching original rows. Try clearing the filters.</p>{/if}<div class="pagination"><button disabled={position===0||loading} onclick={()=>page(false)}>Previous</button><span>Page {position+1}{loading?' · Loading…':''}</span><button disabled={!logs?.next_cursor||loading} onclick={()=>page(true)}>Next</button></div></section>

<ArtifactExport selection={{kind:'game',game:game.key}} {sourceJob} {workspaceId} {directory}/>
{#if inspected}{#key inspected}<CardInspector name={inspected} onClose={()=>inspected=''}/>{/key}{/if}
