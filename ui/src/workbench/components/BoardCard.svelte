<script lang="ts">
  import type {BoardObject} from '../../lib/protocol/workspace';
  let {card,onInspect,onChoices,highlighted=false,choicesDisabled=false}:{card:BoardObject;onInspect:(name:string)=>void;onChoices?:(id:string,name:string)=>void;highlighted?:boolean;choicesDisabled?:boolean}=$props();
</script>
<article class="board-card" class:tapped={card.tapped} class:choice-related={highlighted}>
  <button class="text-button" onclick={()=>onInspect(card.name)}><strong>{card.name}</strong></button>
  <small>Seat {card.controller+1} · {card.tapped?'Tapped':'Untapped'}</small>
  {#if card.owner!==card.controller}<small>Owned by seat {card.owner+1}</small>{/if}
  {#if card.power!=null}<span>{card.power}/{card.toughness}</span>{/if}
  {#if card.damage}<small>{card.damage} damage marked</small>{/if}
  {#if card.attacking!=null}<small>Attacking seat {card.attacking+1}</small>{/if}
  {#if card.blocking}<small>Blocking {card.blocking}</small>{/if}
  {#each card.counters as counter}<small>{counter.count} {counter.kind}</small>{/each}
  {#if card.commander||card.token}<small>{[card.commander?'Commander':'',card.token?'Token':''].filter(Boolean).join(' · ')}</small>{/if}
  <small>{card.object_ref}</small>
  {#if onChoices}<button class="text-button" disabled={choicesDisabled} onclick={()=>onChoices?.(card.object_ref,card.name)} aria-label={`Show legal choices involving ${card.name} ${card.object_ref}`}>Legal choices</button>{/if}
</article>
