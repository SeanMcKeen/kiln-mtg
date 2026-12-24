import type {ChartView,EngineIdentity} from '../lib/protocol/workspace';

export function chartPackage(chart:ChartView,identity:EngineIdentity){
  return {format:'kiln-chart-export/1',scope:'workspace_owner',filters:{run_id:chart.run_id,config_id:chart.config_id,viewer:chart.viewer,outcomes:[]},identity,chart};
}
function xml(value:unknown){return String(value).replace(/[\uD800-\uDFFF\uFFFE\uFFFF]/gu,'�').replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/g,'�').replace(/&/g,'&amp;').replace(/</g,'&lt;').replace(/>/g,'&gt;').replace(/"/g,'&quot;').replace(/'/g,'&apos;');}
function csv(value:unknown){const text=value==null?'':typeof value==='object'?JSON.stringify(value):String(value);return '"'+(typeof value==='string'&&/^[\s]*[=+\-@]/.test(text)?"'"+text:text).replace(/"/g,'""')+'"';}
export function chartCsv(chart:ChartView,identity:EngineIdentity):string {
  const headers=['format','query_filters','report_cancel_requested','report_error','chart_id','run_id','config_id','viewer','revision','completeness','availability','unit','method','sample_count','run_committed_games','run_planned_games','failed_attempts_run','engine_version','build_hash','card_db_hash','pool_hash','warnings','series','label','count','denominator','estimate','ci95_lower','ci95_upper','excluded','games_filter'];
  const common=['kiln-chart-export/1',chartPackage(chart,identity).filters,chart.report_cancel_requested,chart.report_error,chart.chart_id,chart.run_id,chart.config_id,chart.viewer,chart.revision,chart.completeness,chart.availability,chart.unit,chart.method,chart.sample_count,chart.run_committed_games,chart.run_planned_games,chart.failed_attempts_run,identity.engine_version,identity.build_hash,identity.card_db_hash,identity.pool_hash,chart.warnings];
  // A metadata-only row preserves unavailable/empty chart provenance.
  const rows=chart.points.length?chart.points.map(point=>[...common,point.series,point.label,point.count,point.denominator,point.fraction,point.ci95?.[0],point.ci95?.[1],point.excluded,point.games_filter]):[[...common,...Array(9).fill(null)]];
  return [headers,...rows].map(row=>row.map(csv).join(',')).join('\r\n')+'\r\n';
}
function lines(value:string,width=108):string[]{
  const result:string[]=[];
  for(const paragraph of value.split(/\r?\n/)){let line='';for(const word of paragraph.split(/\s+/)){if(line.length+word.length+1>width&&line){result.push(line);line='';}for(let i=0;i<word.length;i+=width){const part=word.slice(i,i+width);if(i){result.push(line);line='';}line+=(line?' ':'')+part;}}result.push(line);}
  return result;
}
export function chartSvg(chart:ChartView,identity:EngineIdentity):string {
  if(chart.points.length>2000)throw new Error('SVG export supports at most 2,000 marks. Export exact JSON or CSV for this chart.');
  const signed=chart.chart_id==='paired_delta',ratio=signed||/fraction|probability|share/.test(chart.unit);
  const left=300,plot=550,right=1050,rowHeight=52,top=110;
  const maximumCount=chart.points.reduce((maximum,point)=>BigInt(point.count)>maximum?BigInt(point.count):maximum,0n);
  const maximum=Math.max(1,Number(maximumCount));
  const at=(value:number)=>left+Math.max(0,Math.min(1,signed?(value+1)/2:value))*plot;
  const display=(value:number|null)=>value===null?'not estimated':signed?`${value>=0?'+':''}${(value*100).toFixed(1)} pp`:`${(value*100).toFixed(1)}%`;
  const footnotes=[`Scope: workspace owner; ${chart.completeness}; ${chart.availability}. Sample n=${chart.sample_count}; units: ${chart.unit}.`,
    `Run ${chart.run_id}; configuration ${chart.config_id}; revision ${chart.revision}.`,
    `Committed ${chart.run_committed_games}/${chart.run_planned_games}; failed attempts ${chart.failed_attempts_run}.`,
    `Method: ${chart.method}`,`Engine ${identity.engine_version}; build ${identity.build_hash}.`,
    `Card data ${identity.card_db_hash}; pool ${identity.pool_hash}.`,
    'Scope: selected configuration, all outcomes. Per-point contributing-game filters and exact values are in embedded metadata.',
    ...chart.warnings.map(warning=>'Warning: '+warning),...(signed?chart.points.filter(point=>point.ci95&&point.ci95[0]<=0&&point.ci95[1]>=0).map(point=>`${point.series} ${point.label}: unresolved; the paired interval includes zero.`):[]),...(chart.report_error?['Error: '+chart.report_error.message]:[])].flatMap(value=>lines(value));
  const footerY=top+Math.max(1,chart.points.length)*rowHeight+44,height=footerY+footnotes.length*18+24;
  const text=(x:number,y:number,value:unknown,attributes='')=>`<text x="${x}" y="${y}" ${attributes}>${xml(value)}</text>`;
  const body=[text(24,36,chart.chart_id.replaceAll('_',' '),'font-size="24" font-weight="700"'),text(24,65,`${chart.unit} · n=${chart.sample_count} · ${chart.completeness}`),`<line x1="${left}" y1="88" x2="${left+plot}" y2="88" stroke="#64748b"/>`,text(left,82,signed?'−100 pp':ratio?'0%':'0'),text(left+plot,82,signed?'+100 pp':ratio?'100%':maximumCount.toString(),'text-anchor="end"')];
  if(signed)body.push(`<line x1="${at(0)}" x2="${at(0)}" y1="90" y2="${footerY-25}" stroke="#64748b" stroke-dasharray="3 3"/>`);
  if(!chart.points.length)body.push(text(24,top+20,chart.availability==='available'?'No points recorded.':'Chart unavailable under the recorded settings.'));
  chart.points.forEach((point,index)=>{
    const y=top+index*rowHeight,estimate=point.fraction??null;
    const label=`${point.series} ${point.label}`.trim();
    body.push(`<g><title>${xml(label)}; count ${xml(point.count)}; denominator ${xml(point.denominator??'not recorded')}; estimate ${xml(estimate)}; CI ${xml(point.ci95?.join(' to ')??'not recorded')}; excluded ${xml(point.excluded??'not recorded')}</title>`,text(24,y+15,label.length>33?[...label].slice(0,32).join('')+'…':label));
    const start=signed?Math.min(at(0),at(estimate??0)):left;
    const width=signed?Math.abs(at(estimate??0)-at(0)):ratio?Math.max(0,at(estimate??0)-left):Number(point.count)/maximum*plot;
    body.push(`<rect x="${left}" y="${y}" width="${plot}" height="22" fill="#edf1f7"/>`);
    if(!ratio||estimate!==null)body.push(`<rect x="${start}" y="${y}" width="${width}" height="22" fill="#315dcc"/>`);
    if(ratio&&point.ci95){const a=at(point.ci95[0]),b=at(point.ci95[1]);body.push(`<path d="M ${a} ${y+11} H ${b} M ${a} ${y+5} V ${y+17} M ${b} ${y+5} V ${y+17}" stroke="#0f172a" stroke-width="2" fill="none"/>`);}
    body.push(text(right,y+16,ratio?display(estimate):point.count,'text-anchor="end"'),text(left,y+39,`count=${point.count}; denominator=${point.denominator??'—'}; excluded=${point.excluded??'—'}`,'font-size="12"'),'</g>');
  });
  footnotes.forEach((line,index)=>body.push(text(24,footerY+index*18,line,'font-size="12"')));
  return `<?xml version="1.0" encoding="UTF-8"?>\n<svg xmlns="http://www.w3.org/2000/svg" width="1100" height="${height}" viewBox="0 0 1100 ${height}" role="img" aria-labelledby="title description"><title id="title">${xml(chart.chart_id.replaceAll('_',' '))}</title><desc id="description">${xml(footnotes.join('\n'))}</desc><metadata>${xml(JSON.stringify(chartPackage(chart,identity)))}</metadata><rect width="1100" height="${height}" fill="white"/><g font-family="system-ui, sans-serif" font-size="14" fill="#172437">${body.join('')}</g></svg>\n`;
}
