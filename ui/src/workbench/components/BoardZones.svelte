<script lang="ts">
  import type {BoardObject,BoardStackEntry,PlayReferenceId} from '../../lib/protocol/workspace';
  import {referenceKey} from '../choice-presentation';
  import BoardCard from './BoardCard.svelte';
  let {stack,graveyards,exile,command,onInspect,onChoices,offered=new Set<string>(),choicesDisabled=false}:{stack:BoardStackEntry[];graveyards:BoardObject[][];exile:BoardObject[];command:BoardObject[];onInspect:(name:string)=>void;onChoices?:(reference:PlayReferenceId,name:string)=>void;offered?:Set<string>;choicesDisabled?:boolean}=$props();
</script>
<div class="board-zones">
  <h3>Stack · next to resolve first</h3>
  <ol class="stack-list">{#each stack as item}<li class:choice-related={offered.has(referenceKey({kind:'stack',stack_ref:item.object_ref}))}><strong>{item.name}</strong> · seat {item.controller+1}<small class="block">{item.object_ref}{item.ability!=null?` · ability ${item.ability}`:''}</small>{#if onChoices}<button class="text-button" disabled={choicesDisabled} onclick={()=>onChoices?.({kind:'stack',stack_ref:item.object_ref},item.name)} aria-label={`Show legal choices involving stack entry ${item.object_ref}`}>Legal choices</button>{/if}{#if item.targets.length}<small class="block">Targets: {item.targets.join(', ')}</small>{/if}</li>{/each}</ol>
  {#if !stack.length}<p class="muted">Empty stack</p>{/if}
  {#each [...graveyards.map((cards,index)=>({label:`Seat ${index+1} graveyard`,cards})),{label:'Exile',cards:exile},{label:'Command zone',cards:command}] as zone}
    <details><summary>{zone.label} · {zone.cards.length}</summary><div class="battlefield">{#each zone.cards as card}<BoardCard {card} {onInspect} {choicesDisabled} highlighted={offered.has(referenceKey({kind:'object',object_ref:card.object_ref}))} onChoices={onChoices?(id,name)=>onChoices?.({kind:'object',object_ref:id},name):undefined}/>{:else}<p class="muted">No cards in this zone.</p>{/each}</div></details>
  {/each}
</div>
