<script lang="ts">
  import { chart, colors, sizes } from './fixtures';
  let { onLatency }: { onLatency: (start: number) => void } = $props();
  let muted = $state<number[]>([]);
  export function toggle(index = 0) {
    muted = muted.includes(index) ? muted.filter((v)=>v!==index) : [...muted,index];
  }
  function interact(index: number) {
    const start = performance.now(); toggle(index); onLatency(start);
  }
  function points(index: number) { return chart(index).map((p) => `${42 + p.x * 23},${254 - p.y * 2.5}`).join(' '); }
</script>
<div class="chart-panel">
  <div class="panel-heading"><div><h2>Distribution fixture</h2><p>24 synthetic series · counts only · no estimate of pilot strength</p></div><span class="chip">Shared integer bins</span></div>
  <svg viewBox="0 0 800 300" role="img" aria-label="Twenty-four synthetic count distributions, sharing bins zero to thirty-one">
    {#each [0, 20, 40, 60, 80] as n}<line x1="42" x2="780" y1={254 - n * 2.5} y2={254 - n * 2.5} class="chart-grid"/><text x="8" y={258 - n * 2.5}>{n}</text>{/each}
    {#each Array.from({length:sizes.series},(_,i)=>i) as index}<polyline points={points(index)} fill="none" stroke={colors[index % colors.length]} stroke-width="1.5" opacity={muted.includes(index) ? .05 : .65}/>{/each}
    {#each [0,4,8,12,16,20,24,28,31] as bin}<text x={42 + bin * 23} y="282" text-anchor="middle">{bin}</text>{/each}
  </svg>
  <div class="legend" aria-label="Series visibility">{#each Array.from({length:sizes.series},(_,i)=>i) as index}<button class:muted={muted.includes(index)} aria-pressed={!muted.includes(index)} onclick={() => interact(index)}><i style:background={colors[index % colors.length]}></i>Series {index+1}</button>{/each}</div>
</div>
