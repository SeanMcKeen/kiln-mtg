<script lang="ts">
  import { tick } from 'svelte';
  import { boardObject, colors, sizes } from './fixtures';
  let { onLatency }: { onLatency: (start: number) => void } = $props();
  let top = $state(0), height = $state(480), width = $state(960), seat = $state('all');
  let selected = $state(0);
  let viewport: HTMLDivElement;
  let jumpVersion = 0;
  const columns = $derived(Math.max(2, Math.floor((width - 24) / 150)));
  const count = $derived(seat === 'all' ? sizes.objects : sizes.objects / 4);
  const rows = $derived(Math.ceil(count / columns));
  const first = $derived(Math.max(0, Math.floor(top / 180) - 2));
  const last = $derived(Math.min(rows, first + Math.ceil(height / 180) + 5));
  const visibleRows = $derived(Array.from({length: Math.max(0, last-first)}, (_, i) => first+i));
  const selectedMounted = $derived(selected >= first*columns && selected < Math.min(count,last*columns));
  const mounted = $derived(Math.max(0,Math.min(count,last*columns)-first*columns));
  export async function jump(index: number) {
    const version = ++jumpVersion;
    selected = Math.max(0, Math.min(count-1,index));
    await tick();
    if (version !== jumpVersion || !viewport.isConnected) return;
    const rowTop = Math.floor(selected/columns)*180;
    if (rowTop < top) viewport.scrollTop = rowTop;
    else if (rowTop+180 > top+height-24) viewport.scrollTop = rowTop+180-height+24;
    top = viewport.scrollTop;
  }
  export function transition() {
    return jump(selected >= count / 2 ? 0 : count - 1);
  }
  function move(event: KeyboardEvent) {
    if (event.altKey || event.metaKey || (event.ctrlKey && event.key !== 'Home' && event.key !== 'End')) return;
    const rowStart = Math.floor(selected/columns)*columns;
    const page = Math.max(1,Math.floor((height-24)/180))*columns;
    const moves: Partial<Record<string, number>> = {
      ArrowRight:selected+1, ArrowLeft:selected-1, ArrowDown:selected+columns, ArrowUp:selected-columns,
      PageDown:selected+page, PageUp:selected-page,
      Home:event.ctrlKey?0:rowStart, End:event.ctrlKey?count-1:Math.min(count-1,rowStart+columns-1),
    };
    const next = moves[event.key];
    if (next === undefined) return;
    const start = performance.now();
    event.preventDefault();
    void jump(next);
    onLatency(start);
  }
  function changeSeat() {
    ++jumpVersion;
    selected=0; top=0;
    viewport.scrollTop=0;
  }
</script>
<div class="panel-heading"><div><h2>Board fixture</h2><p>Owner-analysis layout · 1,000 synthetic objects · no live game</p></div><label>Controller <select bind:value={seat} onchange={changeSeat}><option value="all">All seats</option>{#each [0,1,2,3] as n}<option value={n.toString()}>Seat {n+1}</option>{/each}</select></label></div>
<p class="table-help" id="board-help">Arrow keys select an object. Page Up/Down move a page; Home/End move within a row; Control + Home/End move to the first/last object. Selection has no game effect.</p>
<div class="board" bind:this={viewport} bind:clientWidth={width} bind:clientHeight={height} onscroll={()=>top=viewport.scrollTop}
  role="grid" aria-label="Synthetic board objects" aria-rowcount={rows} aria-colcount={columns} aria-describedby="board-help"
  aria-activedescendant={selectedMounted?`board-object-${selected}`:undefined} tabindex="0" onkeydown={move}>
  <div style:height={`${rows*180}px`} class="virtual-space">
    <div class="board-cards" style:transform={`translateY(${first*180}px)`}>
      {#each visibleRows as row (row)}
        <div class="board-row" role="row" aria-rowindex={row+1} style:grid-template-columns={`repeat(${columns},1fr)`}>
          {#each Array.from({length:Math.min(columns,count-row*columns)},(_,i)=>row*columns+i) as index (index)}
            {@const card=boardObject(seat==='all'?index:index*4+Number(seat))}
            <div class="fixture-card" class:tapped={card.tapped} class:selected={selected===index} style:border-top-color={colors[card.controller]}
              role="gridcell" id={`board-object-${index}`} aria-colindex={index%columns+1} aria-selected={selected===index}>
              <span class="card-seat">Seat {card.controller+1}</span><h3>{card.name}</h3><div class="card-art" aria-hidden="true">◇</div><p>{card.token?'Token creature':'Creature'} · {card.tapped?'Tapped':'Untapped'}</p><strong>{card.power}/{card.toughness}</strong>
            </div>
          {/each}
        </div>
      {/each}
    </div>
  </div>
</div>
<div class="table-footer"><span>{count.toLocaleString()} matching objects</span><span>{mounted} mounted · object {selected+1} selected · no card images fetched</span></div>
