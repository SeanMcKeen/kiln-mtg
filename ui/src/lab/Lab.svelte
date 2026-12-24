<script lang="ts">
  import { onDestroy, onMount, tick } from 'svelte';
  import VirtualTable from './VirtualTable.svelte';
  import Charts from './Charts.svelte';
  import Board from './Board.svelte';
  import { sizes, type Case } from './fixtures';
  import { append, download, inputToPaint, percentile, report, type Action, type Sample } from './measurements';
  let active = $state<Case>('games'), samples = $state<Sample[]>([]), measuring = $state(false);
  let table = $state<{ transition: () => Promise<void> } | undefined>();
  let board = $state<{ transition: () => Promise<void> } | undefined>();
  let charts = $state<{ toggle: (index?: number) => void } | undefined>();
  let hardware = $state(''), os = $state(''), build = $state('unknown'), warm = $state('unknown'), accessibility = $state('not evaluated');
  let measurementVersion = 0;
  const cases: {id:Case;label:string;count:string}[] = [{id:'games',label:'Game table',count:'1M rows'},{id:'logs',label:'Detailed logs',count:'100k rows'},{id:'charts',label:'Report series',count:'24 series'},{id:'board',label:'Card table',count:'1k objects'}];
  const actionFor = (kind: Case): Action => kind === 'charts' ? 'chart-toggle' : kind === 'board' ? 'board-jump' : 'table-jump';
  const activeSamples = $derived(samples.filter((s)=>s.case===active && s.action===actionFor(active)));
  const p95 = $derived(percentile(activeSamples.map((s)=>s.milliseconds),.95));
  onDestroy(() => { ++measurementVersion; });
  onMount(() => {
    if (location.hash !== '#benchmark') return;
    const native = (window as unknown as { __TAURI__?: {core:{invoke:<T>(name:string,args?:Record<string,unknown>)=>Promise<T>}} }).__TAURI__;
    if (!native) return;
    void (async () => {
      const startup = await native.core.invoke<{startup_ms:number;build:string}>('bench_ready');
      for (const item of cases) {
        switchCase(item.id); await tick();
        await new Promise<void>((resolve)=>requestAnimationFrame(()=>resolve()));
        for (let i=0;i<25;i++) await capture();
        const selected = samples.filter((sample)=>sample.case===item.id && sample.action===actionFor(item.id));
        if (selected.length !== 25) throw new Error(`Invalid foreground sample count for ${item.id}: ${selected.length}`);
      }
      const measured = cases.flatMap((item)=>samples.filter((sample)=>sample.case===item.id).slice(5));
      const result = {...report(measured,{hardware:'Recorded by native runner',os:navigator.userAgent,build:startup.build,warm:'warm',accessibility:'Semantic markup and keyboard controls; screen reader evaluation pending'}),
        native_startup_ms:startup.startup_ms, native_host:true, warmup_samples_per_case:5};
      await native.core.invoke('bench_complete',{report:result});
    })().catch(async(error:unknown)=> {
      await native.core.invoke('bench_complete',{report:{format:'kiln-ui-measurement/2',error:String(error),gate:'failed'}});
    });
  });
  function switchCase(next: Case) { ++measurementVersion; active=next; }
  async function record(kind: Case, action: Action, start: number, run: () => void | Promise<void> = () => {}) {
    const version = ++measurementVersion;
    const value = await inputToPaint(run,start);
    if (version !== measurementVersion || active !== kind || value === null) return;
    samples=append(samples,{case:kind,action,milliseconds:value,at:new Date().toISOString()});
  }
  function latency(start: number, kind: 'games' | 'logs') { void record(kind,'table-keyboard',start); }
  async function capture() {
    if (measuring) return;
    const kind=active, start=performance.now();
    const tableAtStart=table, boardAtStart=board, chartsAtStart=charts;
    if ((kind==='games'||kind==='logs') && !tableAtStart || kind==='board' && !boardAtStart || kind==='charts' && !chartsAtStart) return;
    measuring=true;
    try {
      await record(kind,actionFor(kind),start,()=>{
        if (kind==='charts') { chartsAtStart!.toggle(); return; }
        if (kind==='board') return boardAtStart!.transition();
        return tableAtStart!.transition();
      });
    } finally { measuring=false; }
  }
</script>
<svelte:head><meta name="description" content="Kiln interface measurement prototype with synthetic fixtures. No service or model calls."/></svelte:head>
<div class="lab-shell">
  <aside><a class="brand" href="#main"><span class="brand-mark">K</span><span>Kiln<small>INTERFACE LAB</small></span></a><p class="nav-label">Measurement fixtures</p><nav aria-label="Fixture navigation">{#each cases as item}<button class:active={active===item.id} aria-current={active===item.id?'page':undefined} onclick={()=>switchCase(item.id)}><span>{item.label}</span><small>{item.count}</small></button>{/each}</nav><div class="sidebar-note"><span class="status-dot"></span><strong>Synthetic data only</strong><p>No workspace connection.<br/>No model or API calls.</p></div></aside>
  <div class="main-shell"><header><span>Workbench / <strong>Toolkit measurement</strong></span><span class="chip">W00b · gate pending</span></header><main id="main">
    <div class="page-heading"><div><p class="eyebrow">FOUNDATION / UI PROTOTYPE</p><h1>Make large runs readable.</h1><p>Explore the same log, game, chart and board workloads before choosing the desktop implementation.</p></div><button class="primary" onclick={()=>download(samples,{hardware,os,build,warm,accessibility})}>Export observations</button></div>
    <div class="lab-notice"><strong>Prototype, not a running simulation.</strong> All records below are deterministic fixtures. Native startup, RSS, accessibility and engine overhead still need separate measurements.</div>
    <section class="metrics" aria-label="Fixture measurements"><article><span>Logical workload</span><strong>{cases.find((c)=>c.id===active)?.count}</strong><small>Generated only for the visible window</small></article><article><span>Handler → frame p95</span><strong>{p95===null?'—':`${p95.toFixed(1)} ms`}</strong><small>{activeSamples.length} {actionFor(active)} samples · at least 20 required</small></article><article><span>Native frontend RSS</span><strong>Not recorded</strong><small>Measure the host process separately</small></article><article><span>Decision</span><strong>Pending</strong><small>Release builds + egui comparison required</small></article></section>
    <section class="workload panel"><div class="workload-heading"><div><h2>{cases.find((c)=>c.id===active)?.label}</h2><p>Bounded presentation · exact integer text · keyboard navigation</p></div><button disabled={measuring} onclick={capture}>{measuring?'Recording…':'Capture transition'}</button></div>
      {#if active==='games'||active==='logs'}{#key active}<VirtualTable kind={active} count={active==='games'?sizes.games:sizes.logs} onLatency={latency} bind:this={table}/>{/key}{:else if active==='charts'}<Charts bind:this={charts} onLatency={(start)=>{void record('charts','chart-toggle',start);}}/>{:else}<Board bind:this={board} onLatency={(start)=>{void record('board','board-keyboard',start);}}/>{/if}
    </section>
    <details class="panel recording"><summary>Observation metadata <span>Required for comparable measurements</span></summary><div class="metadata"><label>Reference hardware<input bind:value={hardware} placeholder="Machine / CPU / memory"/></label><label>OS and webview<input bind:value={os} placeholder="OS version / webview version"/></label><label>Build<select bind:value={build}><option value="unknown">Not recorded</option><option value="release">Release</option><option value="development">Development</option></select></label><label>Startup state<select bind:value={warm}><option value="unknown">Not recorded</option><option value="cold">Cold</option><option value="warm">Warm</option></select></label><label class="full">Keyboard / screen reader observations<textarea bind:value={accessibility} rows="2"></textarea></label></div></details>
  </main><footer>Local measurement prototype · generated protocol types remain the source for future live screens</footer></div>
</div>
