<script lang="ts">
  import type {ChartView,GamesListParams,EngineIdentity} from '../../lib/protocol/workspace';
  import {percent,saveJson,saveText,message} from '../api';
  import {chartPackage,chartCsv,chartSvg} from '../chart-export';
  let exportError=$state('');
  function exportChart(format:'json'|'csv'|'svg'){exportError='';try{const name=`${chart.chart_id}-${chart.config_id}-r${chart.revision}`;if(format==='json')saveJson(name+'.json',chartPackage(chart,identity));else saveText(name+'.'+format,format==='csv'?chartCsv(chart,identity):chartSvg(chart,identity),format==='csv'?'text/csv;charset=utf-8':'image/svg+xml;charset=utf-8');}catch(cause){exportError=message(cause);}}
  let {chart,identity,onFilter}:{chart:ChartView;identity:EngineIdentity;onFilter:(filters:GamesListParams)=>void}=$props();
  const maximum=$derived(Math.max(1,...chart.points.map(point=>Number(point.count))));
  const signed=$derived(chart.chart_id==='paired_delta');
  const ratio=$derived(signed||chart.unit.includes('fraction')||chart.unit.includes('probability')||chart.unit.includes('share'));
  function formatted(value:number|null|undefined){return value==null?'—':signed?`${value>=0?'+':''}${(value*100).toFixed(1)} pp`:percent(value);}
  function position(value:number){return signed?(value+1)*50:value*100;}
</script>
<section class="panel"><div class="section-heading"><div><h2>{chart.chart_id.replaceAll('_',' ')}</h2><p class="muted">{chart.completeness} · n={chart.sample_count} · {chart.unit}</p></div><span class="badge">{chart.availability.replaceAll('_',' ')}</span></div>
<div class="toolbar" aria-label="Export displayed chart"><button onclick={()=>exportChart('json')}>Export chart JSON</button><button onclick={()=>exportChart('csv')}>Export chart CSV</button><button onclick={()=>exportChart('svg')} disabled={chart.points.length>2000}>Export chart SVG</button></div>{#if exportError}<p class="notice error" role="alert">{exportError}</p>{/if}
{#if chart.availability==='available'}
<div class="bar-chart" role="img" aria-label={`${chart.chart_id.replaceAll('_',' ')}. Exact values and confidence intervals are in the table below.`}>
{#each chart.points as point}<div class="bar-row"><span>{point.series} {point.label}</span><div class="bar-track" class:signed><span style:margin-left={`${signed?Math.min(50,position(point.fraction??0)):0}%`} style:width={`${signed?Math.abs(point.fraction??0)*50:ratio?Math.min(100,Math.max(0,(point.fraction??0)*100)):Number(point.count)/maximum*100}%`}></span>{#if ratio&&point.ci95}<i class="interval" style:left={`${Math.max(0,position(point.ci95[0]))}%`} style:width={`${Math.max(0,position(point.ci95[1])-position(point.ci95[0]))}%`}></i>{/if}</div><strong>{ratio?formatted(point.fraction):point.count}</strong></div>{/each}</div>
<details><summary>Values, sample sizes and intervals</summary><div class="table-scroll"><table><thead><tr><th>Series / bin</th><th>Count</th><th>Denominator</th><th>Estimate</th><th>95% interval</th><th>Excluded</th><th>Games</th></tr></thead><tbody>{#each chart.points as point}<tr><td>{point.series} {point.label}</td><td>{point.count}</td><td>{point.denominator??'—'}</td><td>{formatted(point.fraction)}</td><td>{point.ci95?`${formatted(point.ci95[0])} – ${formatted(point.ci95[1])}`:'—'}</td><td>{point.excluded??'—'}</td><td>{#if point.games_filter}<button class="text-button" onclick={()=>point.games_filter&&onFilter(point.games_filter)}>View contributing games</button>{:else}—{/if}</td></tr>{/each}</tbody></table></div></details>
{:else}<p>{chart.report_error?.message??'This chart is not available under the recorded settings.'}</p>{/if}
{#if signed}{#each chart.points as point}{#if point.ci95&&point.ci95[0]<=0&&point.ci95[1]>=0}<p class="notice">{point.series} {point.label}: unresolved at this sample size; the paired interval includes zero.</p>{/if}{/each}{/if}<p class="muted">{chart.method}</p>{#each chart.warnings as warning}<p class="warning">{warning}</p>{/each}</section>
