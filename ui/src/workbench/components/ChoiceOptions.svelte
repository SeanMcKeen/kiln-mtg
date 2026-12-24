<script lang="ts">
  import type {SessionOptions} from '../../lib/protocol/workspace';
  import {groupLabel,manaText,referenceDetail} from '../choice-presentation';
  let {options,disabled,loading,onChoose,onInspect}:{options:Pick<SessionOptions,'options'|'next_offset'>|null;disabled:boolean;loading:boolean;onChoose:(index:string)=>void;onInspect?:(name:string)=>void}=$props();
</script>
<div class="legal-options" aria-busy={loading}>
{#each options?.options??[] as option (option.index)}
  <article class="choice-option" data-original-index={option.index} data-choice-group={option.presentation?.group??'other'}>
    <button class="choice-submit" disabled={disabled||loading} onclick={()=>onChoose(option.index)} aria-label={`Choose option ${option.index}: ${option.label}`}><code>{option.index}</code> {option.label}</button>
    {#if option.presentation}{@const detail=option.presentation}<div class="choice-context"><span class="badge">{groupLabel(detail.group)}</span>{#if detail.source}<span>Source: {detail.source.label} · {referenceDetail(detail.source.id)}</span>{/if}{#each detail.references as reference}<span>→ {reference.label} · {referenceDetail(reference.id)}</span>{/each}{#if detail.value}<span>{detail.value}</span>{/if}{#if detail.mana}<span>Mana / cost contribution: {manaText(detail.mana)}</span>{/if}</div>
    {#if detail.payment}<details><summary>Complete offered payment plan</summary><p>Total payment: {manaText(detail.payment.spend)}. Includes these sources and any required pool mana.</p><ul>{#each detail.payment.activations as activation}<li>{activation.source?.label??'Source unavailable'}{activation.source?` · ${referenceDetail(activation.source.id)}`:''} · {activation.kind==='convoke'?'Convoke':`ability ${activation.ability??'not recorded'}`} · contributes {manaText(activation.contribution)}</li>{/each}</ul></details>{/if}
    {#if detail.details_omitted}<p class="muted">Structured details exceed the preview limit. Use the complete original option label.</p>{/if}
    {#if detail.card_name&&onInspect}<button class="text-button" disabled={disabled} onclick={()=>detail.card_name&&onInspect?.(detail.card_name)} aria-label={`Inspect ${detail.card_name} for option ${option.index}`}>Inspect card text</button>{/if}
    {/if}
  </article>
{:else}<p class="empty">{loading?'Loading legal choices…':options?.next_offset?'No matching choices in this scanned range. Continue to the next page.':'No matching legal choices. Clear the filters to see the original list.'}</p>{/each}
</div>
<style>
  .choice-option{border:1px solid var(--line);border-radius:8px;padding:12px;min-width:0}
  .choice-submit{width:100%;text-align:left;overflow-wrap:anywhere}
  .choice-context{display:flex;flex-wrap:wrap;align-items:center;gap:8px;margin-top:8px;font-size:12px;overflow-wrap:anywhere}
  details{margin-top:8px;font-size:12px}li,p{overflow-wrap:anywhere}
</style>
