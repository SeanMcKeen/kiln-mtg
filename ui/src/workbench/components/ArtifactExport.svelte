<script lang="ts">
  import {onMount,onDestroy,untrack} from 'svelte';
  import type {ArtifactSelection,ArtifactExportParams,ArtifactExportOperation,Job} from '../../lib/protocol/workspace';
  import {command,errorCode,message,supports} from '../api';
  let {selection,workspaceId,directory,sourceJob}:{selection:ArtifactSelection;workspaceId:string;directory:string;sourceJob:Job}=$props();
  const identity=untrack(()=>JSON.stringify(selection)),key=untrack(()=>`kiln.export.${workspaceId}.${identity}`);
  const runId=untrack(()=>selection.kind==='run'?selection.run_id:selection.game.run_id);
  const available=supports('artifacts.export:owner_originals');
  let destination=$state(untrack(()=>`${directory}/export-${runId}-${Date.now()}`)),inputs=$state(true),reports=$state(untrack(()=>selection.kind==='run'&&sourceJob.state==='complete'&&sourceJob.report_status==='ready'));
  let reviewed=$state<Job|null>(null),acknowledged=$state(false),busy=$state(false),error=$state(''),view=$state<ArtifactExportOperation|null>(null);
  let pending=$state<ArtifactExportParams|null>(null),operationId=$state('');let destroyed=false,polling=false;
  function receipt(params:ArtifactExportParams,id=''){
    const current=JSON.parse(localStorage.getItem(key)??'null');
    if(current?.params?.idempotency_key&&current.params.idempotency_key!==params.idempotency_key)throw new Error('Another export receipt was saved for this view. Reopen it to recover that request.');
    localStorage.setItem(key,JSON.stringify({params,operationId:id}));
  }
  function discardReceipt(){try{const saved=JSON.parse(localStorage.getItem(key)??'null');if(saved?.params?.idempotency_key&&saved.params.idempotency_key!==pending?.idempotency_key){error='A newer export receipt exists. Reopen this view to recover it.';return false;}localStorage.removeItem(key);return true;}catch(cause){error=message(cause);return false;}}
  function edit(){reviewed=null;acknowledged=false;}
  async function review(){if(busy||pending)return;busy=true;error='';try{const job=await command('jobs.get',{run_id:runId});if(destroyed)return;if(reports&&(job.state!=='complete'||job.report_status!=='ready'))throw new Error('Saved reports are not ready. Wait or uncheck reports.');reviewed=job;}catch(cause){if(!destroyed)error=message(cause);}finally{if(!destroyed)busy=false;}}
  async function submit(){
    if(busy||(!pending&&(!reviewed||!acknowledged)))return;busy=true;error='';
    try{
      if(!pending){pending={selection,viewer:'workspace_owner',expected_revision:reviewed!.revision,include_inputs:inputs,include_reports:reports,destination,idempotency_key:crypto.randomUUID()};receipt(pending);}
      const request=pending;const next=await command('artifacts.export',request);receipt(request,next.operation_id);
      if(destroyed)return;view=next;operationId=next.operation_id;
    }catch(cause){if(destroyed)return;error=message(cause);if(['VALIDATION_FAILED','REVISION_CONFLICT'].includes(errorCode(cause)??'')){if(discardReceipt()){pending=null;reviewed=null;acknowledged=false;}}}
    finally{if(!destroyed)busy=false;}
  }
  async function poll(){if(destroyed||polling||!operationId||view?.status==='complete'||view?.status==='failed')return;polling=true;try{const next=await command('operations.get',{operation_id:operationId});if(!('kind'in next)||next.kind!=='artifact_export')throw new Error('Unexpected export operation response.');if(!destroyed){view=next;error='';}}catch(cause){if(!destroyed)error=message(cause);}finally{polling=false;}}
  async function cancel(){if(!operationId||busy)return;busy=true;error='';try{await command('operations.cancel',{operation_id:operationId});if(!destroyed)await poll();}catch(cause){if(!destroyed)error=message(cause);}finally{if(!destroyed)busy=false;}}
  function another(){if(busy||view?.status==='running'||!discardReceipt())return;pending=null;operationId='';view=null;reviewed=null;acknowledged=false;destination=`${directory}/export-${runId}-${Date.now()}`;error='';}
  onMount(()=>{try{const saved=JSON.parse(localStorage.getItem(key)??'null');if(saved?.params?.idempotency_key&&JSON.stringify(saved.params.selection)===identity){pending=saved.params;destination=pending!.destination;inputs=pending!.include_inputs;reports=pending!.include_reports;operationId=typeof saved.operationId==='string'?saved.operationId:'';}}catch{error='The export receipt could not be read. Keep any incomplete destination until its status is known.';}void poll();const timer=setInterval(()=>void poll(),1000);return()=>clearInterval(timer);});
  onDestroy(()=>{destroyed=true;});
</script>
<section class="panel artifact-export"><h2>{selection.kind==='run'?'Export original run artifacts':'Export complete original game'}</h2>
<p>{selection.kind==='run'?'All configurations and original games committed at review are included. New commits and current table filters do not change this snapshot.':'Includes the full saved original replay, choices and recorded event segments. Current log filters do not limit this bundle.'}</p>
<p class="muted">Owner-only output includes setup, seeds and private game information. Frozen sources may contain local paths. No card database or executable is bundled. Credential stores and terminal environment are not read. A completion manifest identifies a finished export; this is not workspace restore.</p>
{#if !available}<p class="notice">This service does not advertise owner artifact exports. Drain its work and update it to enable this action.</p>
{:else}
{#if error}<p class="notice error" role="alert">{error}</p>{/if}
{#if !pending}<label>New export directory<input bind:value={destination} oninput={edit} disabled={busy} placeholder="Absolute path to a new directory"/></label><div class="toolbar"><label class="checkbox-label"><input type="checkbox" bind:checked={inputs} onchange={edit} disabled={busy}/> Include portable frozen inputs</label>{#if selection.kind==='run'}<label class="checkbox-label"><input type="checkbox" bind:checked={reports} onchange={edit} disabled={busy}/> Include ready saved reports and result tables</label>{/if}</div><button disabled={busy||!destination.trim()} onclick={review}>Review artifact export</button>
{#if reviewed}<div class="notice"><strong>{reviewed.name}</strong><p>Revision {reviewed.revision} · {selection.kind==='run'?reviewed.committed_games:'1'} committed game{selection.kind==='run'?'s':''} · {inputs?'with':'without'} frozen inputs · {reports?'with':'without'} whole-run reports</p><code>{destination}</code><label class="checkbox-label"><input type="checkbox" bind:checked={acknowledged}/> I understand this output contains owner-only game information.</label><button class="primary" disabled={busy||!acknowledged} onclick={submit}>Write owner artifact export</button></div>{/if}
{:else if !operationId}<p class="notice">An export request is awaiting acknowledgement. Its original request has been saved.</p><button disabled={busy} onclick={submit}>Recover artifact export request</button>
{:else}<p class="muted mono">Export {operationId}</p><p role="status">{view?.status??'Loading saved export'} · {view?.games??'0'} games · {view?.files??'0'} files · {view?.bytes??'0'} bytes</p><code>{pending.destination}</code>{#if view?.error}<p class="notice error" role="alert">{view.error.message}</p>{/if}
{#if view?.status==='running'}<button disabled={busy||view.cancel_requested} onclick={cancel}>{view.cancel_requested?'Cancellation requested':'Cancel artifact export'}</button><p class="muted">Closing this view leaves the export running. Reopen it to recover its saved status.</p>{:else if view}<p>{view.status==='complete'?`Complete · ${view.result?.manifest}; inventory SHA-256 ${view.result?.inventory_sha256}`:'Incomplete output is not a completed export. Any preserved files belong to this attempt.'}</p><button disabled={busy} onclick={another}>Prepare another artifact export</button>{/if}
{/if}{/if}</section>

<style>
  .checkbox-label{flex-direction:row;align-items:center;gap:8px;min-height:36px}
  .checkbox-label input{width:18px;height:18px;min-width:18px;min-height:18px;padding:0;flex:0 0 18px;accent-color:var(--accent)}
  code,.mono,p{overflow-wrap:anywhere}
</style>
