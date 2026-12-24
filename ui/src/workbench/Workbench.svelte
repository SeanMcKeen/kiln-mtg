<script lang="ts">
  import {onMount,untrack} from 'svelte';
  import type {Job,JobsPage,JobState,GameRowView} from '../lib/protocol/workspace';
  import {command,detach,desktopDefaults,errorCode,message,nativeAvailable,openWorkspace,short,type Connection} from './api';
  import {ViewNavigation,parseViewRoute,restorePager,pageRoute,runRoute,currentViewRoute,navigationGeneration,saveView,type ViewRoute,type ViewEntry} from './navigation';
  import ExperimentBuilder from './components/ExperimentBuilder.svelte';
  import Tools from './components/Tools.svelte';
  import Play from './components/Play.svelte';
  import GuestPlay from './components/GuestPlay.svelte';
  let guestOpen=$state(false);
  import RunDetail from './components/RunDetail.svelte';
  import CommandMenu,{type WorkbenchCommand} from './components/CommandMenu.svelte';
  import DeckLibrary,{type SavedDeck} from './components/DeckLibrary.svelte';
  let connection=$state<Connection|null>(null),workspace=$state(''),dbPath=$state(''),error=$state(''),listError=$state(''),connecting=$state(false),loading=$state(false),disconnected=$state(false);
  let page=$state<'runs'|'new'|'decks'|'play'|'tools'|'agents'|'settings'>('runs'),jobs=$state<JobsPage|null>(null),selected=$state<Job|null>(null),stateFilter=$state('');
  let history=$state<Array<string|null>>([null]),position=$state(0),deckDraft=$state<SavedDeck|null>(null),specDraft=$state(''),notice=$state('');
  let viewLink=$state(''),linkError=$state('');
  function openViewLink(){try{const route=parseViewRoute(viewLink.trim());linkError='';router?.go(route);}catch(cause){linkError=message(cause);}}
  let router:ViewNavigation|undefined,routeRequest=0,prefillPending=false;
  let routeVersion=$state(0),routeLoading=$state(false),routeError=$state(''),initialGame=$state<GameRowView|null>(null),canBack=$state(false),canForward=$state(false);
  async function applyRoute(route:ViewRoute,entry:ViewEntry){
    guestOpen=false;
    const request=++routeRequest,selection=connection,scroll=entry.scroll;routeVersion++;routeError='';routeLoading=false;selected=null;initialGame=null;
    if(!selection)return;
    try{
      if(route.workspace&&route.workspace!==selection.workspace.workspace_id)throw new Error('This view link belongs to another workspace. Open that workspace or choose a destination here.');
      if(route.page==='play'&&!selection.hello.capabilities.includes('sessions.create'))throw new Error('Local play is unavailable in this workspace service.');
      if(route.page==='tools'&&!selection.hello.capabilities.includes('tools.inspect'))throw new Error('Owner tools are unavailable in this workspace service.');
      page=route.page;notice='';
      if(page==='new'){if(!prefillPending){deckDraft=null;specDraft='';}prefillPending=false;}
      if(page==='runs'&&!route.runId){const data=entry.views.queue?.data;stateFilter=route.query.state??'';const pager=restorePager(data?.history,data?.position);history=pager.history;position=pager.position;await load(history[position]);}
      if(route.runId){
        routeLoading=true;const job=await command('jobs.get',{run_id:route.runId});if(request!==routeRequest||connection!==selection)return;
        let game:GameRowView|null=null;
        if(route.game){if(!selection.hello.capabilities.includes('games.get'))throw new Error('Direct game links need an updated workspace service. Open the run games table or update the service.');game=await command('games.get',{game:{run_id:route.runId,config_id:route.game.configId,game_index:route.game.index},viewer:'workspace_owner'});}
        if(request!==routeRequest||connection!==selection)return;selected=job;initialGame=game;page='runs';
      }
      if(request===routeRequest)router?.restoreScroll(scroll);
    }catch(cause){if(request===routeRequest&&connection===selection)routeError=message(cause);}
    finally{if(request===routeRequest)routeLoading=false;}
  }
  $effect(()=>{if(connection&&page==='runs'&&!selected&&!routeLoading&&!routeError){const data={history:[...history],position};const state=stateFilter;const generation=navigationGeneration();untrack(()=>saveView('queue','queue',data,generation,{state}));}});
  let commandMenu=$state(false),commandReturnFocus=$state<HTMLElement|null>(null);
  function openCommands(){commandReturnFocus=document.activeElement instanceof HTMLElement?document.activeElement:null;commandMenu=true;}
  const commands=$derived<WorkbenchCommand[]>([
    {id:'runs',label:'Open runs',description:'Inspect the shared simulation queue',disabled:!connection,run:()=>navigate('runs')},
    {id:'new',label:'New experiment',description:'Edit and validate frozen experiment inputs',disabled:!connection,run:()=>navigate('new')},
    {id:'decks',label:'Open deck library',description:'Import and reuse local deck versions',disabled:!connection,run:()=>navigate('decks')},
    {id:'play',label:'Open local play',description:'Goldfish, human choices and saved Rust pilots',disabled:!connection?.hello.capabilities.includes('sessions.create'),run:()=>navigate('play')},
    {id:'tools',label:'Open judge and tools',description:'Card coverage, scenarios, policies and reference observations',disabled:!connection?.hello.capabilities.includes('tools.inspect'),run:()=>navigate('tools')},
    {id:'agents',label:'Terminal agent setup',description:'Official terminal clients and local MCP configuration',disabled:!connection,run:()=>navigate('agents')},
    {id:'workspace',label:connection?'Workspace settings':'Open a workspace',description:'Configure a local directory and card database',run:()=>{if(connection)navigate('settings');else document.querySelector<HTMLInputElement>('.workspace-picker input')?.focus();}},
    {id:'refresh',label:'Refresh runs',description:'Update the current queue page from the local service',disabled:!connection,run:()=>{navigate('runs');void load(history[position]);}}
  ]);
  let fetchVersion=0,selectionVersion=0,foregroundLoads=0;
  let inFlight:{key:string;promise:Promise<void>}|null=null;
  const busyJobs=$derived(jobs?.jobs.filter(job=>['queued','running','pause_requested','cancelling'].includes(job.state))??[]);
  async function load(cursor:string|null=null,{quiet=false}:{quiet?:boolean}={}) {
    const selection=connection;
    if(!selection)return;
    if(!quiet){foregroundLoads++;loading=true;}
    const states=stateFilter?[stateFilter as JobState]:[];
    const key=JSON.stringify([selection.generation,states,cursor]);
    try {
      if(inFlight?.key===key){await inFlight.promise;return;}
      const version=++fetchVersion;
      const task=(async()=>{
        try {
          const value=await command('jobs.list',{states,cursor,page_size:50});
          if(version===fetchVersion&&connection===selection){jobs=value;disconnected=false;listError='';}
        }catch(cause){
          if(version===fetchVersion&&connection===selection){
            if(cursor&&errorCode(cause)==='CURSOR_EXPIRED'){history=[null];position=0;await load(null,{quiet});}
            else{listError=message(cause);disconnected=errorCode(cause)==='INTERNAL'||!errorCode(cause);}
          }
        }
      })();
      inFlight={key,promise:task};
      try{await task;}finally{if(inFlight?.promise===task)inFlight=null;}
    }finally{if(!quiet){foregroundLoads--;loading=foregroundLoads>0;}}
  }
  async function connect(){
    const version=++selectionVersion,previous=connection;connecting=true;error='';
    try{
      const value=await openWorkspace(workspace,dbPath);if(version!==selectionVersion)return;
      connection=value;listError='';disconnected=false;selected=null;initialGame=null;jobs=null;history=[null];position=0;
      localStorage.setItem('kiln.workspace',workspace);localStorage.setItem('kiln.cardDb',dbPath);
      if(previous&&previous.workspace.workspace_id!==value.workspace.workspace_id){router!.workspace=value.workspace.workspace_id;router!.go(pageRoute('runs'),{replace:true});}
      else router?.setWorkspace(value.workspace.workspace_id);
      await load(history[position]);
    }catch(cause){if(version===selectionVersion)error=message(cause);}finally{if(version===selectionVersion)connecting=false;}
  }
  function navigate(next:typeof page){guestOpen=false;if(next==='new'){deckDraft=null;specDraft='';prefillPending=false;}router?.go(pageRoute(next));}
  function filter(){history=[null];position=0;void load();}
  function paginate(next:boolean){if(next&&jobs?.next_cursor){history=[...history.slice(0,position+1),jobs.next_cursor];position++;}else if(!next&&position>0)position--;void load(history[position]);}
  function submitted(job:Job){router?.go(runRoute(job.run_id));void load();}
  function useDeck(deck:SavedDeck){specDraft='';deckDraft=deck;prefillPending=true;router?.go(pageRoute('new'));}
  async function copy(value:string){try{await navigator.clipboard.writeText(value);notice='Copied to clipboard.';}catch{notice='Clipboard access is unavailable. Select and copy the text below.';}}
  onMount(()=>{router=new ViewNavigation(window,(route,entry)=>void applyRoute(route,entry),(back,forward)=>{canBack=back;canForward=forward;},text=>notice=text);const shortcuts=(event:KeyboardEvent)=>{if((event.metaKey||event.ctrlKey)&&!event.altKey&&event.key.toLowerCase()==='k'){event.preventDefault();if(event.repeat)return;if(commandMenu)commandMenu=false;else openCommands();}};window.addEventListener('keydown',shortcuts);workspace=localStorage.getItem('kiln.workspace')??'';dbPath=localStorage.getItem('kiln.cardDb')??'';if(nativeAvailable())void desktopDefaults().then(value=>{if(!workspace)workspace=value.workspace;if(!dbPath)dbPath=value.card_db;}).catch(()=>{});const timer=setInterval(()=>{if(connection&&position===0&&!inFlight)void load(null,{quiet:true});},2500);return()=>{++routeRequest;router?.dispose();window.removeEventListener('keydown',shortcuts);clearInterval(timer);++fetchVersion;++selectionVersion;detach();};});
</script>
<svelte:head><title>Kiln · Simulation workbench</title><meta name="description" content="Local Rust simulation workbench with original logs, statistical reports and terminal-agent coordination."/></svelte:head>
<a class="skip-link" href="#workbench-main" onclick={(event)=>{event.preventDefault();document.getElementById('workbench-main')?.focus();}}>Skip to content</a>
<div class="workbench-shell" inert={commandMenu}><aside class="sidebar"><a class="brand" href="#/runs" onclick={(event)=>{event.preventDefault();navigate('runs');}}><span class="brand-symbol">K</span><span>Kiln<small>SIMULATION WORKBENCH</small></span></a><p class="nav-heading">Workspace</p><nav aria-label="Main navigation">{#each [['runs','Runs'],['new','New experiment'],['decks','Deck library'],['play','Play'],['tools','Judge & tools'],['agents','Terminal agents'],['settings','Workspace settings']] as [value,label]}<button class:active={page===value} aria-current={page===value?'page':undefined} disabled={(!connection&&value!=='settings')||(value==='play'&&!connection?.hello.capabilities.includes('sessions.create'))||(value==='tools'&&!connection?.hello.capabilities.includes('tools.inspect'))} title={value==='play'&&!connection?.hello.capabilities.includes('sessions.create')?'This service does not advertise local play. Drain and restart it with the newer engine.':value==='tools'&&!connection?.hello.capabilities.includes('tools.inspect')?'This service does not advertise owner tools. Drain and restart it with the newer engine.':undefined} onclick={()=>navigate(value as typeof page)}><span>{label}</span>{#if value==='runs'&&busyJobs.length}<small>{busyJobs.length}</small>{/if}</button>{/each}<button class:active={guestOpen} disabled={!nativeAvailable()} onclick={()=>guestOpen=true}><span>Play with friends</span></button></nav><div class="sidebar-status"><span class:online={!!connection&&!disconnected} class="status-dot"></span><strong>{connection?(disconnected?'Reconnecting':'Service connected'):'No workspace open'}</strong><p>{connection?short(connection.workspace.workspace_id):'Open a local directory to begin.'}</p><small>Closing Kiln leaves service jobs running.</small></div></aside>
<div class="workbench-content"><header class="topbar"><div class="history-controls"><button disabled={!canBack&&!guestOpen} onclick={()=>{if(guestOpen)guestOpen=false;else router?.back();}} aria-label="Back">←</button><button disabled={!canForward||guestOpen} onclick={()=>router?.forward()} aria-label="Forward">→</button></div><span>{connection?.workspace.canonical_path??'Local workspace'}</span><button class="command-trigger" aria-haspopup="dialog" aria-label="Search commands" aria-keyshortcuts="Meta+K Control+K" onclick={openCommands}><span>Search commands</span><small>⌘ / Ctrl K</small></button><button disabled={!connection||guestOpen} onclick={()=>copy(window.location.hash)}>Copy view link</button><span class="chip">{connection?`${connection.workspace.worker_budget} CPU slots`:'Rust engine'}</span></header><main id="workbench-main" tabindex="-1">
{#if guestOpen}<GuestPlay onClose={()=>guestOpen=false}/>{:else}{#if !connection}<div class="welcome"><p class="eyebrow">LOCAL FIRST / AGENT READY</p><h1>Your experiments,<br/>one shared workspace.</h1><p class="lead">Run simulations, inspect every original choice, and compare results.<br/>Use Kiln directly or coordinate it from your terminal agent.</p><section class="panel workspace-picker"><h2>Open or create a workspace</h2><form onsubmit={(event)=>{event.preventDefault();void connect();}}><label>Workspace directory<input bind:value={workspace} placeholder="/Users/you/Kiln/project" required/></label><label>Existing card database · optional if service is already running<input bind:value={dbPath} placeholder="/path/to/carddb.bin"/></label><p class="muted">A new directory creates a private workspace. Card data is loaded by the independent engine service.</p>{#if error}<div class="notice error" role="alert">{error}</div>{/if}<button class="primary" disabled={connecting||!nativeAvailable()} type="submit">{connecting?'Connecting to the service…':'Open workspace →'}</button>{#if !nativeAvailable()}<p class="warning">Open the Kiln desktop app to connect to local workspaces.</p>{/if}</form></section><div class="welcome-features"><article><strong>Detailed original logs</strong><p>Saved events and choices, exact seeds and faithful replays.</p></article><article><strong>Statistics with context</strong><p>Sample sizes, intervals, capped games and paired comparisons.</p></article><article><strong>Your existing agent account</strong><p>Claude Code or Codex coordinates local Rust work through MCP.</p></article></div></div>
{:else}
{#if disconnected}<div class="notice error" role="alert">Service disconnected. Saved views may be stale. {listError} <button onclick={connect}>Reconnect</button></div>{:else if error||listError}<div class="notice error" role="alert">{error||listError}<button onclick={()=>error?connect():load(history[position])}>Retry</button></div>{/if}
{#if notice}<p class="notice" role="status">{notice}</p>{/if}
{#if routeLoading}<section class="panel" role="status">Opening saved view…</section>{:else if routeError}<section class="notice error" role="alert">{routeError}<button onclick={()=>void applyRoute(currentViewRoute(),router!.entry)}>Retry view</button><button onclick={()=>navigate('runs')}>Open runs</button></section>{:else}{#key routeVersion}{#if selected}{#key selected.run_id}<RunDetail workspaceId={connection.workspace.workspace_id} directory={connection.workspace.canonical_path} initial={selected} initialGame={initialGame} onBack={()=>router?.backOr(pageRoute('runs'))} onChanged={()=>void load(history[position])}/>{/key}
{:else if page==='new'}<ExperimentBuilder directory={connection.workspace.canonical_path} workerBudget={connection.workspace.worker_budget} initialSpec={specDraft} initialDeck={deckDraft?.text??''} onSubmitted={submitted}/>
{:else if page==='decks'}<DeckLibrary workspaceId={connection.workspace.workspace_id} directory={connection.workspace.canonical_path} onUse={useDeck}/>
{:else if page==='tools'}<Tools workspaceId={connection.workspace.workspace_id} workspacePath={connection.workspace.canonical_path} onExperiment={text=>{specDraft=text;deckDraft=null;prefillPending=true;router?.go(pageRoute('new'));}}/>
{:else if page==='play'}<Play workspaceId={connection.workspace.workspace_id}/>
{:else if page==='agents'}<div class="page-title"><div><p class="eyebrow">CONNECTED WORKFLOWS</p><h1>Bring your terminal agent.</h1><p>One Rust service. The same jobs, logs and controls from every client.</p></div></div><section class="panel"><h2>Subscription or API account stays in your agent</h2><p>Use the official Claude Code or Codex terminal client with your existing account. Kiln does not request an API key, inspect your subscription, or switch billing routes.</p><p>Managed simulations run local Rust pilots. Your agent supplies reasoning and tool calls through MCP. Agent account limits and billing are shown by the vendor client.</p><h3>Managed MCP server configuration</h3><p>Use this absolute-path configuration in a client that accepts MCP server JSON. The selected card database is included for independent autostart.</p><pre class="code">{JSON.stringify(connection.agent_configuration,null,2)}</pre><button onclick={()=>copy(JSON.stringify(connection!.agent_configuration,null,2))}>Copy MCP configuration</button><h3>Generate registration details</h3><p>Run this argument array with your installed engine binary and selected workspace:</p><pre class="code">{JSON.stringify(['kiln','mcp','setup','--managed','--workdir',connection.workspace.canonical_path],null,2)}</pre><button onclick={()=>copy(JSON.stringify(['kiln','mcp','setup','--managed','--workdir',connection!.workspace.canonical_path]))}>Copy argument array</button><h3>Coordination prompt</h3><pre class="code">Use the Kiln MCP tools for this workspace: {connection.workspace.canonical_path}.
Validate the experiment and show coverage/validity findings. Submit once with a stable idempotency key, monitor progress, and inspect saved reports and original logs. Keep model billing in your existing terminal client. Never add a paid API pilot or silently switch accounts.</pre><button onclick={()=>copy(`Use Kiln MCP for workspace ${connection!.workspace.canonical_path}. Validate inputs, submit once with a stable idempotency key, monitor progress, and inspect saved reports and original logs. Use local pilots; never add a paid API pilot or switch billing accounts.`)}>Copy coordination prompt</button><p class="muted">Service connectivity does not verify subscription entitlement. Kiln cannot display a trustworthy subscription quota.</p></section>
{:else if page==='settings'}<section class="panel"><h2>Open a saved view</h2><p>Paste an internal Kiln view link. Links identify their workspace; private play views always reopen concealed.</p><form onsubmit={(event)=>{event.preventDefault();openViewLink();}}><label>View link<input bind:value={viewLink} placeholder="#/runs/…?w=…" maxlength="8192" required/></label><button disabled={!viewLink.trim()}>Open view link</button></form>{#if linkError}<p class="notice error" role="alert">{linkError}</p>{/if}</section><div class="page-title"><div><p class="eyebrow">LOCAL ENGINE</p><h1>Workspace settings</h1></div></div><section class="panel"><h2>Change workspace</h2><label>Directory<input bind:value={workspace}/></label><label>Card database<input bind:value={dbPath}/></label><button disabled={connecting} onclick={connect}>{connecting?'Connecting…':'Open workspace'}</button><h3>Current service</h3><dl><dt>Workspace</dt><dd>{connection.workspace.workspace_id}</dd><dt>Service epoch</dt><dd>{connection.service.service_epoch}</dd><dt>Engine build</dt><dd><code>{connection.service.service_build}</code></dd><dt>Transport</dt><dd>{connection.service.protocol}</dd></dl><details><summary>Advertised capabilities</summary><pre>{JSON.stringify(connection.hello.capabilities,null,2)}</pre></details><p class="muted">The GUI owns this connection. Simulation jobs belong to the independent service and continue when this window closes.</p></section>
{:else}<div class="page-title"><div><p class="eyebrow">EXPERIMENTS / RUN QUEUE</p><h1>Make every run count.</h1><p>Compare outcomes, follow progress and inspect the original evidence.</p></div><button class="primary" onclick={()=>navigate('new')}>New experiment +</button></div><section class="metrics"><article><span>Jobs on this page</span><strong>{jobs?.jobs.length??'—'}</strong><small>Durable workspace registry</small></article><article><span>Active on this page</span><strong>{busyJobs.length}</strong><small>Shared worker budget · no hidden pools</small></article><article><span>Engine</span><strong>{connection.hello.identity?.engine_version??'Connected'}</strong><small>{connection.hello.identity?.card_db_hash??'Identity unavailable'}</small></article><article><span>Model route</span><strong>Local / external</strong><small>Account and quota stay in your agent</small></article></section><section class="panel"><div class="section-heading"><h2>Runs</h2><div class="toolbar"><label>State<select bind:value={stateFilter} onchange={filter}><option value="">All states</option>{#each ['queued','running','pause_requested','paused','complete','cancelled','failed','interrupted'] as state}<option value={state}>{state.replaceAll('_',' ')}</option>{/each}</select></label><button class="refresh-button" disabled={loading} aria-busy={loading} onclick={()=>load(history[position])}>Refresh</button></div></div><div class="table-scroll"><table><thead><tr><th>Experiment</th><th>State</th><th>Committed</th><th>Workers</th><th>Logs</th><th>Report</th><th>Open</th></tr></thead><tbody>{#each jobs?.jobs??[] as job (job.run_id)}<tr><td><strong>{job.name}</strong><small class="block mono">{short(job.run_id)}</small></td><td><span class="badge state-{job.state}">{job.state.replaceAll('_',' ')}</span></td><td>{job.committed_games} / {job.planned_games}</td><td>{job.profile.worker_slots}</td><td>{job.profile.retention}</td><td>{job.report_status}</td><td><button class="text-button" onclick={()=>router?.go(runRoute(job.run_id))}>Inspect →</button></td></tr>{/each}</tbody></table></div>{#if jobs&&!jobs.jobs.length}<div class="empty"><h3>No runs here yet.</h3><p>Start an experiment directly, or ask your terminal agent to submit one.</p><button class="primary" onclick={()=>navigate('new')}>Create an experiment</button></div>{/if}<div class="pagination"><button disabled={position===0||loading} onclick={()=>paginate(false)}>Previous</button><span>Page {position+1}</span><button disabled={!jobs?.next_cursor||loading} onclick={()=>paginate(true)}>Next</button></div></section>{/if}{/key}{/if}
{/if}
{/if}
</main><footer class="app-footer"><span>Original evidence · exact counts · local Rust execution</span><span>{connection?'Owner workspace view':'No model credentials required'}</span></footer></div></div>

{#if commandMenu}<CommandMenu {commands} returnFocus={commandReturnFocus} onClose={()=>commandMenu=false}/>{/if}
