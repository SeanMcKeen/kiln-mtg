<script module lang="ts">
 export type WorkbenchCommand={id:string;label:string;description:string;disabled?:boolean;run:()=>void};
</script>
<script lang="ts">
 import {onMount,onDestroy,tick} from 'svelte';
 let {commands,onClose,returnFocus}:{commands:WorkbenchCommand[];onClose:()=>void;returnFocus:HTMLElement|null}=$props();
 let query=$state(''),dialog:HTMLElement,input:HTMLInputElement;
 const matches=$derived(commands.filter(command=>`${command.label} ${command.description}`.toLowerCase().includes(query.toLowerCase().trim())));
 let previous:HTMLElement|null=null;
 onMount(()=>{previous=returnFocus;void tick().then(()=>input?.focus());});
 onDestroy(()=>{queueMicrotask(()=>{if(previous?.isConnected)previous.focus();else document.getElementById('workbench-main')?.focus();});});
 function activate(command:WorkbenchCommand){if(command.disabled)return;onClose();command.run();}
 function keys(event:KeyboardEvent){
  if(event.key==='Escape'){event.preventDefault();event.stopPropagation();onClose();return;}
  const buttons=[...dialog.querySelectorAll<HTMLButtonElement>('[data-command]:not(:disabled)')];
  if(event.key==='Enter'&&event.target===input){event.preventDefault();if(buttons[0])buttons[0].click();return;}
  if(event.key==='ArrowDown'||event.key==='ArrowUp'){
   if(!buttons.length)return;event.preventDefault();
   const index=buttons.indexOf(document.activeElement as HTMLButtonElement),direction=event.key==='ArrowDown'?1:-1;
   if(index<0)buttons[direction===1?0:buttons.length-1].focus();
   else if(index+direction<0||index+direction>=buttons.length)input.focus();
   else buttons[index+direction].focus();return;
  }
  if(event.key==='Tab'){
   const fields=[...dialog.querySelectorAll<HTMLElement>('input,button:not(:disabled)')];
   const index=fields.indexOf(document.activeElement as HTMLElement);
   if(event.shiftKey&&index<=0){event.preventDefault();fields.at(-1)?.focus();}
   else if(!event.shiftKey&&index===fields.length-1){event.preventDefault();fields[0]?.focus();}
  }
 }
</script>
<div class="command-overlay">
 <div bind:this={dialog} class="panel command-menu" role="dialog" aria-modal="true" aria-labelledby="command-title" tabindex="-1" onkeydown={keys}>
  <div class="section-heading"><h2 id="command-title">Workbench commands</h2><button onclick={onClose} aria-label="Close command search">Close · Esc</button></div>
  <label>Search commands<input bind:this={input} bind:value={query} autocomplete="off" spellcheck="false"/></label>
  <ul aria-label="Matching commands">{#each matches as command (command.id)}<li><button data-command={command.id} disabled={command.disabled} onclick={()=>activate(command)}><strong>{command.label}</strong><small>{command.description}</small></button></li>{:else}<li class="empty">No matching commands.</li>{/each}</ul>
  <p class="muted">Arrow keys move through commands. Enter opens the first available match. Tab stays in this dialog.</p>
 </div>
</div>
