<script lang="ts">
  import {onDestroy,onMount,untrack} from 'svelte';
  import type {Job,JobSubmitParams,SpecValidationResult,ExecutionProfile} from '../../lib/protocol/workspace';
  import {command,errorCode,message,prepared,short} from '../api';
  import type {ExperimentForm} from '../experiment-document';
  let {directory,workerBudget,initialDeck='',initialSpec='',onSubmitted}:{directory:string;workerBudget:number;initialDeck?:string;initialSpec?:string;onSubmitted:(job:Job)=>void}=$props();
  type Mode='pod'|'goldfish'|'ab'|'opening_hands';
  let mode=$state<Mode>('pod'),name=$state('untitled-experiment'),games=$state('100'),seed=$state('2026');
  let deckA=$state(untrack(()=>initialDeck)),deckB=$state(''),sourceDirectory=$state(untrack(()=>directory)),policy=$state('greedy'),workers=$state(1),compact=$state(false);
  let formSource=$state('');
  let maxTurns=$state(120),swapOut=$state(''),swapIn=$state(''),raw=$state(false),text=$state(''),error=$state(''),busy=$state(false);
  let validation=$state<SpecValidationResult|null>(null),validatedText=$state(''),validatedDirectory=$state(''),submitting=$state(false);
  let submissionKey=crypto.randomUUID(),controller:AbortController|undefined,destroyed=false,validationVersion=0;
  let documentTools:typeof import('../experiment-document')|null=null;
  let converting=$state(false),draftWarning=$state(''),draftNotice=$state('');
  let draftTimer:ReturnType<typeof setTimeout>|undefined;
  async function documentEditor(){return documentTools??=await import('../experiment-document');}
  let hydrated=$state(false),receipt=$state<JobSubmitParams|null>(null);
  const draftKey=untrack(()=>`kiln.draft.${directory}`),receiptKey=untrack(()=>`kiln.submit.${directory}`);
  const profile=$derived<ExecutionProfile>({worker_slots:workers,retention:compact?'compact':'detailed',billing_route:'local_or_external'});
  onMount(()=>{
    const shortcut=(event:KeyboardEvent)=>{if((event.metaKey||event.ctrlKey)&&!event.altKey&&event.key.toLowerCase()==='s'){event.preventDefault();saveDraft(draft(),true);}};window.addEventListener('keydown',shortcut);
    try {
      const saved=JSON.parse(localStorage.getItem(draftKey)??'null') as Record<string,unknown>|null;
      if(saved){
        if(['pod','goldfish','ab','opening_hands'].includes(String(saved.mode)))mode=saved.mode as Mode;
        if(typeof saved.name==='string')name=saved.name;if(typeof saved.games==='string')games=saved.games;if(typeof saved.seed==='string')seed=saved.seed;
        if(typeof saved.deckA==='string')deckA=saved.deckA;if(typeof saved.deckB==='string')deckB=saved.deckB;
        if(typeof saved.formSource==='string')formSource=saved.formSource;
        if(typeof saved.text==='string')text=saved.text;if(typeof saved.raw==='boolean')raw=saved.raw;
        if(typeof saved.policy==='string')policy=saved.policy;if(typeof saved.compact==='boolean')compact=saved.compact;
        if(typeof saved.maxTurns==='number')maxTurns=saved.maxTurns;if(typeof saved.workers==='number')workers=Math.max(1,Math.min(workerBudget,saved.workers));
        if(typeof saved.swapIn==='string')swapIn=saved.swapIn;if(typeof saved.swapOut==='string')swapOut=saved.swapOut;
        if(typeof saved.sourceDirectory==='string')sourceDirectory=saved.sourceDirectory;
      }
      if(initialDeck){deckA=initialDeck;raw=false;formSource='';}
      if(initialSpec){text=initialSpec;raw=true;formSource='';}
      const pending=JSON.parse(localStorage.getItem(receiptKey)??'null') as JobSubmitParams|null;
      if(pending?.idempotency_key&&pending.validation_token&&pending.input_hash&&pending.profile)receipt=pending;
    }catch(cause){error=`Saved draft could not be restored: ${message(cause)}`;}
    hydrated=true;
    return()=>window.removeEventListener('keydown',shortcut);
  });
  function draft(){return {mode,name,games,seed,deckA,deckB,text,raw,policy,compact,maxTurns,workers,swapIn,swapOut,sourceDirectory,formSource};}
  function saveDraft(value=draft(),announce=false){
    clearTimeout(draftTimer);if(!hydrated)return;
    try{localStorage.setItem(draftKey,JSON.stringify(value));if(!destroyed){draftWarning='';if(announce)draftNotice='Draft saved locally.';}}
    catch{if(!destroyed){draftNotice='';draftWarning='The draft could not be saved locally. Keep a copy of the raw input before closing this editor.';}}
  }
  $effect(()=>{
    if(!hydrated)return;const value=draft();
    clearTimeout(draftTimer);draftTimer=setTimeout(()=>saveDraft(value),300);
    return()=>clearTimeout(draftTimer);
  });
  function specText() {
    if (raw) return text;
    if (!/^[A-Za-z0-9_.-]+$/.test(name)) throw new Error('Run names use letters, digits, hyphens, underscores and periods.');
    if (!/^[1-9]\d*$/.test(games)||BigInt(games)>10000000n) throw new Error('Games must be a whole number from 1 to 10,000,000.');
    if (!/^\d+$/.test(seed)||BigInt(seed)>18446744073709551615n) throw new Error('Seed must be an unsigned 64-bit integer.');
    if (!deckA.trim() || ((mode==='pod'||mode==='ab')&&!deckB.trim())) throw new Error('Paste a decklist for every selected deck. Include Commander and Deck sections.');
    if(!Number.isInteger(maxTurns)||maxTurns<1||maxTurns>4294967295)throw new Error('Turn limit must be a whole number from 1 to 4,294,967,295.');
    if(formSource){if(!documentTools)throw new Error('The document editor is still loading. Validate again.');return documentTools.patchExperimentForm(formSource,formFields());}
    const decks=[{id:'a',source:{text:deckA}},...((mode==='pod'||mode==='ab')?[{id:'b',source:{text:deckB}}]:[])];
    const spec:Record<string,unknown>={spec:'kiln-spec/1',name,mode,games:Number(games),seed:'__EXACT_SEED__',seating:'fixed',decks,policies:{default:{kind:policy}},limits:{coverage:'allow',max_turns:maxTurns},metrics:{decision_stats:true,per_card:{enabled:true,min_samples:1},mana:true,interaction:true}};
    if (mode==='ab') {
      if(!swapOut.trim()||!swapIn.trim()) throw new Error('Comparison needs both removed and added card names.');
      spec.variants={variant:{base:'a',swap:{out:swapOut.split('\n').filter(Boolean),in:swapIn.split('\n').filter(Boolean)}}};
    }
    return JSON.stringify(spec,null,2).replace('"__EXACT_SEED__"',BigInt(seed).toString());
  }
  function formFields():ExperimentForm{return {mode,name,games,seed,deckA,deckB,policy,maxTurns,swapOut,swapIn};}
  async function toggleRaw() {
    if(busy||submitting||receipt||converting)return;converting=true;
    error='';validation=null;
    try{
      if(raw||formSource)await documentEditor();if(destroyed)return;
      if(!raw){text=specText();raw=true;}
      else{
        const next=documentTools!.readExperimentForm(text);
        // Decode everything before assigning any field, so a conversion error
        // leaves the raw source and the previous editable form intact.
        mode=next.mode;name=next.name;games=next.games;seed=next.seed;deckA=next.deckA;deckB=next.deckB;
        policy=next.policy;maxTurns=next.maxTurns;swapOut=next.swapOut;swapIn=next.swapIn;
        formSource=text;raw=false;
      }
    }catch(cause){if(!destroyed)error=message(cause);}finally{if(!destroyed)converting=false;}
  }
  async function validate() {
    if(busy||submitting||converting||destroyed)return;
    if(receipt){error='Recover the previous submission before starting another one.';return;}
    const version=++validationVersion;busy=true;error='';validation=null;controller?.abort();controller=new AbortController();
    try {
      if(formSource)await documentEditor();if(destroyed||version!==validationVersion)return;
      const next=specText(),directoryAtStart=sourceDirectory,selectedProfile={...profile};
      const pinned=await prepared(next,directoryAtStart,selectedProfile,controller.signal);
      if(destroyed||version!==validationVersion)return;
      if(specText()!==next||sourceDirectory!==directoryAtStart||JSON.stringify(profile)!==JSON.stringify(selectedProfile)){error='Inputs changed during validation. Validate again before running.';return;}
      validation=pinned;validatedText=next;validatedDirectory=directoryAtStart;submissionKey=crypto.randomUUID();
    }catch(cause){if(!destroyed&&version===validationVersion)error=message(cause);}finally{if(!destroyed&&version===validationVersion)busy=false;}
  }
  async function submit() {
    if(!validation||submitting)return;
    try {
      if(specText()!==validatedText || sourceDirectory!==validatedDirectory || profile.worker_slots!==validation.profile.worker_slots || profile.retention!==validation.profile.retention || profile.billing_route!==validation.profile.billing_route) {validation=null;throw new Error('Inputs changed. Validate again before running.');}
      error='';
      const next={idempotency_key:submissionKey,validation_token:validation.validation_token,input_hash:validation.input_hash,profile:validation.profile};
      localStorage.setItem(receiptKey,JSON.stringify(next));receipt=next;
      await recover();
    }catch(cause){error=message(cause);}finally{submitting=false;}
  }
  async function recover(){
    if(!receipt||submitting)return;submitting=true;error='';
    try{const job=await command('jobs.submit',receipt);if(destroyed)return;receipt=null;try{localStorage.removeItem(receiptKey);}catch{}onSubmitted(job);}
    catch(cause){if(destroyed)return;error=message(cause);if(['VALIDATION_FAILED','VERSION_MISMATCH'].includes(errorCode(cause)??'')){receipt=null;validation=null;localStorage.removeItem(receiptKey);}}
    finally{submitting=false;}
  }
  onDestroy(()=>{saveDraft();destroyed=true;++validationVersion;controller?.abort();});
</script>
<div class="page-title"><div><p class="eyebrow">EXPERIMENTS</p><h1>New experiment</h1><p>Freeze your decks and settings, then let the Rust engine run.</p></div><button disabled={busy||submitting||converting||!!receipt} onclick={toggleRaw}>{raw?'Return to form':'Edit raw YAML / JSON'}</button></div>
{#if error}<div class="notice error" role="alert">{error}</div>{/if}
{#if draftNotice}<p class="muted" role="status">{draftNotice}</p>{/if}
{#if draftWarning}<p class="notice error" role="status">{draftWarning}</p>{/if}
{#if receipt}<div class="notice" role="status"><strong>A submission is awaiting acknowledgement.</strong><p>Retrying uses the original key and frozen inputs. It recovers an existing job without creating a duplicate.</p><button disabled={submitting} onclick={recover}>{submitting?'Recovering…':'Recover original submission'}</button></div>{/if}
{#if raw}<section class="panel"><label>Experiment YAML or JSON<textarea class="code" rows="28" bind:value={text} spellcheck="false"></textarea></label><p class="muted">Raw input is preserved verbatim. Validation freezes referenced files from the source directory below.</p></section>
{:else}
{#if formSource}<p class="notice">Editing the same source document. Advanced fields are preserved; changing the default pilot replaces that pilot's settings. Review raw input before running. YAML formatting may change.</p>{/if}
<section class="panel"><h2>Decks and mode</h2><div class="form-grid"><label>Name<input bind:value={name} pattern="[A-Za-z0-9_.-]+"/><small class="muted">Letters, digits, hyphens, underscores and periods</small></label><label>Mode<select bind:value={mode}><option value="pod">Multiplayer pod</option><option value="goldfish">Goldfish</option><option value="ab">Paired A/B comparison</option><option value="opening_hands">Opening hands</option></select></label></div>
<div class="form-grid"><label>Deck A<textarea bind:value={deckA} rows="11" placeholder="Commander&#10;1 Your commander&#10;Deck&#10;99 …" spellcheck="false"></textarea></label>{#if mode==='pod'||mode==='ab'||(formSource&&deckB)}<label>Deck B<textarea bind:value={deckB} rows="11" placeholder="Paste an exported decklist" spellcheck="false"></textarea></label>{/if}</div>
{#if mode==='ab'}<div class="form-grid"><label>Remove from A · one card per line<textarea bind:value={swapOut} rows="3"></textarea></label><label>Add to variant · one card per line<textarea bind:value={swapIn} rows="3"></textarea></label></div>{/if}
<p class="muted">Use raw input for additional seats, per-deck pilots, playbooks, search budgets, custom metrics and seating. Unsupported-card coverage is reported during validation.</p></section>
<section class="panel"><h2>Sampling and pilots</h2><div class="form-grid three"><label>Games per configuration<input inputmode="numeric" bind:value={games}/></label><label>Seed · exact u64<input inputmode="numeric" bind:value={seed}/></label><label>Local pilot<select bind:value={policy}><option value="greedy">Greedy</option><option value="search">Search</option><option value="random">Random</option><option value="passive">Passive</option>{#if !['greedy','search','random','passive'].includes(policy)}<option value={policy}>Preserved advanced pilot · {policy}</option>{/if}</select></label><label>Turn limit · global turns<input type="number" min="1" bind:value={maxTurns}/></label></div></section>
{/if}
<section class="panel"><h2>Resources and frozen inputs</h2><div class="form-grid three"><label>Source directory<input bind:value={sourceDirectory}/></label><label>CPU slots<input type="number" min="1" max={workerBudget} bind:value={workers}/></label><label>Logs<select bind:value={compact}><option value={false}>Detailed · events and choices</option><option value={true}>Compact · choices only</option></select></label></div><p class="muted">Local pilots make no model calls. Your terminal agent uses its own configured account to coordinate experiments.</p></section>
{#if validation}<section class="panel validation"><h2>Ready to submit</h2><p>Engine {validation.identity.engine_version} · data {validation.identity.card_db_hash} · frozen inputs <code>{short(validation.input_hash)}</code></p>{#each validation.warnings as warning}<p class="warning">{warning}</p>{/each}<p class="muted">Referenced inputs are copied. Editing source files after submission does not change this run.</p></section>{/if}
<div class="action-bar"><button onclick={()=>saveDraft(draft(),true)}>Save draft</button><button disabled={busy||submitting||converting||!!receipt} onclick={validate}>{busy?'Validating…':'Validate inputs'}</button><button class="primary" disabled={!validation||busy||submitting||converting||!!receipt} onclick={submit}>{submitting?'Submitting…':'Run experiment'}</button></div>
