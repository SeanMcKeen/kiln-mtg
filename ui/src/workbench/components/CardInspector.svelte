<script lang="ts">
 import {onMount,onDestroy} from 'svelte';
 import type {ToolResult} from '../../lib/protocol/workspace';
 import {command,message} from '../api';
 let {name,onClose}:{name:string;onClose:()=>void}=$props();
 let closeButton:HTMLButtonElement;
 let result=$state<Extract<ToolResult,{kind:'card'}>|null>(null),error=$state(''),destroyed=false;
 onMount(()=>{const previous=document.activeElement;closeButton.focus();void command('tools.inspect',{operation:'card',name}).then(value=>{if(!destroyed&&value.kind==='card')result=value;}).catch(cause=>{if(!destroyed)error=message(cause);});return()=>{if(previous instanceof HTMLElement&&previous.isConnected)previous.focus();};});
 onDestroy(()=>destroyed=true);
</script>
<svelte:window onkeydown={event=>{if(event.key==='Escape'){event.preventDefault();onClose();}}}/>
<aside class="panel card-inspector" aria-label={`Card inspector: ${name}`}><div class="section-heading"><h2>{result?.name??name}</h2><button bind:this={closeButton} onclick={onClose} aria-label="Close card inspector">Close</button></div>{#if error}<p class="notice error" role="alert">{error}</p>{:else if !result}<p role="status">Loading printed card text and coverage…</p>{:else}<span class="badge">{result.coverage}</span>{#each result.faces as face}<h3>{face.name} {face.cost??''}</h3><p>{face.type_line}</p><p class="oracle-text">{face.oracle_text}</p>{/each}{#each result.reasons as reason}<p class="warning">{reason}</p>{/each}<p class="muted">Printed text from the installed database. Current characteristics and legal actions remain those on the authoritative board.</p>{/if}</aside>
