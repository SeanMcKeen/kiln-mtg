<script lang="ts">
  import { tick } from 'svelte';
  import { game, log } from './fixtures';
  let { kind, count, onLatency }: { kind: 'games' | 'logs'; count: number; onLatency: (start: number, kind: 'games' | 'logs') => void } = $props();
  const rowHeight = 36;
  // Segmented scrolling avoids browser layout-height clamps at 1M rows.
  const windowRows = 10_000;
  let base = $state(0), top = $state(0), height = $state(480), selected = $state(0);
  let viewport: HTMLDivElement;
  let jumpVersion = 0;
  const first = $derived(Math.max(base, base + Math.floor(top / rowHeight) - 8));
  const last = $derived(Math.min(count, base + windowRows, first + Math.ceil(height / rowHeight) + 17));
  const visible = $derived(Array.from({ length: Math.max(0, last - first) }, (_, i) => first + i));
  function move(event: KeyboardEvent) {
    const moves: Partial<Record<string, number>> = { ArrowDown: selected + 1, ArrowUp: selected - 1, PageDown: selected + Math.floor(height / rowHeight),
      PageUp: selected - Math.floor(height / rowHeight), Home: 0, End: count - 1 };
    const next = moves[event.key];
    if (next === undefined || event.altKey || event.ctrlKey || event.metaKey) return;
    const start = performance.now(); event.preventDefault(); selected = Math.max(0, Math.min(count - 1, next));
    if (selected < base || selected >= base + windowRows) jump(selected);
    else if ((selected - base) * rowHeight < top || (selected - base + 1) * rowHeight > top + height) viewport.scrollTop = (selected - base) * rowHeight;
    onLatency(start, kind);
  }
  export async function jump(index: number) {
    const version = ++jumpVersion;
    selected = Math.max(0, Math.min(count - 1, index));
    base = Math.floor(selected / windowRows) * windowRows;
    top = (selected - base) * rowHeight;
    // Wait for the new window's scroll height before assigning the offset.
    await tick();
    if (version !== jumpVersion || !viewport.isConnected) return;
    viewport.scrollTop = top;
    top = viewport.scrollTop;
  }
  export function transition() {
    return jump(selected >= count / 2 ? 0 : count - 1);
  }
</script>
<p class="table-help" id="table-help">Arrow keys select. Page Up/Down and Home/End navigate the fixture. Only visible rows are mounted.</p>
<div class="table-header" aria-hidden="true">
  {#if kind === 'games'}<span>Game</span><span>Configuration</span><span>Outcome</span><span>Winner</span><span>Turns</span><span>Seed (exact)</span>
  {:else}<span>Event</span><span>Turn</span><span>Kind</span><span class="wide">Recorded detail</span><span>Rule</span>{/if}
</div>
<div class="virtual-table" bind:this={viewport} bind:clientHeight={height} onscroll={() => top = viewport.scrollTop}
  role="grid" aria-label={kind === 'games' ? 'Synthetic game results' : 'Synthetic detailed logs'} aria-rowcount={count}
  aria-colcount={kind === 'games' ? 6 : 5} aria-activedescendant={visible.includes(selected) ? `fixture-${kind}-${selected}` : undefined} aria-describedby="table-help" tabindex="0" onkeydown={move}>
  <div class="virtual-space" style:height={`${Math.min(windowRows, count - base) * rowHeight}px`}>
    <div class="virtual-rows" style:transform={`translateY(${(first - base) * rowHeight}px)`}>
      {#each visible as index (index)}
        <div class:selected={selected === index} class="data-row" id={`fixture-${kind}-${index}`} role="row" aria-rowindex={index + 1} aria-selected={selected === index}>
          {#if kind === 'games'}{@const row = game(index)}
            <span role="gridcell" class="mono">{row.index}</span><span role="gridcell">{row.configuration}</span><span role="gridcell"><span class:cap={row.outcome === 'Capped'} class="outcome">{row.outcome}</span></span><span role="gridcell">{row.winner}</span><span role="gridcell" class="mono">{row.turns}</span><span role="gridcell" class="mono exact">{row.seed}</span>
          {:else}{@const row = log(index)}
            <span role="gridcell" class="mono">{row.index}</span><span role="gridcell" class="mono">{row.turn}</span><span role="gridcell">{row.kind}</span><span role="gridcell" class="wide">{row.text}</span><span role="gridcell" class="mono">{row.rule}</span>
          {/if}
        </div>
      {/each}
    </div>
  </div>
</div>
<div class="table-footer"><span>{count.toLocaleString()} synthetic rows · window {base.toLocaleString()}–{Math.min(count - 1, base + windowRows - 1).toLocaleString()}</span><span>{visible.length} mounted · row {selected.toLocaleString()} selected</span></div>
<div class="window-controls"><button disabled={base===0} onclick={()=>jump(base-windowRows)}>Previous window</button><button disabled={base+windowRows>=count} onclick={()=>jump(base+windowRows)}>Next window</button></div>
